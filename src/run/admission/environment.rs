//! Thread hints are per command. A single test program may use a compiler,
//! an interpreter and one or more independent numeric backends.
use std::borrow::Cow;
use tokio::process::Command;

const SMALL: [&str; 65] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32",
    "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48",
    "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63", "64",
];

fn digits(n: usize) -> Cow<'static, str> {
    if let Some(&s) = SMALL.get(n) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(n.to_string())
    }
}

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
        cmd.env(name, digits(capped(name, slots)).as_ref());
    }

    // npm 11 warns about unknown npm_config_* options. Its bundled
    // node-gyp reads the package setting first. Keep an inherited legacy
    // setting bounded for older installations, without introducing one.
    let key = "npm_package_config_node_gyp_jobs";
    let npm_config = count("npm_config_jobs");
    let jobs = capped(
        key,
        npm_config.map_or(capped("JOBS", slots), |v| v.min(capped("JOBS", slots))),
    );
    let jobs_text = digits(jobs);
    cmd.env(key, jobs_text.as_ref());
    if npm_config.is_some() {
        cmd.env("npm_config_jobs", jobs_text.as_ref());
    }

    // Some builds use OpenMP and others use a private thread pool. An
    // inherited library setting can take precedence over OMP_NUM_THREADS.
    let omp = capped("OMP_NUM_THREADS", slots);
    cmd.env("OMP_NUM_THREADS", digits(omp).as_ref());
    for (name, aliases) in [
        (
            "OPENBLAS_NUM_THREADS",
            &["OPENBLAS_DEFAULT_NUM_THREADS", "GOTO_NUM_THREADS"][..],
        ),
        ("BLIS_NUM_THREADS", &["BLIS_NT"][..]),
        ("MKL_NUM_THREADS", &[][..]),
    ] {
        let mut n = capped(name, omp);
        let mut set_aliases = [false; 2];
        for (slot, &key) in aliases.iter().enumerate() {
            if let Some(v) = count(key) {
                n = n.min(v);
                set_aliases[slot] = true;
            }
        }
        let text = digits(n);
        cmd.env(name, text.as_ref());
        for (slot, &key) in aliases.iter().enumerate() {
            if set_aliases[slot] {
                cmd.env(key, text.as_ref());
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
        digits(capped("NUMEXPR_NUM_THREADS", omp.min(limit))).as_ref(),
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
