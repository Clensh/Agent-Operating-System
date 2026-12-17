use super::super::{Cursor, memory};
use super::{build, load, run};

#[test]
fn key_acceleration_fits_the_existing_reservation() {
    // At 1 MiB, the existing charge is 22 MiB shared and 8 MiB per stream.
    assert_eq!(memory(1), (22, 8));
    assert_eq!(memory(16), (74, 23));
}

#[test]
fn plain_object_names_borrow_the_fixture_and_escaped_aliases_still_collide() {
    let gold = r#"{"":{"ready":true,"records":[{"á":2}]},"test":1}"#;
    let plan = load(gold);
    assert_eq!(plan.directory, 0);
    assert_eq!(plan.names.len(), 4 * plan.keys.len());
    assert!(plan.names.len() <= plan.text.len());
    assert!(run(
        &plan,
        r#"{"test":1,"":{"records":[{"\u00E1":2}],"ready":true}}"#
    ));
    assert!(build(br#"{"alpha":1,"\u0061lpha":2}"#.to_vec()).is_err());
    let escaped = load(r#"{"x\n":1,"z":2}"#);
    assert_eq!(&escaped.names[4..escaped.directory], b"x\n");
    assert!(escaped.names.len() <= escaped.text.len());
    assert!(run(&escaped, r#"{"z":2,"x\u000a":1}"#));
    assert!(!run(&escaped, r#"{"x\n":1,"x\u000a":1}"#));
}

#[test]
fn short_spans_cannot_truncate_larger_values_or_hide_later_failures() {
    for size in [
        1, 504, 505, 506, 507, 508, 509, 510, 511, 512, 513, 4096, 104000,
    ] {
        let x = "R".repeat(size);
        let reference = format!(r#"{{"a":"{x}","b":[1,3],"c":"z"}}"#);
        let plan = load(&reference);
        let ordered = format!(r#"{{"b":[1,3],"a":"{x}","c":"z"}}"#);
        assert!(run(&plan, &ordered));
        assert!(!run(&plan, &ordered.replace(r#""z""#, r#""a""#)));
        assert!(!run(&plan, &ordered.replace("R\"", "Q\"")));
        assert!(!run(&plan, &ordered.replace("[1,3]", "[1,30]")));
    }
}

#[test]
fn raw_escaped_names_can_match_without_losing_alias_checks() {
    // An escape can save only one byte. These tight nested fixtures
    // must all fit in the original storage budget, including the index.
    let source = r#"{"\t":{"\t":{"\t":{"\t":0}}}}"#;
    let plan = load(source);
    assert!(plan.names.len() <= source.len());
    let mut candidate = Cursor {
        doc: &source.as_bytes()[1..],
        pos: 0,
    };
    let fields = plan.fields(plan.items[0]);
    assert_eq!(
        fields.direct::<false>(&plan, &mut candidate),
        Some((0, true))
    );
    assert!(run(&plan, &source.replace(r"\t", r"\u0009")));
    assert!(!run(&plan, &source.replace("0", r#"0,"\u0009":0"#)));
    assert!(!run(&plan, &source.replace("0", "0.0")));
}

#[test]
fn the_next_value_cannot_change_a_one_byte_key_hint() {
    let plan = load(r#"[{"a":0},{"a":1}]"#);
    for value in 0..10 {
        let input = format!("\"a\":{value}}}");
        let mut check = Cursor {
            doc: input.as_bytes(),
            pos: 0,
        };
        let fields = plan.fields(plan.items[3]);
        assert_eq!(
            fields.direct::<false>(&plan, &mut check),
            Some((0, value == 1))
        );
    }
}

#[test]
fn the_member_shortcut_is_only_a_hint() {
    // All keys share a raw prefix. Test a reversed order, an escaped
    // spelling and a false match landing on a different child.
    for count in [
        1, 2, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 103, 254, 255, 256, 257,
    ] {
        let field = |i: usize| format!(r#""same_{i}":[{i},null]"#);
        let object = |rows: Vec<_>| format!("{{{}}}", rows.join(","));
        let raw = object((0..count).map(field).collect());
        let plan = load(&raw);
        let reversed = object((0..count).rev().map(field).collect());
        assert!(run(&plan, &reversed));
        assert!(run(&plan, &reversed.replace("same_", r"\u0073ame_")));
        assert!(!run(&plan, &reversed.replace("same_0", "same_1")));
        assert!(!run(&plan, &reversed.replace("[0,null]", "[0.0,null]")));
        assert!(!run(&plan, &reversed.replace("\"same_0\"", "\"same_00\"")));
        assert!(!run(&plan, &reversed.replace("[0,", "[1,")));
    }
}

#[test]
fn skip_stops_at_every_non_json_byte_without_crossing_the_end() {
    // All four legal characters in runs on either side of word boundaries.
    for count in 0..=35 {
        for space in *b" \t\n\r" {
            let mut input = vec![b'\n'];
            input.extend(std::iter::repeat_n(space, count));
            let end = input.len();
            for byte in 0..=255 {
                if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                    continue;
                }
                input.push(byte);
                input.extend_from_slice(b"        ");
                let mut p = Cursor {
                    doc: &input,
                    pos: 0,
                };
                p.leading::<true>();
                assert_eq!(p.pos, end);
                input.truncate(end);
            }
            let mut p = Cursor {
                doc: &input,
                pos: 0,
            };
            p.leading::<true>();
            assert_eq!(p.pos, end);
        }
    }
}

#[test]
fn an_unrelated_hint_table_cannot_validate_a_different_key() {
    // When two objects share their outer tags, a reused table can select
    // an unrelated field or no field at all. Force each possible result.
    let mut plan = load(r#"{"one":1,"two":2,"three":3}"#);
    for hint in [0u8, 1, 2, 255] {
        plan.names[plan.directory + 2..].fill(hint);
        assert!(run(&plan, r#"{"two":2,"three":3,"one":1}"#));
        assert!(run(&plan, r#"{"one":1, "two":2, "\u0074hree":3}"#));
        assert!(!run(&plan, r#"{"two":1,"three":3,"one":1}"#));
        assert!(!run(&plan, r#"{"two":2,"three":3,"twu":2}"#));
        assert!(!run(&plan, r#"{"two":2,"three":3,"\u0074wo":2}"#));
    }
}

#[test]
fn short_fields_ignore_only_bytes_beyond_the_exact_span() {
    // Every key, colon and member length crosses the word and vector
    // boundaries in either compact or pretty-printed input.
    for n in 0..=35 {
        let value = "v".repeat(n);
        let key = "k".repeat(n);
        let expected = format!(r#"{{"{key}":"{value}","p":0,"rest":"{}"}}"#, "x".repeat(34));
        let p = load(&expected);
        for gap in ["", " ", "\r\n  "] {
            let actual = format!(
                r#"{{"p":0,{gap}"{key}":{gap}"{value}","rest":{gap}"{}"}}"#,
                "x".repeat(34)
            );
            assert!(run(&p, &actual));
            let start = actual.find(&format!(r#""{key}":"#)).unwrap();
            let end = start + 5 + gap.len() + 2 * n;
            for i in start..end {
                let mut bytes = actual.as_bytes().to_vec();
                bytes[i] = 0x1f;
                assert!(
                    !run(&p, std::str::from_utf8(&bytes).unwrap()),
                    "byte {i} of {actual:?}"
                );
            }
            // A short final buffer uses the bounded tail comparison.
            let last = format!(
                r#"{{"p":0,"rest":"{}",{gap}"{key}":{gap}"{value}"}}"#,
                "x".repeat(34)
            );
            assert!(run(&p, &last));
            assert!(!run(&p, &last[..last.len() - 2]));
        }
    }
}
