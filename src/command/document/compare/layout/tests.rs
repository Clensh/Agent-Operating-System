use super::{Layout, equivalent};
use std::time::{Duration, Instant};

fn prove(padded: &[u8], compact: &[u8]) -> bool {
    matches!(
        equivalent::<false>(padded, compact, Instant::now() + Duration::from_secs(5)),
        Layout::Equal
    )
}

#[test]
fn legal_spaces_survive_every_alignment_and_escape_carry() {
    if !super::vector::available() {
        return;
    }
    for shift in 0..64 {
        for run in [0, 1, 2, 3, 61, 62, 63, 64, 65, 66, 127, 128, 129] {
            let slashes = "\\".repeat(run);
            let ending = if run % 2 == 0 { "" } else { "\"," };
            let value = format!(
                "\"{}{}{} a, : [ ] {{ }} 𝄞 \\\\\"",
                "x".repeat(shift),
                slashes,
                ending
            );
            let compact = format!("[{value},{{\"λ\":-1.34E+10}},true,null]");
            let padded = format!(
                "\n[ {value} \t,\r\n {{ \"λ\"\t:\n -1.34E+10{} }} ,true ,null ]\n",
                " ".repeat(shift + 64)
            );
            assert!(
                prove(padded.as_bytes(), compact.as_bytes()),
                "{shift} {run}"
            );
            assert!(!prove(
                padded.replace(" a,", "  a,").as_bytes(),
                compact.as_bytes()
            ));
            assert!(!prove(
                padded.as_bytes(),
                compact.replace(" a,", "a,").as_bytes()
            ));
        }
    }
}

#[test]
fn whitespace_cannot_join_pieces_of_a_token_or_hide_an_extra_byte() {
    if !super::vector::available() {
        return;
    }
    for shift in 0..64 {
        for gap in [1, 2, 17, 63, 64, 65, 128, 129] {
            let start = " ".repeat(shift);
            let space = "\t".repeat(gap);
            for (head, tail) in [
                ("-", "1"),
                ("1", "2"),
                ("0", ".5"),
                ("2e", "-1"),
                ("t", "rue"),
                ("nul", "l"),
                ("\"a,", "b\""),
            ] {
                let plain = format!("[{head}{tail}]");
                let split = format!("{start}[ {head}{space}{tail} ] ");
                assert!(
                    !prove(split.as_bytes(), plain.as_bytes()),
                    "{shift} {gap} {plain}"
                );
            }
            let whole = format!("{start}[ 6{space},true{space}]");
            assert!(prove(whole.as_bytes(), b"[6,true]"));
            assert!(!prove(whole.as_bytes(), b"[6,true]\0"));
            assert!(!prove((whole + "\0").as_bytes(), b"[6,true]"));
        }
    }
}

#[test]
fn every_raw_byte_inside_and_outside_quotes_is_accounted_for() {
    if !super::vector::available() {
        return;
    }
    for c in 0..=255 {
        for offset in [0, 15, 16, 31, 32, 62, 63, 64, 126, 127] {
            let mut raw = vec![b' '; offset];
            raw.extend([b'[', c, b'3', b']']);
            assert_eq!(
                prove(&raw, b"[3]"),
                matches!(c, b' ' | b'\r' | b'\n' | b'\t'),
                "{offset} {c}"
            );
            raw.truncate(offset);
            raw.extend([b'"', b',', c, b':', b'"']);
            assert!(!prove(&raw, br#"",:""#), "{offset} {c}");
        }
    }
}

#[test]
fn long_input_checks_deadline_before_accepting() {
    if !super::vector::available() {
        return;
    }
    let repeated = format!("[{}0]", " 0, 1, 2 ,".repeat(16384));
    let compact = format!("[{}0]", "0,1,2,".repeat(16384));
    assert!(matches!(
        equivalent::<false>(repeated.as_bytes(), compact.as_bytes(), Instant::now()),
        Layout::Unknown
    ));
}

#[test]
fn both_sides_can_have_layout_without_skipping_string_spaces_or_broken_numbers() {
    if !super::vector::available() {
        return;
    }
    let row = r#"{"x": "a, b : c", "v": -2.000e-1}"#;
    let rows = std::iter::repeat_n(row, 96).collect::<Vec<_>>().join(", ");
    let compact = format!("[ {rows} ]");
    for shift in [0, 1, 7, 15, 16, 30, 31, 32, 55, 62, 63, 64, 255] {
        let pad = " ".repeat(shift);
        let spaced = rows.replace("\": ", &format!("\"\t:\n{pad}"));
        let doc = format!("\n[\n{pad}{spaced}\n]\r");
        assert!(prove(doc.as_bytes(), compact.as_bytes()));
        assert!(!prove(
            doc.replace("b : c", "b :  c").as_bytes(),
            compact.as_bytes()
        ));
        assert!(!prove(
            doc.as_bytes(),
            compact.replace("-2.000e-1", "-2.0 00e-1").as_bytes()
        ));
    }
}

#[test]
fn dense_layout_is_selected_while_long_untouched_values_keep_the_normal_matcher() {
    if !super::vector::available() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let plain = format!("[{}0]", "10,20,30,".repeat(420));
    let padded = plain.replace(',', ", \n");
    assert!(matches!(
        super::compare(plain.as_bytes(), padded.as_bytes(), deadline),
        Layout::Equal
    ));
    assert!(matches!(
        super::compare(padded.as_bytes(), plain.as_bytes(), deadline),
        Layout::Equal
    ));
    let text = format!("[\"{}\"]", "x".repeat(8192));
    let one_edit = text.replace('[', &format!("[{}", " ".repeat(512)));
    assert!(matches!(
        super::compare(text.as_bytes(), one_edit.as_bytes(), deadline),
        Layout::Unknown
    ));
}

#[test]
fn locate_verified_children_in_the_actual_document() {
    if !super::vector::available() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut raw = String::new();
    let mut ends = Vec::new();
    // Exercise every possible position of a separator, including a block
    // of only whitespace, a quoted delimiter and an odd escape carry.
    for i in 0..192 {
        raw.push_str(&format!(
            r#""a \",b [{}] {}""#,
            i,
            "\\".repeat(2 * (i % 33))
        ));
        ends.push(raw.len());
        raw.push(',');
        raw.push_str(&" ".repeat(i % 89));
    }
    raw.push('0');
    let body = format!("[{raw}]");
    let mut consumed = 1;
    let mut pos = 0;
    for (i, &end) in ends.iter().enumerate() {
        let start = pos;
        let space = if i == 0 { 0 } else { (i - 1) % 89 };
        consumed += end - start - space;
        assert_eq!(
            super::position::locate(body.as_bytes(), 1, 1, consumed, deadline),
            Some(1 + end)
        );
        assert_eq!(
            super::position::locate(body.as_bytes(), 2, 1, consumed, deadline),
            None
        );
        pos = end;
    }
    assert_eq!(
        super::position::locate(body.as_bytes(), 1, 1, usize::MAX, deadline),
        None
    );
    assert_eq!(
        super::position::locate(body.as_bytes(), 1, 1, consumed, Instant::now()),
        None
    );
}
