//! One bounded root listing for checks whose filenames vary by project.
use super::checks::{Check, Task};
use std::{cell::OnceCell, path::Path};

pub(crate) struct ProjectChecks<'a> {
    root: &'a Path,
    files: OnceCell<Files>,
}

#[derive(Default)]
struct Files {
    unittest: bool,
    pytest: bool,
    dotnet: bool,
}

impl<'a> ProjectChecks<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self {
            root,
            files: OnceCell::new(),
        }
    }

    pub fn detects(&self, check: &Check) -> bool {
        match check.task {
            Task::TestPython => self.files().unittest,
            Task::TestPytest => self.files().pytest,
            Task::TestDotnet => self.files().dotnet,
            Task::TestPhp => ["vendor/bin/phpunit", "phpunit.xml", "phpunit.xml.dist"]
                .iter()
                .any(|file| self.root.join(file).is_file()),
            _ => self.root.join(check.marker).is_file(),
        }
    }

    fn files(&self) -> &Files {
        self.files.get_or_init(|| {
            let python = self.root.join("tests").is_dir()
                || [
                    "pyproject.toml",
                    "setup.py",
                    "pytest.ini",
                    "requirements.txt",
                ]
                .iter()
                .any(|file| self.root.join(file).is_file());
            let mut found = Files {
                unittest: python,
                pytest: python,
                dotnet: false,
            };
            let Ok(entries) = self.root.read_dir() else {
                return found;
            };
            for entry in entries.take(512).flatten() {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                let dotnet = matches!(
                    name.rsplit_once('.'),
                    Some((_, "sln" | "slnx" | "csproj" | "vbproj" | "fsproj"))
                );
                let unittest = name.starts_with("test") && name.ends_with(".py");
                let pytest = (name.starts_with("test_") && name.ends_with(".py"))
                    || name.ends_with("_test.py");
                if (dotnet || unittest || pytest) && entry.file_type().is_ok_and(|t| t.is_file()) {
                    found.dotnet |= dotnet;
                    found.unittest |= unittest;
                    found.pytest |= pytest;
                }
                if found.dotnet && found.unittest && found.pytest {
                    break;
                }
            }
            found
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn root_test_discovery_matches_runner_conventions_and_ignores_fake_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let detect = || {
            let checks = ProjectChecks::new(root);
            [Task::TestPython, Task::TestPytest, Task::TestDotnet]
                .map(|task| checks.detects(task.check().unwrap()))
        };
        fs::create_dir(root.join("test_fake.py")).unwrap();
        symlink("test_fake.py", root.join("fake.csproj")).unwrap();
        assert_eq!(detect(), [false, false, false]);
        fs::write(root.join("module_test.py"), "").unwrap();
        assert_eq!(detect(), [false, true, false]);
        fs::remove_file(root.join("module_test.py")).unwrap();
        fs::write(root.join("testNumbers.py"), "").unwrap();
        assert_eq!(detect(), [true, false, false]);
        fs::write(root.join("test_numbers.py"), "").unwrap();
        fs::write(root.join("App.csproj"), "").unwrap();
        assert_eq!(detect(), [true, true, true]);
    }
}
