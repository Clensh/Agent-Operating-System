use super::*;

fn read(xml: &str) -> Result<Summary> {
    parse(xml, Path::new("/job/work"))
}

#[test]
fn duplicates_disabled_tests_and_path_prefixes_are_unambiguous() {
    let source = r#"<testsuites tests="4" disabled="1"><testsuite name="io">
        <testcase name="read" time="0.5" file="/job/work/a"/>
        <testcase name="read" time="1.25" file="a"/>
        <testcase name="read" status="notrun" result="suppressed"/>
        <testcase name="skip" result="skipped" time="90"><skipped/></testcase>
        <system-out><![CDATA[<failure/>]]></system-out></testsuite></testsuites>"#;
    let summary = read(source).unwrap();
    assert_eq!(summary.passed(), 2);
    assert_eq!(summary.listed(), 4);
    assert_eq!(summary.totals.timed, 2);
    assert_eq!(summary.totals.disabled, 1);
    assert_eq!(summary.totals.skipped, 1);
    assert_eq!(summary.totals.case_us, 1_750_000);
    assert_eq!(summary.totals.slowest_us, 1_250_000);
    let id = summary.inventory_sha256;
    assert_eq!(
        read(&source.replace("/job/work/a", "a"))
            .unwrap()
            .inventory_sha256,
        id
    );
    assert_ne!(
        read(&source.replace("file=\"a\"", "file=\"b\""))
            .unwrap()
            .inventory_sha256,
        id
    );
    assert_ne!(
        read(&source.replace("name=\"io\"", "name=\"other\""))
            .unwrap()
            .inventory_sha256,
        id
    );
}

#[test]
fn no_success_from_malformed_incomplete_or_contradictory_xml() {
    for markup in [
        "<testsuite><testcase name='ok'/>",
        "<testsuite tests='2'><testcase name='ok'/></testsuite>",
        "<testsuite failures='1'><testcase name='ok'/></testsuite>",
        "<testsuite errors='-1'><testcase name='ok'/></testsuite>",
        "<testsuite skipped='1'><testcase name='ok'/></testsuite>",
        "<testsuite>partial<testcase name='ok'/></testsuite>",
        "<testsuite><testcase name='ok'>failed</testcase></testsuite>",
        "<testsuite status='failed'><testcase name='ok'/></testsuite>",
        "<testsuite><testcase name='x' status='passed' result='skipped'/></testsuite>",
        "<testsuite><testcase name='x' result='passed'><skipped/></testcase></testsuite>",
        "<testsuite><testcase name='x' status='disabled' result='skipped'/></testsuite>",
        "<testsuite><testcase name='x' status='notrun' result='completed'/></testsuite>",
        "<testsuite xmlns:a='urn:x' a:failures='1'><testcase name='ok'/></testsuite>",
        "<testsuite><testcase/></testsuite>",
        "<testsuite><testcase name='x' status='failed'/></testsuite>",
        "<testsuite><testcase name='x' result='pending'/></testsuite>",
        "<testsuite><testcase name='x'><skipped/><failure/></testcase></testsuite>",
        "<testsuite><testcase name='x'><error/></testcase></testsuite>",
        "<testsuite><testcase name='x'><system-out><failure/></system-out></testcase></testsuite>",
        "<testsuites><testsuite><properties><testcase name='hidden'/></properties></testsuite></testsuites>",
        "<testsuite xmlns='urn:unknown'><testcase name='x'/></testsuite>",
        "<!DOCTYPE testsuite><testsuite/>",
        "<!DOCTYPE x [<!ENTITY key 'case'>]><testsuite><testcase name='&key;'/></testsuite>",
        "<testsuite><testcase name='first' name='second'/></testsuite>",
    ] {
        assert!(read(markup).is_err(), "{markup}");
    }
    assert!(
        read(&format!(
            "{}{}",
            "<testsuite>".repeat(40),
            "</testsuite>".repeat(40)
        ))
        .is_err()
    );
}

