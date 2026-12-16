# Verify a runner’s JUnit XML report

Use this check when one test command can write a single JUnit XML file. It works with an `argv` step or one `argv` group in a [suite](test-execution.md). You can ask for proof of the number of passes, the number of tests listed and the identities and outcomes of those tests. This is useful when comparing worker counts or changing how tests are batched.

## Start with the runner's ordinary command

Check the installed runner's output first. Keep its process isolation, timeouts, browser settings, retries and assertions unchanged. Run the same inventory under Agent OS. For example, an installed copy of pytest can write a report in addition to its usual console output.

```json
{
  "version": 1,
  "steps": [{
    "id": "contracts",
    "argv": ["python3", "-m", "pytest", "-q", "--junitxml=@junit", "tests/contracts"],
    "memory_mib": 512,
    "report": "junit"
  }]
}
```

Run `aos ci run --fresh` and check the returned step. Verify the passes, skips, disabled cases and selected tests against the project’s expected inventory. If those counts are stable, replace `"junit"` in the `report` field with an object. For example, `{"format":"junit","expected":157,"listed":160}` requires 157 passes and 160 listed cases. Add `"inventory_sha256"` with the 64 hexadecimal digits from the verified step’s `junit.inventory_sha256` to catch substitutions at the same count. Review changes in the suite before updating this value.

Use precisely one `@junit` argument after the executable, either alone or at the end of a flag such as `--output=@junit`. Agent OS substitutes an absolute path for this invocation. The token cannot be embedded in a script. If the runner requires a more complex argument, pass the path as a separate positional parameter to a project wrapper. Propagate the exit status.

| Runner | Example arguments |
| --- | --- |
| [pytest](https://docs.pytest.org/en/stable/how-to/output.html#creating-junitxml-format-files) | `["python3","-m","pytest","--junitxml=@junit"]` |
| [Node test runner](https://nodejs.org/api/test.html#test-reporters) | `["node","--test","--test-concurrency=@workers","--test-reporter=junit","--test-reporter-destination=@junit","test/read.js","test/write.js"]` |
| CPython regression suite with the matching test package | `["python3","-IB","-m","test","-j","@workers","--junit-xml","@junit","test_queue","test_sched"]` |

The last two examples need a [worker pool](worker-pools.md) that supplies the argument. Keep the runner’s limit fixed while checking its inventory. Some tools count parent suites as tests, report different names in another directory or emit separate files for each worker. Confirm compatibility on a known test set before you rely on a count.

For compatibility checks on a Linux host with the development tools installed, run `python3 -B scripts/check-junit /path/to/aos` as a regular user. It builds isolated one-test projects with Node, pytest, PHPUnit, CTest, SwiftPM and Maven. You can append runner names such as `node php` to check a subset. The [SwiftPM](https://github.com/swiftlang/swift-package-manager/blob/main/Sources/PackageManagerDocs/Documentation.docc/SwiftTest.md) fixture uses XCTest with `--parallel --num-workers 1`. On the tested Linux installation the nonparallel runner succeeded without writing a report. A project with several Maven test classes typically writes several reports. Use a separate step for each independent group or produce one verified aggregate without dropping cases.

## Read the result

- A nonzero process exit fails the command. Agent OS ignores its XML for pass credit. A malformed or missing report, an XML error or failure, or a mismatch with the requested inventory also fails the command. A standalone step must have a positive pass count. In a suite, an unpinned group can have zero passes if another reported group passes. The aggregate must be positive.
- `reported_tests` counts passes. The `junit` object also gives `listed`, `passed`, `skipped` and `disabled`. A valid report with a count or identity mismatch retains the breakdown for diagnosis and withholds `reported_tests`.
- `timed` counts passes with usable durations. `case_us` sums their reported durations and `slowest_us` gives the maximum, in microseconds. When at least one pass has a recorded duration, `p50_us` and `p95_us` give the nearest ranks. For 20 measured passes these are the 10th and 19th shortest durations. They include measured zeroes and exclude skipped, disabled and untimed cases. The runner decides which setup and teardown costs are included. Overlapping tests can add up to more than elapsed time. Compare `elapsed_ms` and CPU measurements separately. With complete timings, [adaptive worker pools](worker-pools.md#history-and-fallback) also check the sum, maximum and, for at least 100 passes, the 95th percentile before keeping a wider setting.
- The digest covers named suites in nesting order, case file, class, name, skip and disabled state. It preserves duplicate cases. Timing, logs and case ordering do not enter the digest. A file under the command’s working directory becomes relative to it. Names that contain changing IDs or paths can make a pinned inventory unsuitable. Distinct cases with identical metadata are indistinguishable.
- A [pool using history](worker-pools.md) discards its advice when it detects a changed JUnit inventory. An explicit digest in the manifest also rejects the current run. Without a pin, the new inventory can pass. A fresh run bypasses history and still enforces the report.

## Compatibility and limits

The parser accepts UTF-8 XML rooted at `testsuite` or `testsuites`. It checks declared `tests`, `skipped`, `disabled`, `errors` and `failures` against the cases at each level. It recognizes nested suites and direct `testcase` children. Metadata can include properties and captured output. A skipped case can contain a `skipped` element. A disabled case can use `status="notrun"` with `result="suppressed"`. Unexpected elements, conflicting statuses and document type declarations are unsupported. Namespaced elements and attributes are rejected except for [Surefire’s schema hint](https://github.com/apache/maven-surefire/blob/master/maven-surefire-common/src/main/java/org/apache/maven/plugin/surefire/report/StatelessXmlReporter.java) on the root. The parser ignores the value of `xsi:noNamespaceSchemaLocation` and never opens it.

Supply one regular file of at most 8 MiB and 65,536 cases. The limits are 32 levels of nested suites below the root, 262,144 XML nodes, 1,024 attributes per tag, 300,000 attributes total and 1,024 namespace declarations across the document. The report directory is temporary and private to the job user. Agent OS rejects links and checks the open file for changes during the read. The summary contains a digest and aggregate numbers. Runner stdout and stderr still follow ordinary log handling. Avoid printing secrets.

Compare each framework’s native outcomes with the XML it emits. For example, pytest can encode an expected failure as a skip and an unexpected pass as a pass. JUnit counts follow that XML. Keep pytest’s own exit policy, including any strict expected failures, in force. The runner must exit successfully before an XML report can satisfy the check.

The check assumes trusted test code. A program that can fabricate a report can also fabricate a pass. Use the runner’s own safeguards for leaked workers, coverage, flaky retries and other policies its XML omits.
