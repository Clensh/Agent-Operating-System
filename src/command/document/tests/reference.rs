use super::{build, load, run};

#[test]
fn keep_literal_number_spelling_without_numeric_conversion() {
    for s in [
        "-0",
        "0e+0",
        "1.230000",
        "-12.30E-41",
        "1e999999999999999",
        "99",
        "123456789012345678901234567890",
    ] {
        let doc = format!(r#"[{s},{{"num":{s}}},true,false,null]"#);
        let plan = load(&doc);
        assert!(run(&plan, &doc.replace(',', ", ")));
        assert!(!run(&plan, &doc.replacen(s, &format!("{s}0"), 1)));
    }
}

#[test]
fn malformed_reference_cannot_become_a_successful_byte_match() {
    for s in [
        "",
        "+9",
        "-",
        "01",
        "-01",
        "00",
        "-.5",
        ".1",
        "1.",
        "1.d",
        "0E+",
        "0.E1",
        "0e-",
        "1E.9",
        "0x0",
        "NaN",
        "-Infinity",
        "1_0",
        "trUe",
        "fals",
        "nul",
        "nullx",
        "\u{b}1",
        "0 false",
        "TRUE",
        "[1,]",
        "[,]",
        "[1,,3]",
        "[1 2]",
        r#"{"x":0 "q":1}"#,
        r#"{"x":0,}"#,
        r#"{"x"2}"#,
        r#"{"x":}"#,
        r#"{"x":1]"#,
        r#""\x01""#,
        r#""\ud800""#,
        r#""\udc00""#,
        "\u{feff}[]",
    ] {
        for input in [
            s.to_owned(),
            format!("[null,{s},1]"),
            format!(r#"{{"k":{s}}}"#),
        ] {
            assert!(build(input.into_bytes()).is_err(), "{s:?}");
        }
    }
    for bad in (0..32).chain([0x80, 0xc0, 0xf5, 0xff]) {
        for mut bytes in [br#"{"key":"str"}"#.to_vec(), br#"["abc","def"]"#.to_vec()] {
            for i in [3, 9] {
                let b = bytes[i];
                bytes[i] = bad;
                assert!(build(bytes.clone()).is_err(), "{bytes:?}");
                bytes[i] = b;
            }
        }
    }
}

#[test]
fn nested_block_indexes_share_space_with_escaped_names() {
    let rows = (0..131)
        .map(|i| format!(r#"{{"\t":{{"\t":{i}}},"w":["word",null,1]}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let doc = format!(r#"{{"\n":[{rows}],"z":[{rows}],"\r":0}}"#);
    let p = load(&doc);
    assert!(p.names.len() <= doc.len());
    let last = rows.rfind("130").unwrap();
    let mut formatted = rows.clone();
    formatted.insert_str(last, "\n    ");
    let actual = format!(r#"{{"z":[{formatted}],"\u000d":0,"\n":[{formatted}]}}"#);
    assert!(run(&p, &actual));
    assert!(!run(&p, &actual.replacen("130", "1300", 1)));
    assert!(!run(&p, &actual.replacen(r#""w":"#, r#""\u0009":"#, 1)));
    assert!(run(&p, &actual));
}

#[test]
fn formatted_sequence_checks_reordered_fields_and_reports_actual_offsets() {
    // The target follows another document and ends before the outer bracket.
    let rows = r#"{"note":"a, b","n":-11.50},"#.repeat(120);
    let doc = format!(r#"[{rows}{{"tail":-92.00,"key":true}}]"#);
    let plan = load(&format!(r#"[{{"n":0}},{doc}]"#));
    let root = plan.sequence(2).unwrap().nth(1).unwrap() as usize;
    let check = |bytes: &str| plan.compare_at(root, bytes.as_bytes(), super::limit());
    let pretty = doc.replace("\":", "\" : ").replace("},", "},\r\n   ");
    let position = pretty.find("-92.00").unwrap();
    assert_eq!(check(&pretty), Ok(()));
    assert_eq!(check(&pretty.replace("-92.00", "-92.0")), Err(position));
    assert_eq!(check(&pretty.replace("-92.00", "-9 2.00")), Err(position));
    let other = pretty.replace(
        r#""tail" : -92.00,"key" : true"#,
        r#""\u006Bey":true,"tail":-92.00"#,
    );
    assert_ne!(other, pretty);
    assert_eq!(check(&other), Ok(()));
    assert!(check(&other.replace("\"tail\"", r#""key""#)).is_err());
    assert!(check(&pretty.replace("a, b", "a,b")).is_err());
    let end = pretty.len();
    assert_eq!(check(&(pretty + " true")), Err(end + 1));
}

#[test]
fn late_layout_changes_keep_array_boundaries_and_exact_offsets() {
    // This array belongs to the second reference. It starts at a different
    // raw offset in each document, including the enclosing sequence.
    let row = r#"{"note":"tabs,\tand \"quotes\"","values":[-12.40,90,true]},"#;
    let prefix = format!(r#"{{"rows":[{}"#, row.repeat(256));
    let tail = r#"{"n":-12.40,"x":null}],"end":2}"#;
    let plan = load(&format!(r#"[0,{prefix}{tail}]"#));
    let root = plan.sequence(2).unwrap().nth(1).unwrap() as usize;
    let run = |s: &str| plan.compare_at(root, s.as_bytes(), super::limit());
    let prefix = format!(
        "\n\t{}",
        prefix.replace("\":", "\"  : ").replace("},", "},\r\n ")
    );
    let doc = format!("{prefix}{tail}");
    let changed = doc.rfind("-12.40").unwrap();
    assert_eq!(run(&doc), Ok(()));
    assert_eq!(
        run(&format!(r#"{prefix}{{"x": null, "n":-12.40}}],"end":2}}"#)),
        Ok(())
    );
    for invalid in ["-12.4", "- 12.40", "null", "1e+", "0 0"] {
        let wrong = format!("{}{}{}", &doc[..changed], invalid, &doc[changed + 6..]);
        assert_eq!(run(&wrong), Err(changed));
    }
    for bad in ["12", "0.1", "true", "null", "1 ,", ",,", "\\", "\0", ""] {
        let comma = prefix.rfind(',').unwrap();
        let actual = format!("{}{bad}{tail}", &prefix[..comma]);
        assert_eq!(
            run(&actual),
            Err(comma + usize::from(bad == ",,")),
            "{bad:?}"
        );
    }
    assert_eq!(
        run(&format!(r#"{prefix}{{"n":-12.40,"n":null}}],"end":2}}"#)),
        Err(prefix.len() + 12)
    );
}
