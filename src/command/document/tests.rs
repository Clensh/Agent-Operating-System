use super::Plan;
use std::time::{Duration, Instant};
fn limit() -> Instant {
    Instant::now() + Duration::from_secs(10)
}
fn build(text: Vec<u8>) -> anyhow::Result<Plan> {
    Plan::build(text, 1, limit())
}

fn load(reference: &str) -> Plan {
    build(reference.as_bytes().to_vec()).unwrap()
}

fn run(plan: &Plan, actual: &str) -> bool {
    plan.compare(actual.as_bytes(), limit()).is_ok()
}

#[test]
fn nested_objects_ignore_member_order_but_every_value_must_match() {
    let gold = r#"{"n":9007199254740993, "menu":{"text":"a\\b \ud834\udd1e","ok":true}, "answers":[null,{},[],false,1.00]}"#;
    let plan = load(gold);
    let same = r#" { "answers" : [ null, { }, [ ], false, 1.00 ], "menu":{"ok":true,"text":"a\u005Cb 𝄞"},"\u006e":9007199254740993} "#;
    assert!(run(&plan, gold));
    assert!(run(&plan, same));
    for wrong in [
        same.replace("993", "992"),
        same.replace("1.00", "1.0"),
        same.replace("null, { }", "{},null"),
        same.replace("[ ],", ""),
        same.replace(r#""ok":true"#, r#""ok":true,"ok":true"#),
        same.replace("text", "ok"),
        same.replace("true", "null"),
        same.replace("𝄞", "𝄟"),
        same.replace("answers", "answer"),
        same.replace(r#""ok":true,"#, ""),
        same.to_owned() + "true",
        String::new(),
    ] {
        assert!(!run(&plan, &wrong), "{wrong}");
    }
    assert!(run(&plan, same));
}

#[test]
fn reject_ambiguous_or_malformed_json_including_equivalent_escaped_names() {
    let plan = load(r#"{"x":1,"y":1}"#);
    for value in [
        r#"{"x":1,"\u0078":1}"#,
        r#"{"x":1,"x":1}"#,
        r#""\uD800""#,
        r#"{"\udfff":1}"#,
        r#"{"x":1,}"#,
        r#"{"x":1,"y":1}{}"#,
        r#"[[],"bad\p"]"#,
        "001",
        "-1.e9",
        "nan",
        "[",
        "null null",
        "{} x",
        " ",
    ] {
        assert!(build(value.as_bytes().to_vec()).is_err(), "{value}");
        assert!(!run(&plan, value));
    }
    assert!(build(vec![b'"', 255, b'"']).is_err());
    let deeply_nested = "[".repeat(128) + &"]".repeat(128);
    assert!(build(deeply_nested.into_bytes()).is_err());
}

#[test]
fn roots_and_lengths_are_significant() {
    for s in [
        "1e8000",
        "-0",
        "null",
        "false",
        r#""""#,
        r#""{}\"""#,
        r#"{"":true}"#,
        "[]",
        "{}",
    ] {
        let p = load(s);
        assert!(run(&p, &format!(" \r\n{s}\t   ")));
        assert!(!run(&p, &s[1..]));
        assert!(!run(&p, &(s.to_owned() + s)));
    }
}

#[test]
fn a_matching_hash_does_not_replace_a_full_key_check() {
    let mut p = load(r#"{"a":1}"#);
    p.keys[0].tag = p.tag(b"c");
    assert!(!run(&p, r#"{"c":1}"#));
}

#[test]
fn controls_and_depth_limits_apply_to_both_documents() {
    let p = load(r#"{"\t":"\u0000"}"#);
    assert!(run(&p, r#"{"\u0009":"\u0000"}"#));
    for raw in ["{\"\t\":\"\\u0000\"}", "{\"\\t\":\"\0\"}"] {
        assert!(!run(&p, raw));
        assert!(build(raw.as_bytes().to_vec()).is_err());
    }
    let deep = "[".repeat(64) + "42" + &"]".repeat(64);
    let p = load(&deep);
    assert!(run(&p, &deep.replace("[", "[ ")));
    assert!(build(format!("[{deep}]").into_bytes()).is_err());
}

#[tokio::test]
async fn an_expired_command_keeps_its_original_failure() {
    use crate::command::{Expected, step_observed};
    use std::{sync::Arc, time::Duration};
    let mut command = tokio::process::Command::new("sleep");
    command.arg("10");
    let expected = Expected::Document(Arc::new(load("true")));
    let out = step_observed(
        command,
        std::path::Path::new("."),
        Duration::ZERO,
        Some(expected),
        |_, _| {},
    )
    .await
    .unwrap();
    assert!(!out.ok);
    assert_eq!(out.reason, "Time limit exceeded");
    assert!(out.stdout_check.is_none());
}

#[test]
fn shared_prefix_ends_at_the_first_mismatch_and_cannot_follow_a_moved_key() {
    let a = "a".repeat(8192);
    let b = "b".repeat(8192);
    let doc = |first: &str, tail: &str| {
        format!(r#"[{{"data":["{a}"],"values":{{{first},"nested":{tail}}}}}]"#)
    };
    let ordered = format!(r#""a":"{a}","b":"{b}""#);
    let swapped = format!(r#""b":"{b}","a":"{a}""#);
    let reference = doc(&ordered, "1");
    let plan = load(&reference);
    assert!(run(&plan, &doc(&swapped, "1")));
    assert!(!run(&plan, &doc(&ordered, "2")));
    assert!(!run(&plan, &doc(&swapped, "1.0")));
    assert!(!run(&plan, &doc(&swapped.replace(&b, &a), "1")));
    assert!(!run(&plan, &reference[..reference.len() - 1]));
    for offset in [
        1,
        8,
        4095,
        4096,
        4097,
        8193,
        12297,
        16_432,
        reference.len() - 4,
    ] {
        let mut bad = reference.as_bytes().to_vec();
        bad[offset] ^= 1;
        assert!(plan.compare(&bad, limit()).is_err());
    }
}

#[test]
fn repeated_members_cannot_hide_across_word_boundaries() {
    let keys = (0..135)
        .map(|id| format!(r#""k{id}":0"#))
        .collect::<Vec<_>>();
    let plan = load(&format!(r#"{{{}}}"#, keys.join(",")));
    let fields = keys
        .iter()
        .rev()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(",");
    let actual = format!(r#"{{{fields}}}"#);
    assert!(run(&plan, &actual));
    for id in [63, 64, 127, 128] {
        assert!(!run(&plan, &actual.replace(&keys[id], &keys[id - 1])));
    }
}

#[test]
fn string_boundaries_reject_raw_controls_and_consume_only_the_quoted_token() {
    // All byte alignments and lengths either side of the 16-byte scan.
    for n in 0..=48 {
        let start = " ".repeat(n % 16);
        let prefix = "m".repeat(n);
        let gold = format!(r#"{start}{{"{prefix}\t": "{prefix}🙂\"", "tail":0}}"#);
        let plan = load(&gold);
        let check = format!(r#"{{"tail":0,"{prefix}\u0009":"{prefix}\uD83D\uDE42\u0022"}}"#);
        assert!(run(&plan, &check));
        assert!(!run(&plan, &check.replace(r"\u0009", "\t")));
        assert!(!run(&plan, &check.replace(r"\u0022", r"\uD800")));
        assert!(!run(&plan, &check.replace(r"\u0009", r"\q")));
        assert!(!run(&plan, &check.replace(r"\u0022", r"\u0022x")));
        let mut bad = format!(r#"{{"{prefix}\t":"{prefix}🙂\u0022","tail":0}}"#).into_bytes();
        let k = bad.iter().position(|&b| b >= 128).unwrap();
        bad[k] = 255;
        assert!(plan.compare(&bad, limit()).is_err());
    }
}

#[test]
fn escaped_value_cannot_consume_the_next_token_or_read_past_its_limit() {
    use super::Cursor;
    for escape in [r"\n", r"\u0061"] {
        let prefix = "x".repeat((1 << 20) - escape.len());
        let value = format!(r#""{prefix}{escape}","next""#);
        let mut cursor = Cursor {
            doc: value.as_bytes(),
            pos: 0,
        };
        assert_eq!(cursor.string::<true>().unwrap().len(), prefix.len() + 1);
        assert_eq!(&value[cursor.pos..], r#","next""#);
        let longer = format!(r#""{prefix}{escape}X""#);
        let mut invalid = Cursor {
            doc: longer.as_bytes(),
            pos: 0,
        };
        assert!(invalid.string::<true>().is_none());
        assert_eq!(invalid.pos, 0);
    }
}

mod arrays;
mod fields;
mod reference;
