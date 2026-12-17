use super::{Form, Index};
use std::path::{Component, Path, PathBuf};

fn normalized(parent: &str, spec: &str) -> Option<String> {
    if spec.is_empty() || spec.len() > 512 || spec.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut path = PathBuf::with_capacity(parent.len() + spec.len() + 1);
    path.push(parent);
    for part in Path::new(spec).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::ParentDir if path.pop() => {}
            Component::CurDir => {}
            _ => return None,
        }
    }
    path.into_os_string().into_string().ok()
}

pub(super) struct Resolver<'a> {
    pub index: &'a Index,
    pub source: &'a str,
}

impl<'a> Resolver<'a> {
    pub fn new(index: &'a Index, source: &'a str) -> Self {
        Self { index, source }
    }

    fn lookup(&self, path: &str) -> Option<usize> {
        let i = self
            .index
            .paths
            .binary_search_by(|s| s.as_str().cmp(path))
            .ok()?;
        let matched = self.index.paths[i].as_str();
        (matched != self.source).then_some(i)
    }

    fn extensions(&self, path: &str, suffixes: &[&str]) -> Option<usize> {
        // Once the first candidate has been found, the remaining paths
        // sharing this prefix are contiguous, in suffix order.
        let paths = &self.index.paths;
        let start = paths.partition_point(|s| s.as_str() < path);
        let tail = &paths[start..];
        let first = tail.first()?.as_str();
        let extension = first.strip_prefix(path)?;
        if tail.get(1).is_none_or(|next| !next.starts_with(path)) {
            return (first != self.source && suffixes.contains(&extension)).then_some(start);
        }
        let matches = &tail[..tail.partition_point(|s| s.starts_with(path))];
        for &suffix in suffixes {
            if let Ok(i) = matches.binary_search_by(|name| name[path.len()..].cmp(suffix)) {
                let found = matches[i].as_str();
                if found != self.source {
                    return Some(start + i);
                }
            }
        }
        None
    }

    fn rust(&self, parent: &str, form: Form, name: &str) -> Option<usize> {
        let file = self.source.rsplit('/').next()?.strip_suffix(".rs")?;
        let mut base = PathBuf::from(parent);
        if !matches!(file, "lib" | "main" | "mod") && !parent.ends_with("src/bin") {
            base.push(file);
        }
        let mut parts = name.split("::").peekable();
        if form == Form::RustUse {
            match parts.next()? {
                "crate" => {
                    base = Path::new(parent)
                        .ancestors()
                        .find(|p| p.ends_with("src"))
                        .unwrap_or(Path::new(""))
                        .into();
                }
                "super" => {
                    base.pop();
                    while parts.next_if_eq(&"super").is_some() {
                        base.pop();
                    }
                }
                "self" => {}
                _ => return None,
            }
        }
        let mut candidates = 0;
        for segment in parts.take(32) {
            if segment.is_empty() || !segment.chars().all(super::super::search::word) {
                return None;
            }
            base.push(segment);
            candidates += 1;
        }
        // The last segment of a use often names an item inside the module.
        for _ in 0..=candidates {
            let path = base.to_str()?;
            if !path.is_empty()
                && let Some(p) = self.extensions(path, &[".rs", "/mod.rs"])
            {
                return Some(p);
            }
            if form == Form::RustMod {
                return None;
            }
            if base.ends_with("src") || path.is_empty() {
                let root = if path.is_empty() {
                    String::new()
                } else {
                    format!("{path}/")
                };
                return self.extensions(&root, &["lib.rs", "main.rs"]);
            }
            if !base.pop() {
                break;
            }
        }
        None
    }

    fn python(&self, parent: &str, name: &str) -> Option<usize> {
        let module = name.trim_start_matches('.');
        let dots = name.len() - module.len();
        if module.is_empty()
            || !module
                .chars()
                .all(|c| c == '.' || super::super::search::word(c))
        {
            return None;
        }
        let path = module.replace('.', "/");
        let probe = |base: &str| {
            self.extensions(&normalized(base, &path)?, &[".py", ".pyi", "/__init__.py"])
        };
        if dots > 0 {
            probe(Path::new(parent).ancestors().nth(dots - 1)?.to_str()?)
        } else {
            probe("").or_else(|| probe("src")).or_else(|| probe(parent))
        }
    }

    pub fn local(&self, form: Form, spec: &str) -> Option<usize> {
        if spec.is_empty() || spec.len() > 512 {
            return None;
        }
        let parent = self.source.rsplit_once('/').map_or("", |(p, _)| p);
        match form {
            Form::Python | Form::PythonChild => return self.python(parent, spec),
            Form::RustUse | Form::RustMod => return self.rust(parent, form, spec),
            Form::Js if !spec.starts_with("./") && !spec.starts_with("../") => return None,
            _ => {}
        }
        let path = normalized(parent, spec)?;
        // The exact name sorts first in the run of names with this prefix.
        // Look up it and its suffixes with one lower bound. JavaScript
        // rewrites .js or .jsx only after trying the literal spelling.
        match form {
            Form::Js => {
                let exts = [
                    "", ".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs", ".json",
                ];
                let base = path
                    .strip_suffix(".js")
                    .or_else(|| path.strip_suffix(".jsx"));
                let found = match base {
                    Some(base) => self
                        .lookup(&path)
                        .or_else(|| self.extensions(base, &exts[1..])),
                    None => self.extensions(&path, &exts),
                };
                found.or_else(|| self.extensions(&format!("{path}/index"), &exts[1..]))
            }
            Form::Ruby => self.extensions(&path, &["", ".rb"]),
            Form::Style => self.extensions(&path, &["", ".css", ".scss", ".less"]),
            Form::Header => self
                .lookup(&path)
                .or_else(|| self.lookup(&normalized("", spec)?))
                .or_else(|| self.lookup(&normalized("include", spec)?)),
            _ => self.lookup(&path),
        }
    }
}
