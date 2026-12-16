//! Thread hints are per command. A single test program may use a compiler,
//! an interpreter and one or more independent numeric backends.
use tokio::process::Command;

pub(super) fn configure(cmd: &mut Command, slots: usize) {
    // Even an empty or non-UTF-8 inherited value is an explicit setting.
    apply(cmd, slots, |name| {
        std::env::var_os(name).map(|value| value.into_string().unwrap_or_default())
    })
}

fn apply(cmd: &mut Command, slots: usize, read: impl Fn(&str) -> Option<String>) {
    let count = |key| {
        read(key)
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&v| v > 0)
    };
    let capped = |key, n: usize| count(key).map_or(n, |v| v.min(n));
    for name in [
        "CARGO_BUILD_JOBS",
        "RUST_TEST_THREADS",
        "GOMAXPROCS",
        "RAYON_NUM_THREADS",
        "CMAKE_BUILD_PARALLEL_LEVEL",
        "DOTNET_PROCESSOR_COUNT",
        "POLARS_MAX_THREADS",
    ] {
        cmd.env(name, capped(name, slots).to_string());
    }

    // npm 11 warns about unknown npm_config_* options. Its bundled
    // node-gyp reads the package setting first. Keep an inherited legacy
    // setting bounded for older installations, without introducing one.
    let key = "npm_package_config_node_gyp_jobs";
    let jobs = capped(key, capped("npm_config_jobs", capped("JOBS", slots)));
    cmd.env(key, jobs.to_string());
    if count("npm_config_jobs").is_some() {
        cmd.env("npm_config_jobs", jobs.to_string());
    }

    // Some builds use OpenMP and others use a private thread pool. An
    // inherited library setting can take precedence over OMP_NUM_THREADS.
    let omp = capped("OMP_NUM_THREADS", slots);
    cmd.env("OMP_NUM_THREADS", omp.to_string());
    for (name, aliases) in [
        (
            "OPENBLAS_NUM_THREADS",
            &["OPENBLAS_DEFAULT_NUM_THREADS", "GOTO_NUM_THREADS"][..],
        ),
        ("BLIS_NUM_THREADS", &["BLIS_NT"][..]),
        ("MKL_NUM_THREADS", &[][..]),
    ] {
        let n = aliases
            .iter()
            .fold(capped(name, omp), |n, &key| capped(key, n));
        cmd.env(name, n.to_string());
        for key in aliases {
            if count(key).is_some() {
                cmd.env(key, n.to_string());
            }
        }
    }

    // A compute library can resize its pool after startup. On small
    // allocations, long active waits consume the same quota as test code.
    // In pthread OpenBLAS this value is a shift count, not milliseconds.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ))]
    {
        const WAIT: &str = "OPENBLAS_THREAD_TIMEOUT";
        if (1..=4).contains(&slots)
            && read(WAIT).is_none()
            && !cmd.as_std().get_envs().any(|(key, _)| key == WAIT)
        {
            cmd.env(WAIT, "20");
        }
    }

    // Set the active size only. Leave the library's user-configurable
    // ceiling alone so a program can still manage its own pool.
    let limit = count("NUMEXPR_MAX_THREADS").unwrap_or(64);
    cmd.env(
        "NUMEXPR_NUM_THREADS",
        capped("NUMEXPR_NUM_THREADS", omp.min(limit)).to_string(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ))]
    fn bounded_numeric_waits_respect_parent_and_child_settings() {
        const KEY: &str = "OPENBLAS_THREAD_TIMEOUT";
        for (threads, inherited, local, expected) in [
            (1, None, None, Some(Some("20"))),
            (4, None, None, Some(Some("20"))),
            (5, None, None, None),
            (2, Some(""), None, None),
            (2, Some("28"), None, None),
            (2, None, Some(Some("23")), Some(Some("23"))),
            (2, None, Some(None), Some(None)),
        ] {
            let mut cmd = Command::new("program");
            match local {
                Some(Some(v)) => cmd.env(KEY, v),
                Some(None) => cmd.env_remove(KEY),
                None => &mut cmd,
            };
            apply(&mut cmd, threads, |name| {
                inherited.filter(|_| name == KEY).map(str::to_owned)
            });
            let actual = cmd
                .as_std()
                .get_envs()
                .find(|&(key, _)| key == KEY)
                .map(|(_, value)| value.map(|s| s.to_str().unwrap()));
            assert_eq!(actual, expected, "allocation of {threads} threads");
        }
    }

    #[test]
    fn native_node_builds_use_the_package_setting_and_honor_smaller_limits() {
        for (inherited, expected) in [(None, "5"), (Some("2"), "2"), (Some("8"), "5")] {
            let mut cmd = Command::new("npm");
            apply(&mut cmd, 5, |key| match key {
                "npm_config_jobs" => inherited.map(str::to_owned),
                _ => None,
            });
            let env: BTreeMap<_, _> = cmd
                .as_std()
                .get_envs()
                .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
                .collect();
            assert_eq!(env["npm_package_config_node_gyp_jobs"], expected);
            assert_eq!(
                env.get("npm_config_jobs").copied(),
                inherited.map(|_| expected)
            );
            assert!(!env.contains_key("JOBS"));
        }
    }

    #[test]
    fn smaller_per_library_and_shared_limits_survive_an_oversized_parent() {
        let mut cmd = Command::new("program");
        apply(&mut cmd, 6, |key| {
            Some(
                match key {
                    "OPENBLAS_DEFAULT_NUM_THREADS" | "MKL_NUM_THREADS" => "128",
                    "NUMEXPR_MAX_THREADS" | "RAYON_NUM_THREADS" => "1",
                    "GOTO_NUM_THREADS" | "BLIS_NT" => "2",
                    "OMP_NUM_THREADS" => " 3 ",
                    "POLARS_MAX_THREADS" => "5",
                    _ => return None,
                }
                .to_owned(),
            )
        });
        let hints = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
            .collect::<BTreeMap<_, _>>();
        for name in [
            "GOTO_NUM_THREADS",
            "OPENBLAS_NUM_THREADS",
            "OPENBLAS_DEFAULT_NUM_THREADS",
            "BLIS_NUM_THREADS",
            "BLIS_NT",
        ] {
            assert_eq!(hints[name], "2");
        }
        assert_eq!(hints["MKL_NUM_THREADS"], "3");
        assert_eq!(hints["NUMEXPR_NUM_THREADS"], "1");
        assert!(!hints.contains_key("NUMEXPR_MAX_THREADS"));
        assert_eq!(hints["POLARS_MAX_THREADS"], "5");
        assert_eq!(hints["RAYON_NUM_THREADS"], "1");
        assert_eq!(hints["GOMAXPROCS"], "6");
    }
}
