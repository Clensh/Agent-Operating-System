//! The queue, CLI and agent discovery all use this runner catalog.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    CheckDiff,
    VerifyGit,
    Map,
    Ci,
    TestRust,
    TestPython,
    TestNpm,
    TestNode,
    TestTypescript,
    TestGo,
    TestCmake,
    TestMaven,
    TestDotnet,
    TestRuby,
    TestPhp,
    TestPytest,
    TestSwift,
    TestZig,
    TestElixir,
    TestMake,
    TestPerl,
    TestLua,
    TestBash,
    // Preserve access to history from a newer release. Never accept or run it.
    #[serde(skip_deserializing)]
    Unsupported,
}

pub(crate) struct Check {
    pub task: Task,
    pub name: &'static str,
    pub label: &'static str,
    pub command: &'static str,
    pub marker: &'static str,
}

impl Check {
    const fn new(
        task: Task,
        name: &'static str,
        label: &'static str,
        command: &'static str,
        marker: &'static str,
    ) -> Self {
        Self {
            task,
            name,
            label,
            command,
            marker,
        }
    }
}

use Task::*;
pub(crate) const CHECKS: &[Check] = &[
    Check::new(
        TestRust,
        "test_rust",
        "Cargo · locked tests",
        "cargo",
        "Cargo.toml",
    ),
    Check::new(
        TestPython,
        "test_python",
        "Python · unittest",
        "python3",
        "pyproject.toml",
    ),
    Check::new(
        TestPytest,
        "test_pytest",
        "Python · pytest",
        "pytest",
        "pyproject.toml",
    ),
    Check::new(
        TestNpm,
        "test_npm",
        "npm · offline test script",
        "npm",
        "package.json",
    ),
    Check::new(
        TestNode,
        "test_node",
        "Node.js · built-in tests",
        "node",
        "package.json",
    ),
    Check::new(
        TestTypescript,
        "test_typescript",
        "TypeScript · type check",
        "tsc",
        "tsconfig.json",
    ),
    Check::new(TestGo, "test_go", "Go · all packages", "go", "go.mod"),
    Check::new(
        TestCmake,
        "test_cmake",
        "CMake · build and run CTest",
        "cmake",
        "CMakeLists.txt",
    ),
    Check::new(
        TestMaven,
        "test_maven",
        "Maven · offline tests",
        "mvn",
        "pom.xml",
    ),
    Check::new(TestDotnet, "test_dotnet", ".NET · no restore", "dotnet", ""),
    Check::new(
        TestRuby,
        "test_ruby",
        "Ruby · Rake tests",
        "rake",
        "Rakefile",
    ),
    Check::new(
        TestPhp,
        "test_php",
        "PHP · PHPUnit",
        "php",
        "vendor/bin/phpunit",
    ),
    Check::new(
        TestSwift,
        "test_swift",
        "Swift · package tests",
        "swift",
        "Package.swift",
    ),
    Check::new(TestZig, "test_zig", "Zig · build test", "zig", "build.zig"),
    Check::new(
        TestElixir,
        "test_elixir",
        "Elixir · Mix tests",
        "mix",
        "mix.exs",
    ),
    Check::new(
        TestMake,
        "test_make",
        "Make · test target",
        "make",
        "Makefile",
    ),
    Check::new(TestPerl, "test_perl", "Perl · TAP tests", "prove", "t"),
    Check::new(
        TestLua,
        "test_lua",
        "Lua · test script",
        "lua",
        "tests/run.lua",
    ),
    Check::new(
        TestBash,
        "test_bash",
        "Bash · test script",
        "bash",
        "tests/run.sh",
    ),
];

impl Task {
    pub(crate) const SCRIPTS: [Task; 7] = [
        TestPython, TestPytest, TestRuby, TestPhp, TestPerl, TestLua, TestBash,
    ];

    pub(crate) fn includes(self, ext: &str) -> bool {
        match self {
            TestRust => ext == "rs",
            TestPython | TestPytest => matches!(ext, "py" | "pyi"),
            TestNpm | TestNode => matches!(
                ext,
                "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte"
            ),
            TestTypescript => matches!(ext, "ts" | "tsx" | "mts" | "cts"),
            TestGo => ext == "go",
            TestCmake => matches!(
                ext,
                "c" | "cc" | "cpp" | "h" | "hpp" | "cxx" | "cmake" | "cu"
            ),
            TestMaven => matches!(ext, "java" | "kt" | "scala"),
            TestDotnet => matches!(ext, "cs" | "fs" | "vb" | "razor"),
            TestRuby => ext == "rb",
            TestPhp => ext == "php",
            TestSwift => ext == "swift",
            TestZig => ext == "zig",
            TestElixir => matches!(ext, "ex" | "exs"),
            TestMake => matches!(
                ext,
                "mk" | "c" | "cc" | "cpp" | "h" | "hpp" | "cxx" | "s" | "cu"
            ),
            TestPerl => matches!(ext, "t" | "pm" | "pl"),
            TestLua => ext == "lua",
            TestBash => matches!(ext, "bash" | "sh"),
            _ => false,
        }
    }

    pub(crate) fn check(self) -> Option<&'static Check> {
        CHECKS.iter().find(|r| r.task == self)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::CheckDiff => "check_diff",
            Self::VerifyGit => "verify_git",
            Self::Map => "map",
            Self::Ci => "ci",
            Self::Unsupported => "unsupported",
            _ => self.check().expect("registered test").name,
        }
    }

    pub(super) fn parse(name: &str) -> Self {
        match name {
            "check_diff" => Self::CheckDiff,
            "verify_git" => Self::VerifyGit,
            "map" => Self::Map,
            "ci" => Self::Ci,
            "test_rust" => Self::TestRust,
            "test_python" => Self::TestPython,
            "test_pytest" => Self::TestPytest,
            "test_npm" => Self::TestNpm,
            "test_node" => Self::TestNode,
            "test_typescript" => Self::TestTypescript,
            "test_go" => Self::TestGo,
            "test_cmake" => Self::TestCmake,
            "test_maven" => Self::TestMaven,
            "test_dotnet" => Self::TestDotnet,
            "test_ruby" => Self::TestRuby,
            "test_php" => Self::TestPhp,
            "test_swift" => Self::TestSwift,
            "test_zig" => Self::TestZig,
            "test_elixir" => Self::TestElixir,
            "test_make" => Self::TestMake,
            "test_perl" => Self::TestPerl,
            "test_lua" => Self::TestLua,
            "test_bash" => Self::TestBash,
            _ => Self::Unsupported,
        }
    }

    pub fn is_test(self) -> bool {
        self == Self::Ci || self.check().is_some()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_ids_round_trip_through_durable_history() {
        for check in super::CHECKS {
            assert_eq!(serde_json::to_value(check.task).unwrap(), check.name);
            assert_eq!(check.task.name(), check.name);
            assert_eq!(super::Task::parse(check.name), check.task);
        }
        for task in [
            super::Task::CheckDiff,
            super::Task::VerifyGit,
            super::Task::Map,
            super::Task::Ci,
            super::Task::Unsupported,
        ] {
            assert_eq!(super::Task::parse(task.name()), task);
        }
        assert_eq!(super::Task::parse("future_check"), super::Task::Unsupported);
    }
}
