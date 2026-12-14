//! The queue, CLI and agent discovery all use this runner catalog.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    CheckDiff,
    VerifyGit,
    Map,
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

    pub fn detected(&self, root: &Path) -> bool {
        match self.task {
            Task::TestPython | Task::TestPytest => {
                [
                    "pyproject.toml",
                    "setup.py",
                    "pytest.ini",
                    "requirements.txt",
                    "tests/__init__.py",
                ]
                .iter()
                .any(|name| root.join(name).is_file())
                    || root.join("tests").is_dir()
            }
            Task::TestPhp => ["vendor/bin/phpunit", "phpunit.xml", "phpunit.xml.dist"]
                .iter()
                .any(|file| root.join(file).is_file()),
            Task::TestDotnet => root.read_dir().is_ok_and(|dir| {
                dir.take(512).flatten().any(|e| {
                    e.path()
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| {
                            matches!(ext, "sln" | "slnx" | "csproj" | "vbproj" | "fsproj")
                        })
                })
            }),
            _ => root.join(self.marker).is_file(),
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
];

impl Task {
    pub(crate) fn check(self) -> Option<&'static Check> {
        CHECKS.iter().find(|r| r.task == self)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::CheckDiff => "check_diff",
            Self::VerifyGit => "verify_git",
            Self::Map => "map",
            Self::Unsupported => "unsupported",
            _ => self.check().expect("registered test").name,
        }
    }

    pub fn is_test(self) -> bool {
        self.check().is_some()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn catalog_ids_round_trip_through_durable_history() {
        for check in super::CHECKS {
            assert_eq!(serde_json::to_value(check.task).unwrap(), check.name);
            assert_eq!(check.task.name(), check.name);
        }
    }
}
