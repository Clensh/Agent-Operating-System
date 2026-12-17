//! A bounded human-readable queue record. Put every status before the logs,
//! and retain failing diagnostics ahead of successful, noisy build steps.
use serde_json::Value;
use std::fmt::Write;

pub(crate) fn summary(page: &Value) -> String {
    let get = |item: &Value, key: &str| item[key].as_u64().unwrap_or_default();
    let mut log = format!(
        "CI · {} ms · peak {} parallel steps\n",
        get(page, "wall_ms"),
        get(page, "peak_parallelism")
    );
    let wait = get(page, "capacity_wait_ms");
    if wait > 0 {
        let _ = writeln!(log, "Waited {wait} ms for capacity");
    }
    let recovery = get(page, "recovery_wait_ms");
    if recovery > 0 {
        let _ = writeln!(log, "Waited {recovery} ms for resources during execution");
    }
    if let Some(scope) = page["scope"]["reason"].as_str() {
        let _ = writeln!(log, "Coverage · {scope}");
        if let Some(omitted) = page["scope"]["omitted"]
            .as_array()
            .filter(|v| !v.is_empty())
        {
            let ids = omitted
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(log, "Omitted · {ids}");
        }
    }
    if let Some(reason) = page["reason"].as_str() {
        let _ = writeln!(log, "{reason}");
    }
    if let Some(hash) = page["checked_sha256"].as_str() {
        let _ = writeln!(log, "Checked Git inputs {hash}");
    }
    let Some(steps) = page["steps"].as_array() else {
        return log;
    };
    for step in steps {
        let state = if step["ok"] == true {
            "passed"
        } else if step["skipped"] == true {
            "skipped"
        } else {
            "failed"
        };
        let id = step["id"].as_str().unwrap_or("?");
        let _ = write!(log, "{state}  {id}  {} ms", get(step, "elapsed_ms"));
        if let Some(percent) = step["overlap_cpu_percent"].as_u64() {
            let _ = write!(log, "  overlap at {percent}% CPU");
        }
        if let Some(cache) = step["artifact"]["status"].as_str() {
            let _ = write!(log, "  artifact {cache}");
        }
        if let Some(n) = step["worker_pool"]["workers"].as_u64() {
            if let Some(min) = step["worker_pool"]["min_workers"]
                .as_u64()
                .filter(|&m| m > 0 && m < n)
            {
                let _ = write!(log, "  {min}–{n} workers");
            } else {
                let _ = write!(log, "  {n} worker{}", if n == 1 { "" } else { "s" });
            }
            if let Some(limit) = step["worker_pool"]["limited_by"].as_str() {
                let _ = write!(log, " (limited by {})", limit.replace('_', " "));
            }
        }
        if let Some(counts) = super::report::detail(step) {
            let _ = write!(log, "  {counts}");
        } else if let Some(n) = step["reported_tests"].as_u64() {
            let _ = write!(log, "  {n} tests reported");
        }
        let suite = &step["suite"];
        if let Some(count) = suite["groups"].as_u64() {
            let _ = write!(
                log,
                "  {}/{count} groups passed  {} ms discovery  {} ms execution",
                get(suite, "passed"),
                get(suite, "discovery_ms"),
                get(suite, "execution_ms")
            );
            if let Some(us) = suite["lower_bound_us"].as_u64()
                && us >= 1000
                && us / 1000 <= get(suite, "execution_ms")
            {
                let _ = write!(log, "  {} ms scheduling floor", us / 1000);
            }
            let fixture = &suite["fixture"];
            if let Some(ms) = fixture["setup_ms"].as_u64() {
                let kind = match (fixture["read_only"] == true, fixture["shared"] == true) {
                    (true, true) => "shared read-only fixture",
                    (true, false) => "private read-only fixture",
                    (false, true) => "fixture · shared reads, private writes",
                    (false, false) => "fixture",
                };
                let _ = write!(
                    log,
                    "  {ms} ms {kind}  copies {}  clones {}",
                    get(fixture, "copies"),
                    get(fixture, "reflinks")
                );
            }
            if let Some(n) = suite["reported_tests"].as_u64() {
                let _ = write!(log, "  {n} tests reported");
            }
            let checks = get(suite, "stdout_checks");
            if checks > 0 {
                let suffix = if checks == 1 { "" } else { "s" };
                let _ = write!(log, "  {checks} output check{suffix}");
            }
            let slow = &suite["slowest"];
            if let Some(name) = suite["first_failure"].as_str() {
                let _ = write!(log, "  first failure {name}");
                if let Some(byte) = suite["first_difference"].as_u64() {
                    let _ = write!(log, "  output differs at byte {byte}");
                }
            } else if let Some(name) = slow["id"].as_str()
                && count > 1
            {
                let us = get(slow, "elapsed_us");
                let (time, unit) = if us < 1000 {
                    (us, "µs")
                } else {
                    (us / 1000, "ms")
                };
                let _ = write!(log, "  slowest {name} {time} {unit}");
                if let Some(cpu) = slow["cpu_ms"].as_u64()
                    && cpu > 0
                {
                    let _ = write!(log, " ({cpu} ms CPU)");
                } else if let Some(us @ 1..=999) = slow["cpu_us"].as_u64() {
                    let _ = write!(log, " ({us} µs CPU)");
                }
                if let Some(kib) = slow["peak_rss_kib"].as_u64() {
                    let _ = write!(log, "  {} MiB peak RSS", kib.div_ceil(1024));
                }
            }
        }
        if let Some(scratch) = step["scratch"].as_str() {
            let _ = write!(log, "  scratch {scratch}");
        }
        if let Some(reason) = step["blocked_by"].as_str() {
            let _ = write!(log, "  blocked by {reason}");
        }
        log.push('\n');
    }
    const LIMIT: usize = 48 * 1024;
    for passed in [false, true] {
        for step in steps.iter().filter(|s| (s["ok"] == true) == passed) {
            let id = step["id"].as_str().unwrap_or("?");
            let reason = step["reason"].as_str().unwrap_or("");
            let stdout = step["stdout"].as_str().unwrap_or("");
            let stderr = step["stderr"].as_str().unwrap_or("");
            if passed && stdout.is_empty() && stderr.is_empty() {
                continue;
            }
            let (first, next) = if !passed && step["suite"].is_object() {
                (stderr, stdout)
            } else {
                (stdout, stderr)
            };
            let _ = writeln!(log, "\n[{id}] {reason}\n{first}{next}");
            if step["clipped"] == true {
                log.push_str("\n[step output truncated]\n");
            }
            if log.len() > LIMIT {
                log.truncate(log.floor_char_boundary(LIMIT));
                log.push_str("\n[CI log truncated]\n");
                return log;
            }
        }
    }
    log
}
