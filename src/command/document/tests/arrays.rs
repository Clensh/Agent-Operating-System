use super::{limit, load, run};

#[test]
fn arrays_keep_token_boundaries_and_string_aliases() {
    let source =
        r#"[0,11,-22,true,null,false,1e1,1.0,"ab","a\n","123456",10000000,100000000,[],{},["",3]]"#;
    let plan = load(source);
    for gap in [",", ", ", ",\n  ", ",\r\n\n\t ", " \t,\n               "] {
        let actual = source.replace(",", gap);
        assert!(run(&plan, &actual));
        assert!(run(&plan, &actual.replace("ab", r"\u0061b")));
        for (old, bad) in [
            ("11", "1"),
            ("-22", "-220"),
            ("true", "tru"),
            ("null", "nul "),
            ("1e1", "1e10"),
            ("1.0", "1.00"),
            ("ab", "abc"),
            ("ab", r"\u0062a"),
            ("123456", "123457"),
            ("10000000,", "10000001,"),
            ("100000000", "100000001"),
        ] {
            let mismatch = source.replace(old, bad).replace(",", gap);
            assert!(!run(&plan, &mismatch), "{mismatch}");
        }
        let bytes = actual.as_bytes();
        for end in 0..bytes.len() {
            assert!(plan.compare(&bytes[..end], limit()).is_err());
        }
    }
}

#[test]
fn arrays_report_the_exact_byte_for_a_bad_token_and_delimiter() {
    let plan = load("[0,1,2,3,4,5,6,7,8,9]");
    let data = b"[\n  0,\n  1,\n  2,\n  3,\n  4,\n  5,\n  6,\n  7,\n  8,\n  9]";
    for (i, &byte) in data.iter().enumerate() {
        let mut bad = *data;
        bad[i] = 0xff;
        assert_eq!(plan.compare(&bad, limit()), Err(i), "byte {byte} at {i}");
    }
}

#[test]
fn a_new_separator_disables_the_prediction_and_does_not_skip_values() {
    let source = "[10,11,12,13,14,15,16,17,18,19]";
    let plan = load(source);
    for first in [",", ",\n", " \t,\r\n  ", ",       ", ",        "] {
        let different = format!("[10{first}11{first}12{first}   13,14,15\n,16,\t17, 18,19]");
        assert!(run(&plan, &different));
        for change in ["130", "", "13 0", "013", "13,", "1 3"] {
            assert!(!run(&plan, &different.replace("13", change)));
        }
    }
}

#[test]
fn sparse_layout_changes_do_not_hide_late_errors_or_change_offsets() {
    // All values are unique. A one-byte prefix of a longer number cannot
    // cause an unchecked comma, extra value or second exponent to disappear.
    let values: Vec<_> = (10000..14096).map(|i| i.to_string()).collect();
    let source = format!("[{}]", values.join(","));
    let plan = load(&source);
    let mut formatted = values.clone();
    for index in [0, 1, 73, 1024, 2999, 4094, 4095] {
        formatted[index] = format!("\r\n {} \t", values[index]);
    }
    let valid = format!(" \t[{}]\n", formatted.join(","));
    assert!(run(&plan, &valid));
    for index in [0, 1, 73, 513, 2701, 2999, 3650, 4094, 4095] {
        let start = valid.find(&values[index]).unwrap();
        let end = start + values[index].len();
        let mut wrong = valid.as_bytes().to_vec();
        wrong[start + 3] = b'x';
        assert_eq!(plan.compare(&wrong, limit()), Err(start));
        let mut extra = valid.clone();
        extra.insert(end, '0');
        assert_eq!(plan.compare(extra.as_bytes(), limit()), Err(end));
        for n in [start, start + 1, end - 1, end] {
            let at = if n < end { start } else { end };
            assert_eq!(plan.compare(&valid.as_bytes()[..n], limit()), Err(at));
        }
    }
    let mut wrong = valid.into_bytes();
    let n = wrong.iter().rposition(|&b| b == b']').unwrap();
    wrong[n] = b',';
    assert_eq!(plan.compare(&wrong, limit()), Err(n));
}

#[test]
fn large_arrays_keep_whole_subtrees_and_all_duplicate_checks() {
    for mixed in [false, true] {
        let mut rows: Vec<_> = (0..1800)
            .map(|i| {
                if mixed && i % 5 == 1 {
                    format!(r#"[{i},{{"tags":["a","z"]}}]"#)
                } else {
                    format!(r#"{{"id":{i},"value":["n",0]}}"#)
                }
            })
            .collect();
        let document = |list: &[String]| format!(r#"{{"later":0,"data":[{}]}}"#, list.join(","));
        let plan = load(&document(&rows));
        for i in [0, 93, 540, 1000, 1799] {
            rows[i] = format!(r#"{{"value":["\u006e",0],"id": {i}}}"#);
        }
        let good = document(&rows);
        assert!(run(&plan, &good));
        for i in [0, 500, 1400, 1799] {
            let keep = std::mem::replace(&mut rows[i], format!(r#"{{"id":{i},"\u0069d":{i}}}"#));
            let bad = document(&rows);
            assert_eq!(
                plan.compare(bad.as_bytes(), limit()),
                Err(bad.find(r#""\u0069d""#).unwrap())
            );
            rows[i] = keep;
        }
        let cut = good.find("1400").unwrap();
        assert_eq!(plan.compare(&good.as_bytes()[..cut + 2], limit()), Err(cut));
        assert!(run(&plan, &good));
    }
}
