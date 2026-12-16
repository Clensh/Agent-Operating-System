use super::workspace;

fn frame(data: &[u8]) -> Vec<u8> {
    let mut packet = (data.len() as u32).to_be_bytes().to_vec();
    packet.extend_from_slice(data);
    packet
}

fn session(bytes: &[u8], count: &str) -> std::process::Output {
    run_session(bytes, count, false)
}

fn run_session(bytes: &[u8], count: &str, sequence: bool) -> std::process::Output {
    invoke(
        bytes,
        &["assert-json", count, "1"]
            .into_iter()
            .chain(sequence.then_some("--sequence"))
            .collect::<Vec<_>>(),
    )
}

fn invoke(bytes: &[u8], args: &[&str]) -> std::process::Output {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let dir = workspace();
    let mut child = Command::new(env!("CARGO_BIN_EXE_aos"))
        .current_dir(dir.path())
        .arg("ci")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // An invalid command or frame can make the reader exit early.
    let _ = child.stdin.take().unwrap().write_all(bytes);
    child.wait_with_output().unwrap()
}

#[test]
fn one_session_reports_each_assertion_and_never_forgets_a_failed_case() {
    let gold = frame(br#"{"note":"private-test-value","n":1}"#);
    let same = frame(br#"{"n":1,"note":"private-test-value"}"#);
    let miss = frame(br#"{"n":2,"note":"private-test-value"}"#);
    let clean = session(&[&gold[..], &same, &gold].concat(), "2");
    assert!(
        clean.status.success(),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );
    assert_eq!(clean.stdout, b"ready 1\nok 1\nok 2\n");
    let result = session(&[&gold[..], &same, &miss, &same].concat(), "3");
    assert!(!result.status.success());
    assert_eq!(result.stdout, b"ready 1\nok 1\ndifferent 2 6\nok 3\n");
    assert!(!String::from_utf8_lossy(&result.stderr).contains("private-test-value"));
}

#[test]
fn an_incomplete_extra_or_oversized_frame_fails_the_session() {
    let gold = frame(b"0");
    let two = [&gold[..], &gold].concat();
    for data in [
        gold.clone(),
        two[..two.len() - 1].to_vec(),
        [&two[..], b"\0"].concat(),
        [&gold[..], &u32::MAX.to_be_bytes()].concat(),
        [&frame(b"invalid")[..], &gold].concat(),
    ] {
        assert!(!session(&data, "1").status.success());
    }
    assert!(!session(&gold, "0").status.success());
}

#[test]
fn a_sequence_checks_each_expected_result_in_order_and_rejects_the_wrong_count() {
    let gold = frame(br#"[{"a":[1,2],"b":true},42,[],{"x":"1","y":1}]"#);
    let first = frame(br#"{"b":true,"a":[1,2]}"#);
    let last = frame(br#"{"y":1,"x":"1"}"#);
    let valid = [&gold[..], &first, &frame(b"42"), &frame(b"[]"), &last].concat();
    let result = run_session(&valid, "4", true);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"ready 1\nok 1\nok 2\nok 3\nok 4\n");
    let wrong = [&gold[..], &first, &frame(b"[]"), &frame(b"42"), &last].concat();
    let result = run_session(&wrong, "4", true);
    assert!(!result.status.success());
    assert_eq!(
        result.stdout,
        b"ready 1\nok 1\ndifferent 2 1\ndifferent 3 1\nok 4\n"
    );
    for bad in [&gold[..], &frame(b"42"), &frame(b"{}"), &frame(b"[]")] {
        let result = run_session(bad, "3", true);
        assert!(result.stdout.is_empty());
        assert!(!result.status.success());
    }
}

#[test]
fn record_sessions_keep_counts_private_and_continue_after_mismatches() {
    // Includes an empty record, a duplicate, a line feed, and non-UTF-8 data.
    let reference = frame(b"\0a\n\xff\0\0z\0");
    let good = frame(b"z\0\0a\n\xff\0\0");
    let wrong = frame(b"z\0z\0a\n\xff\0\0");
    let short = frame(b"z\0\0a\n\xff\0");
    let joined = [&reference[..], &good, &wrong, &short, &reference].concat();
    let fail = invoke(&joined, &["assert-records", "4", "1", "--nul"]);
    assert!(!fail.status.success());
    assert_eq!(
        fail.stdout,
        b"ready 1\nok 1\ndifferent 2 3\ndifferent 3 8\nok 4\n"
    );
    let pass = invoke(
        &[&reference[..], &good].concat(),
        &["assert-records", "1", "1", "--nul"],
    );
    assert!(
        pass.status.success(),
        "{}",
        String::from_utf8_lossy(&pass.stderr)
    );
    assert_eq!(pass.stdout, b"ready 1\nok 1\n");
}

#[test]
fn record_frames_preserve_binary_lines_and_reject_bad_framing() {
    let gold = frame(b"secret\0value\nx\r\nx\n");
    let same = frame(b"x\nsecret\0value\nx\r\n");
    let mut valid = [&gold[..], &same].concat();
    let args = ["assert-records", "1", "1"];
    let result = invoke(&valid, &args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"ready 1\nok 1\n");
    let bad = frame(b"secret\0value\nx\nx\r");
    let miss = invoke(&[&gold[..], &bad].concat(), &args);
    assert!(!miss.status.success());
    assert_eq!(miss.stdout, b"ready 1\ndifferent 1 16\n");
    assert!(!String::from_utf8_lossy(&miss.stderr).contains("secret"));
    for flags in [
        ["assert-records", "1", "1", "--sequence"],
        ["assert-records", "1", "17", "--nul"],
        ["assert-json", "1", "1", "--nul"],
    ] {
        let rejected = invoke(&valid, &flags);
        assert!(rejected.stdout.is_empty() && !rejected.status.success());
    }
    valid.push(0);
    for frames in [valid, frame(b"unterminated"), frame(b""), gold] {
        assert!(!invoke(&frames, &args).status.success());
    }
}

#[test]
fn byte_search_scans_across_reads_and_consumes_an_entire_frame_before_replying() {
    let mut bytes = vec![b'X'; 2 * 65536 + 37];
    bytes[65536] = b'\n';
    bytes[131072] = 128;
    let framed = frame(&bytes);
    let joined = [&framed[..], &frame(b""), &frame(b"\t")].concat();
    for (op, pos) in [("first-out=32..126", 65537), ("last-out=32..126", 131073)] {
        let got = invoke(&joined, &["reduce", op, "3", "1"]);
        assert!(got.status.success());
        assert_eq!(got.stdout, format!("1 {pos}\n2 0\n3 1\n").as_bytes());
    }
    let partial = invoke(
        &framed[..framed.len() - 1],
        &["reduce", "first-in=88..88", "1", "1"],
    );
    assert!(!partial.status.success() && partial.stdout.is_empty());
}

#[test]
fn byte_reductions_use_each_complete_frame_and_reject_invalid_requests() {
    let a = frame(&[0, 0xff, 0, 0xff, 9]);
    let b = frame(&[0xff, 0xf0, 0x11]);
    let frames = [&a[..], &b, &frame(b"")].concat();
    for (op, expected) in [
        ("sum", [519, 512, 0]),
        ("xor", [9, 30, 0]),
        ("or", [255, 255, 0]),
        ("and", [0, 16, 255]),
        ("count=0", [2, 0, 0]),
        ("count=255", [2, 1, 0]),
        ("min", [0, 17, 255]),
        ("max", [255, 255, 0]),
        ("first-in=9..15", [5, 0, 0]),
        ("last-in=255..255", [4, 1, 0]),
        ("first-out=255..255", [1, 2, 0]),
        ("last-out=17..240", [5, 1, 0]),
    ] {
        let got = invoke(&frames, &["reduce", op, "3", "1"]);
        assert!(got.status.success(), "{op} {got:?}");
        let [x, y, z] = expected;
        assert_eq!(got.stdout, format!("1 {x}\n2 {y}\n3 {z}\n").as_bytes());
    }
    for (arg, count, limit) in [
        ("count=256", "3", "1"),
        ("count=", "3", "1"),
        ("first-in=55..50", "3", "1"),
        ("last-out=0..256", "3", "1"),
        ("first-in=1..2..3", "3", "1"),
        ("last-in=", "3", "1"),
        ("sum", "0", "1"),
        ("sum", "2", "1"),
        ("sum", "4", "1"),
        ("sum", "3", "17"),
    ] {
        let got = invoke(&frames, &["reduce", arg, count, limit]);
        assert!(!got.status.success());
    }
    let got = invoke(&[&a[..], &b[..5]].concat(), &["reduce", "sum", "2", "1"]);
    assert!(!got.status.success());
    assert_eq!(got.stdout, b"1 519\n");
}

#[test]
fn one_frame_answers_multiple_checks_in_order_and_resets_the_results() {
    let mut large = vec![0; 131075];
    large[0] = 2;
    large[65536] = 3;
    large[131073] = 255;
    let data = [frame(&[2, 2, 255, 0, 4]), frame(b""), frame(&large)].concat();
    let ops = "sum,xor,count=2,min,max,or,and,first-in=2,last-in=1..3,last-out=0..127,sum";
    let got = invoke(&data, &["reduce", ops, "3", "1"]);
    assert!(
        got.status.success(),
        "{}",
        String::from_utf8_lossy(&got.stderr)
    );
    assert_eq!(
        got.stdout,
        b"1 263 251 2 0 255 255 0 1 2 3 263\n2 0 0 0 255 0 0 255 0 0 0 0\n3 260 254 1 0 255 255 0 1 65537 131074 260\n"
    );

    let mut short = data;
    short.pop();
    let got = invoke(&short, &["reduce", "first-in=2,min", "3", "1"]);
    assert!(!got.status.success());
    assert_eq!(got.stdout, b"1 1 0\n2 0 255\n");
}

#[test]
fn batch_must_be_valid_before_it_produces_any_results() {
    let data = frame(&[255]);
    let legacy = invoke(
        &data,
        &[
            "reduce",
            "count=+255,first-out=+1..+4,last-in=+255",
            "1",
            "1",
        ],
    );
    assert!(legacy.status.success());
    assert_eq!(legacy.stdout, b"1 1 1 1\n");
    let limit = ["sum"; 32].join(",");
    let got = invoke(&data, &["reduce", &limit, "1", "1"]);
    assert!(got.status.success());
    assert_eq!(got.stdout, format!("1{}\n", " 255".repeat(32)).as_bytes());
    for name in [
        "",
        ",sum",
        "min,",
        "or,,and",
        "sum,count=256",
        "first-in=0,first-out=9..1",
        &format!("{limit},sum"),
    ] {
        let got = invoke(&data, &["reduce", name, "1", "1"]);
        assert!(got.stdout.is_empty() && !got.status.success(), "{name}");
    }
}

#[test]
fn byte_sets_share_the_frame_without_merging_results_or_counting_overlap_twice() {
    let mut large = vec![b'x'; 131075];
    large[65535] = b'\t';
    large[65536] = b' ';
    large[131073] = 255;
    let data = [frame(&[9, 10, 255, 0, 4]), frame(b""), frame(&large)].concat();
    let ops = "count-in=9..13+10+32,sum,first-in=9+255,count-out=0..254,last-in=32+255,first-out=4+9..13+255,last-out=0..254,count=9";
    let got = invoke(&data, &["reduce", ops, "3", "1"]);
    assert!(
        got.status.success(),
        "{}",
        String::from_utf8_lossy(&got.stderr)
    );
    let total = 120_u64 * 131072 + 9 + 32 + 255;
    let expected =
        format!("1 2 278 1 1 3 4 3 1\n2 0 0 0 0 0 0 0 0\n3 2 {total} 65536 1 131074 1 131074 1\n");
    assert_eq!(got.stdout, expected.as_bytes());
    for name in [
        "count-in=",
        "first-in=1++2",
        "count-out=255+256",
        "first-in=2+7..3",
        "last-out=...+1",
        "count-in=1+2+",
        "count-in=1+-2",
        "count-out=1+ 2",
        "count-in=00001+0",
        "count-in=+8",
        "first-in=4+3..+9",
    ] {
        let got = invoke(&frame(&[]), &["reduce", name, "1", "1"]);
        assert!(!got.status.success() && got.stdout.is_empty(), "{name}");
    }
}
