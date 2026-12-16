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