#[test]
fn captured_output_and_parameter_values_do_not_consume_the_attribute_budget() {
    let banner = "=".repeat(310_000);
    let params = format!("case='a > b' {}", "=".repeat(1200));
    let xml = format!(
        r#"<testsuite><testcase name="{params}"><system-out>{banner}</system-out>
        <system-err><![CDATA[{banner}]]></system-err></testcase></testsuite>"#
    );
    assert_eq!(read(&xml).unwrap().passed(), 1);
    let mut tag = String::from(r#"<testsuite><testcase name="a > b""#);
    for i in 0..1023 {
        tag.push_str(&format!(" a{i}='\"'"));
    }
    assert!(read(&format!("{tag}/></testsuite>")).is_ok());
    assert!(read(&format!("{tag} extra='0'/></testsuite>")).is_err());
}

#[test]
fn missing_or_nonnumeric_times_never_invent_an_execution_cost() {
    let s=read("<testsuite><testcase name='a'/><testcase name='b' time='nan'/><testcase name='c' time='-1'/></testsuite>").unwrap();
    assert_eq!(s.passed(), 3);
    assert_eq!((s.totals.timed, s.totals.case_us), (0, 0));
}

#[test]
fn junit_ranked_timings_preserve_zeros_ties_and_a_partial_clock() {
    // Nearest ranks for twenty measurements are 10 and 19. Skipped,
    // disabled and untimed cases must stay out of both denominators.
    let mut xml = String::from("<testsuite>");
    for i in (0..20).rev() {
        let v = if i == 10 { 9 } else { i };
        xml.push_str(&format!(r#"<testcase name="v{i}" time="0.{v:03}"/>"#));
    }
    xml.push_str(
        r#"<testcase name="cold"/><testcase name="slow" time="60"><skipped/></testcase>
        <testcase name="never" time="120" status="notrun"/></testsuite>"#,
    );
    let summary = read(&xml).unwrap();
    let data = serde_json::to_value(&summary).unwrap();
    assert_eq!(data["timed"], 20);
    assert_eq!(data["p50_us"], 9_000);
    assert_eq!(data["p95_us"], 18_000);
    assert_eq!(data["slowest_us"], 19_000);
    assert!(detail(&data).unwrap().contains("18 ms p95"));
    let one = read(r#"<testsuite><testcase name="x" time="0"/></testsuite>"#).unwrap();
    let one = serde_json::to_value(&one).unwrap();
    assert_eq!(one["p50_us"], 0);
    assert_eq!(one["p95_us"], 0);
    let none = read(r#"<testsuite><testcase name="x"/></testsuite>"#).unwrap();
    let none = serde_json::to_value(&none).unwrap();
    assert!(none.get("p50_us").is_none() && none.get("p95_us").is_none());
}

#[test]
fn bound_namespace_bookkeeping_before_building_the_tree() {
    // Declarations shadow older bindings and can make a parser copy inherited
    // names. Ordinary text in test data must not count as a declaration.
    let values = "xmlns:example=&quot;logs&quot; ".repeat(1200);
    let sample = "<testcase xmlns:meta='urn:qa' name='ok'/>";
    let report = |count| {
        format!(
            "<testsuite name='{values}'><system-out><![CDATA[{values}]]></system-out>{}</testsuite>",
            sample.repeat(count)
        )
    };
    assert_eq!(read(&report(1024)).unwrap().passed(), 1024);
    assert!(read(&report(1025)).is_err());
    let just_tags = format!("<testsuite>{}</testsuite>", sample.repeat(1025));
    assert!(read(&just_tags).is_err());
}

#[test]
fn surefire_schema_location_is_inert_metadata_only_on_the_root() {
    // The location is a hint, never a document to fetch. The expanded
    // attribute name matters, independent of the chosen namespace prefix.
    let suite = r#"<testsuite name="ProbeTest" tests="1" failures="0" errors="0" skipped="0""#;
    let case = r#"<testcase classname="ProbeTest" name="path" time="0.012"/>"#;
    let attr = r#"xmlns:hint="http://www.w3.org/2001/XMLSchema-instance" hint:noNamespaceSchemaLocation="file:///absent.xsd""#;
    let xml = format!("{suite} {attr}>{case}</testsuite>");
    let expected = read(&format!("{suite}>{case}</testsuite>")).unwrap();
    let result = read(&xml).unwrap();
    assert_eq!(result.inventory_sha256, expected.inventory_sha256);
    assert_eq!((result.passed(), result.totals.case_us), (1, 12_000));
    assert!(read(&xml.replace("noNamespaceSchemaLocation", "failures")).is_err());
    assert!(read(&xml.replace("2001/XMLSchema-instance", "2001/unknown")).is_err());
    let nested = format!("<testsuites>{xml}</testsuites>");
    assert!(read(&nested).is_err());
}

#[test]
fn large_system_out_logs_pass_density_and_reject_attribute_bombs() {
    let log = "line of output without markup\n".repeat(400);
    let ok = format!(
        r#"<testsuite tests="1"><system-out>{log}</system-out><testcase name="a" time="0.005"/></testsuite>"#
    );
    assert_eq!(read(&ok).unwrap().passed(), 1);
    let bomb = format!(
        "<testsuite {}><testcase name='a'/></testsuite>",
        (0..1025)
            .map(|i| format!("a{i}='>'"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    assert!(read(&bomb).is_err());
}
