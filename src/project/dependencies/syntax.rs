//! Single-line import hints. Do not execute package managers or resolve
//! external packages. A missing literal stays unresolved instead of becoming
//! a filename search across unrelated projects.
use super::Form;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
    Js,
    Python,
    Rust,
    Include,
    Ruby,
    Zig,
    Style,
    Php,
}

fn literal(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let quote = s.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    Some(s[1..].split_once(quote)?.0)
}

fn py_names<'a>(s: &'a str, mut visit: impl FnMut(&'a str)) {
    for name in s.trim_matches(['(', ')']).split(',').take(32) {
        if let Some(first) = name.split_whitespace().next() {
            visit(first);
        }
    }
}

impl Language {
    pub fn from_path(path: &str) -> Option<Self> {
        Some(match path.rsplit_once('.')?.1 {
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => {
                Self::Js
            }
            "py" | "pyi" => Self::Python,
            "rs" => Self::Rust,
            "c" | "cc" | "cpp" | "h" | "hpp" | "hxx" | "cxx" | "m" | "mm" => Self::Include,
            "rb" => Self::Ruby,
            "zig" => Self::Zig,
            "css" | "scss" | "less" | "sass" => Self::Style,
            "php" | "phtml" => Self::Php,
            _ => return None,
        })
    }

    pub fn imports(self, raw: &str, mut emit: impl FnMut(Form, Option<&str>)) {
        let line = raw.trim_start();
        if line.starts_with("//") || line.starts_with("/*") || line.starts_with('*') {
            return;
        }
        match self {
            Self::Js => {
                if line.starts_with("import ")
                    || line.starts_with("export ")
                    || line.starts_with('}')
                {
                    if let Some((_, spec)) = line.split_once(" from ") {
                        emit(Form::Js, literal(spec));
                        return;
                    } else if let Some(spec) = line.strip_prefix("import ").and_then(literal) {
                        emit(Form::Js, Some(spec));
                        return;
                    }
                }
                if memchr::memchr(b'(', line.as_bytes()).is_some() {
                    for prefix in ["require(", "import("] {
                        for spec in line.split(prefix).skip(1).take(16) {
                            emit(Form::Js, literal(spec));
                        }
                    }
                }
            }
            Self::Python => {
                let code = line.split('#').next().unwrap_or("").trim_end();
                if let Some(spec) = code.strip_prefix("import ") {
                    py_names(spec, |name| emit(Form::Python, Some(name)));
                } else if let Some((module, names)) = code
                    .strip_prefix("from ")
                    .and_then(|s| s.split_once(" import "))
                {
                    if module.chars().all(|c| c == '.') {
                        py_names(names, |name| {
                            emit(Form::Python, Some(&format!("{module}{name}")))
                        });
                    } else {
                        // A symbol can itself be a child module of a package.
                        emit(Form::Python, Some(module));
                        py_names(names, |name| {
                            emit(Form::PythonChild, Some(&format!("{module}.{name}")))
                        });
                    }
                }
            }
            Self::Rust => {
                let s = if let Some(rest) = line.strip_prefix("pub(") {
                    rest.split_once(')')
                        .map_or("", |(_, code)| code.trim_start())
                } else {
                    line.strip_prefix("pub ").unwrap_or(line)
                };
                if let Some(name) = s
                    .strip_prefix("mod ")
                    .and_then(|s| s.split_once(';'))
                    .map(|(n, _)| n.trim())
                {
                    if !name.contains('{') {
                        emit(Form::RustMod, Some(name));
                    }
                } else if let Some(names) = s.strip_prefix("use ") {
                    let expr = names.split(';').next().unwrap_or("").trim();
                    if let Some((base, items)) = expr.split_once('{')
                        && let Some(items) = items.strip_suffix('}')
                        && !items.contains('{')
                    {
                        for item in items.split(',').take(32) {
                            if let Some(name) = item.split_whitespace().next() {
                                emit(Form::RustUse, Some(&format!("{base}{name}")));
                            }
                        }
                    } else {
                        let prefix = expr
                            .split(['{', ' ', '*'])
                            .next()
                            .unwrap_or("")
                            .trim_end_matches(':');
                        emit(Form::RustUse, Some(prefix));
                    }
                } else if line.starts_with("#[path") {
                    emit(
                        Form::Direct,
                        line.split_once('=').and_then(|(_, s)| literal(s)),
                    );
                }
            }
            Self::Include => {
                if let Some(spec) = line
                    .strip_prefix('#')
                    .and_then(|s| s.trim_start().strip_prefix("include"))
                {
                    let s = spec.trim();
                    if let Some(name) = s.strip_prefix('<').and_then(|s| s.split_once('>')) {
                        emit(Form::Header, Some(name.0));
                    } else {
                        emit(Form::Header, literal(s));
                    }
                }
            }
            Self::Zig => {
                if memchr::memchr(b'@', line.as_bytes()).is_some() {
                    for rest in line.split("@import(").skip(1).take(16) {
                        emit(Form::Direct, literal(rest));
                    }
                }
            }
            Self::Ruby => {
                if let Some(spec) = line.strip_prefix("require_relative") {
                    emit(Form::Ruby, literal(spec.trim().trim_start_matches('(')));
                }
            }
            Self::Style => {
                if let Some(spec) = line
                    .strip_prefix("@import ")
                    .or_else(|| line.strip_prefix("@use "))
                {
                    emit(Form::Style, literal(spec));
                }
            }
            Self::Php => {
                for prefix in ["require_once", "include_once", "require", "include"] {
                    if let Some(spec) = line.strip_prefix(prefix) {
                        emit(Form::Direct, literal(spec.trim().trim_start_matches('(')));
                        break;
                    }
                }
            }
        }
    }
}
