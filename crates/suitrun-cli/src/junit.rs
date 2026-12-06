//! JUnit XML → bulk result items.

use anyhow::{bail, Result};
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::model::{blank_to_none, join_parts, readable_comment, ParsedCase, RawFailure};

#[derive(Clone, Default)]
struct FailurePart {
    failure_type: Option<String>,
    message: Option<String>,
    stack: String,
}

struct OpenCase {
    name: Option<String>,
    classname: Option<String>,
    elapsed_ms: Option<i32>,
    status: &'static str,
    parts: Vec<FailurePart>,
    current: Option<FailurePart>,
    /// Surefire `<rerunFailure>` / `<flakyFailure>` / `<flakyError>` / `<rerunError>`.
    prior_attempts: Vec<FailurePart>,
    capturing_prior: bool,
    stdout: String,
    stderr: String,
    attempt: Option<i32>,
    retry: Option<i32>,
    skip_message: Option<String>,
}

impl OpenCase {
    fn new() -> Self {
        Self {
            name: None,
            classname: None,
            elapsed_ms: None,
            status: "passed",
            parts: Vec::new(),
            current: None,
            prior_attempts: Vec::new(),
            capturing_prior: false,
            stdout: String::new(),
            stderr: String::new(),
            attempt: None,
            retry: None,
            skip_message: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Capture {
    Stack,
    Stdout,
    Stderr,
}

/// Map each `<testcase>` to one or more results. Failure type, message, stack,
/// and system-out/err stay in `raw_failure`. `comment` is a short summary.
///
/// Surefire `<flakyFailure>` / `<flakyError>` / `<rerunFailure>` / `<rerunError>`
/// become their own failed rows with `attempt` 1..N. The primary
/// `<failure>` / `<error>` (or a final pass) is attempt N+1.
pub fn parse_junit_xml(xml: &str) -> Result<Vec<ParsedCase>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut cases = Vec::new();
    let mut buf = Vec::new();
    let mut open: Option<OpenCase> = None;
    let mut capture: Vec<Capture> = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = local_name(e.name());
                match tag.as_str() {
                    "testcase" => {
                        let mut current = OpenCase::new();
                        apply_testcase_attrs(&mut current, &attr_pairs(&e));
                        open = Some(current);
                        capture.clear();
                    }
                    "failure" | "error" => {
                        if let Some(current) = open.as_mut() {
                            current.status = "failed";
                            flush_part(current);
                            current.capturing_prior = false;
                            current.current = Some(part_from_attrs(&attr_pairs(&e)));
                            capture.push(Capture::Stack);
                        }
                    }
                    "flakyFailure" | "flakyError" | "rerunFailure" | "rerunError" => {
                        if let Some(current) = open.as_mut() {
                            flush_part(current);
                            current.capturing_prior = true;
                            current.current = Some(part_from_attrs(&attr_pairs(&e)));
                            capture.push(Capture::Stack);
                        }
                    }
                    "skipped" => {
                        if let Some(current) = open.as_mut() {
                            if current.status != "failed" {
                                current.status = "skipped";
                            }
                            if let Some(message) = attr(&attr_pairs(&e), b"message") {
                                current.skip_message = blank_to_none(message);
                            }
                        }
                    }
                    "system-out" => capture.push(Capture::Stdout),
                    "system-err" => capture.push(Capture::Stderr),
                    "property" => {
                        if let Some(current) = open.as_mut() {
                            apply_property(current, &attr_pairs(&e));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = local_name(e.name());
                let attrs = attr_pairs(&e);
                match tag.as_str() {
                    "testcase" => {
                        let mut current = OpenCase::new();
                        apply_testcase_attrs(&mut current, &attrs);
                        cases.extend(finish_cases(&current));
                    }
                    "failure" | "error" => {
                        if let Some(current) = open.as_mut() {
                            current.status = "failed";
                            flush_part(current);
                            current.parts.push(part_from_attrs(&attrs));
                        }
                    }
                    "flakyFailure" | "flakyError" | "rerunFailure" | "rerunError" => {
                        if let Some(current) = open.as_mut() {
                            flush_part(current);
                            current.prior_attempts.push(part_from_attrs(&attrs));
                        }
                    }
                    "skipped" => {
                        if let Some(current) = open.as_mut() {
                            if current.status != "failed" {
                                current.status = "skipped";
                            }
                            if let Some(message) = attr(&attrs, b"message") {
                                current.skip_message = blank_to_none(message);
                            }
                        }
                    }
                    "property" => {
                        if let Some(current) = open.as_mut() {
                            apply_property(current, &attrs);
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                let text = t.unescape().unwrap_or_default();
                append_text(open.as_mut(), capture.last().copied(), &text);
            }
            Ok(Event::CData(t)) => {
                let text = String::from_utf8_lossy(t.as_ref());
                append_text(open.as_mut(), capture.last().copied(), &text);
            }
            Ok(Event::End(e)) => {
                let tag = local_name(e.name());
                match tag.as_str() {
                    "failure" | "error" => {
                        pop_capture(&mut capture, Capture::Stack);
                        if let Some(current) = open.as_mut() {
                            flush_part(current);
                        }
                    }
                    "flakyFailure" | "flakyError" | "rerunFailure" | "rerunError" => {
                        pop_capture(&mut capture, Capture::Stack);
                        if let Some(current) = open.as_mut() {
                            flush_prior(current);
                        }
                    }
                    "system-out" => pop_capture(&mut capture, Capture::Stdout),
                    "system-err" => pop_capture(&mut capture, Capture::Stderr),
                    "testcase" => {
                        if let Some(current) = open.take() {
                            cases.extend(finish_cases(&current));
                        }
                        capture.clear();
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("invalid JUnit XML: {e}"),
            _ => {}
        }
        buf.clear();
    }

    Ok(cases)
}

fn finish_cases(open: &OpenCase) -> Vec<ParsedCase> {
    let Some(title) = open.name.clone().filter(|t| !t.is_empty()) else {
        return Vec::new();
    };
    let external_key = match &open.classname {
        Some(classname) if !classname.is_empty() => format!("{classname}.{title}"),
        _ => title.clone(),
    };

    let mut out = Vec::new();
    for (idx, part) in open.prior_attempts.iter().enumerate() {
        let attempt = (idx as i32).saturating_add(1);
        let mut raw = raw_from_parts(std::slice::from_ref(part), None, None);
        if let Some(raw) = raw.as_mut() {
            raw.cap();
        }
        let raw = raw.filter(|item| !item.is_empty());
        let comment = readable_comment(
            raw.as_ref().and_then(|item| item.failure_type.as_deref()),
            raw.as_ref().and_then(|item| item.message.as_deref()),
            raw.as_ref().and_then(|item| item.stack.as_deref()),
        );
        out.push(ParsedCase {
            external_key: external_key.clone(),
            title: title.clone(),
            status: "failed".into(),
            comment,
            elapsed_ms: None,
            attempt: Some(attempt),
            raw_failure: raw,
            artifacts: Vec::new(),
        });
    }

    let status = match open.status {
        "skipped" => "blocked",
        "failed" => "failed",
        _ => "passed",
    };
    let mut raw = raw_from_parts(&open.parts, open.current.as_ref(), Some(open));
    if let Some(raw) = raw.as_mut() {
        raw.cap();
    }
    let raw = raw.filter(|item| !item.is_empty());
    let comment = if status == "blocked" {
        crate::model::truncate_chars(
            crate::model::first_line(open.skip_message.as_deref().unwrap_or("")),
            500,
        )
    } else if status == "failed" {
        readable_comment(
            raw.as_ref().and_then(|item| item.failure_type.as_deref()),
            raw.as_ref().and_then(|item| item.message.as_deref()),
            raw.as_ref().and_then(|item| item.stack.as_deref()),
        )
    } else {
        String::new()
    };
    let attempt = if !open.prior_attempts.is_empty() {
        Some((open.prior_attempts.len() as i32).saturating_add(1))
    } else {
        open.attempt
            .or_else(|| open.retry.map(|retry| retry.saturating_add(1)))
    };
    out.push(ParsedCase {
        external_key,
        title,
        status: status.to_string(),
        comment,
        elapsed_ms: open.elapsed_ms,
        attempt,
        raw_failure: raw,
        artifacts: Vec::new(),
    });
    out
}

fn raw_from_parts(
    parts: &[FailurePart],
    current: Option<&FailurePart>,
    open: Option<&OpenCase>,
) -> Option<RawFailure> {
    let mut all = parts.to_vec();
    if let Some(current) = current {
        all.push(current.clone());
    }
    let failure_type = all.iter().find_map(|part| part.failure_type.clone());
    let messages: Vec<String> = all.iter().filter_map(|part| part.message.clone()).collect();
    let stacks: Vec<String> = all
        .iter()
        .map(|part| part.stack.clone())
        .filter(|stack| !stack.trim().is_empty())
        .collect();
    let (stdout, stderr) = match open {
        Some(open) => (blank_to_none(&open.stdout), blank_to_none(&open.stderr)),
        None => (None, None),
    };
    let raw = RawFailure {
        failure_type,
        message: join_parts(&messages),
        stack: join_parts(&stacks),
        stdout,
        stderr,
    };
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

fn flush_part(current: &mut OpenCase) {
    if let Some(part) = current.current.take() {
        if current.capturing_prior {
            current.prior_attempts.push(part);
        } else {
            current.parts.push(part);
        }
    }
    current.capturing_prior = false;
}

fn flush_prior(current: &mut OpenCase) {
    current.capturing_prior = true;
    flush_part(current);
}

fn append_text(open: Option<&mut OpenCase>, capture: Option<Capture>, text: &str) {
    let (Some(open), Some(capture)) = (open, capture) else {
        return;
    };
    if text.is_empty() {
        return;
    }
    match capture {
        Capture::Stack => {
            let part = open.current.get_or_insert_with(FailurePart::default);
            if !part.stack.is_empty() {
                part.stack.push('\n');
            }
            part.stack.push_str(text);
        }
        Capture::Stdout => open.stdout.push_str(text),
        Capture::Stderr => open.stderr.push_str(text),
    }
}

fn pop_capture(capture: &mut Vec<Capture>, expected: Capture) {
    if capture
        .last()
        .is_some_and(|item| std::mem::discriminant(item) == std::mem::discriminant(&expected))
    {
        capture.pop();
    }
}

fn apply_testcase_attrs(current: &mut OpenCase, attrs: &[(Vec<u8>, String)]) {
    if let Some(name) = attr(attrs, b"name") {
        current.name = Some(name);
    }
    if let Some(classname) = attr(attrs, b"classname") {
        current.classname = Some(classname);
    }
    if let Some(time) = attr(attrs, b"time") {
        current.elapsed_ms = time_to_ms(&time);
    }
}

fn part_from_attrs(attrs: &[(Vec<u8>, String)]) -> FailurePart {
    FailurePart {
        failure_type: attr(attrs, b"type").and_then(|value| blank_to_none(value)),
        message: attr(attrs, b"message").and_then(|value| blank_to_none(value)),
        stack: String::new(),
    }
}

fn apply_property(current: &mut OpenCase, attrs: &[(Vec<u8>, String)]) {
    let Some(name) = attr(attrs, b"name") else {
        return;
    };
    let Some(value) = attr(attrs, b"value") else {
        return;
    };
    let Ok(parsed) = value.trim().parse::<i32>() else {
        return;
    };
    if parsed < 0 {
        return;
    }
    match name.to_ascii_lowercase().as_str() {
        "attempt" => current.attempt = Some(parsed),
        "retry" => current.retry = Some(parsed),
        _ => {}
    }
}

fn time_to_ms(value: &str) -> Option<i32> {
    let secs: f64 = value.parse().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let ms = secs * 1000.0;
    if ms > i32::MAX as f64 {
        Some(i32::MAX)
    } else {
        Some(ms as i32)
    }
}

fn attr(attrs: &[(Vec<u8>, String)], name: &[u8]) -> Option<String> {
    attrs
        .iter()
        .find(|(key, _)| key.as_slice() == name)
        .map(|(_, value)| value.clone())
}

fn attr_pairs(e: &quick_xml::events::BytesStart<'_>) -> Vec<(Vec<u8>, String)> {
    e.attributes()
        .flatten()
        .map(|attr| {
            let key = attr.key.local_name().as_ref().to_vec();
            let value = attr
                .unescape_value()
                .map(|text| text.into_owned())
                .unwrap_or_default();
            (key, value)
        })
        .collect()
}

fn local_name(name: quick_xml::name::QName<'_>) -> String {
    String::from_utf8_lossy(name.local_name().as_ref()).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CiContext;

    #[test]
    fn parses_junit_with_title_and_key() {
        let xml = r#"<?xml version="1.0"?>
        <testsuite>
          <testcase classname="SR" name="1001 login" time="0.5"/>
          <testcase name="Verify behavior for scenario 2" time="0.1">
            <failure message="boom"/>
          </testcase>
        </testsuite>"#;
        let ctx = CiContext::default();
        let results: Vec<_> = parse_junit_xml(xml)
            .unwrap()
            .iter()
            .map(|case| case.to_bulk_item(&ctx))
            .collect();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["case_external_key"], "SR.1001 login");
        assert_eq!(results[0]["case_title"], "1001 login");
        assert_eq!(results[0]["status"], "passed");
        assert!(results[0].get("raw_failure").is_none());
        assert_eq!(results[1]["status"], "failed");
        assert_eq!(results[1]["case_title"], "Verify behavior for scenario 2");
        assert_eq!(results[1]["comment"], "boom");
        assert_eq!(results[1]["raw_failure"]["message"], "boom");
        assert!(results[1]["raw_failure"].get("stack").is_none());
    }

    #[test]
    fn fixture_keeps_stack_and_logs_out_of_comment() {
        let xml = include_str!("../fixtures/junit-failure.xml");
        let cases = parse_junit_xml(xml).unwrap();
        assert_eq!(cases.len(), 3);

        let passed = &cases[0];
        assert_eq!(passed.external_key, "com.example.LoginTest.signs in");
        assert_eq!(passed.status, "passed");
        assert!(passed.comment.is_empty());
        assert!(passed.raw_failure.is_none());
        assert_eq!(passed.elapsed_ms, Some(500));
        assert!(passed.attempt.is_none());

        let failed = &cases[1];
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.title, "rejects bad password");
        assert_eq!(
            failed.comment,
            "org.junit.ComparisonFailure: expected:<true> but was:<false>"
        );
        assert!(!failed.comment.contains("NativeMethodAccessorImpl"));
        assert!(!failed.comment.contains("browser console"));
        let raw = failed.raw_failure.as_ref().unwrap();
        assert_eq!(
            raw.failure_type.as_deref(),
            Some("org.junit.ComparisonFailure")
        );
        assert_eq!(
            raw.message.as_deref(),
            Some("expected:<true> but was:<false>")
        );
        let stack = raw.stack.as_deref().unwrap();
        assert!(stack.contains("LoginTest.java:42"));
        assert!(stack.contains("NativeMethodAccessorImpl"));
        assert_eq!(
            raw.stdout.as_deref(),
            Some("browser console: login form rendered\npassword field empty")
        );
        assert_eq!(raw.stderr.as_deref(), Some("WARN cookie jar empty"));
        assert!(!raw.stdout.as_deref().unwrap().contains("suite-level noise"));
        assert_eq!(failed.attempt, Some(2));
        assert_eq!(failed.elapsed_ms, Some(1500));

        assert_eq!(cases[2].status, "blocked");
        assert_eq!(cases[2].comment, "no IE in CI");
        assert!(cases[2].raw_failure.is_none());
    }

    #[test]
    fn per_test_attempt_overrides_ci_attempt_and_context_is_attached() {
        let xml = include_str!("../fixtures/junit-failure.xml");
        let cases = parse_junit_xml(xml).unwrap();
        let ctx = CiContext {
            env: Some("ci".into()),
            commit_sha: Some("abc123".into()),
            branch: Some("main".into()),
            attempt: Some(9),
        };
        let passed = cases[0].to_bulk_item(&ctx);
        assert_eq!(passed["attempt"], 9);
        assert_eq!(passed["env"], "ci");
        assert_eq!(passed["commit_sha"], "abc123");
        assert_eq!(passed["branch"], "main");
        assert!(passed.get("raw_failure").is_none());

        let failed = cases[1].to_bulk_item(&ctx);
        assert_eq!(failed["attempt"], 2);
        assert_eq!(failed["commit_sha"], "abc123");
    }

    #[test]
    fn namespaced_failure_and_body_only_stack_stay_split() {
        let xml = r#"<?xml version="1.0"?>
        <testsuites>
          <testsuite name="suite">
            <system-out>suite-level noise</system-out>
            <testcase classname="a" name="body only">
              <ns2:failure xmlns:ns2="urn:junit">line one
line two of the stack</ns2:failure>
            </testcase>
          </testsuite>
        </testsuites>"#;
        let cases = parse_junit_xml(xml).unwrap();
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].comment, "line one");
        assert!(!cases[0].comment.contains("line two"));
        let raw = cases[0].raw_failure.as_ref().unwrap();
        assert!(raw
            .stack
            .as_deref()
            .unwrap()
            .contains("line two of the stack"));
        assert!(raw.stdout.is_none());
    }

    #[test]
    fn explicit_attempt_property_wins_over_retry() {
        let xml = r#"<?xml version="1.0"?>
        <testcase name="t">
          <properties>
            <property name="retry" value="3"/>
            <property name="attempt" value="7"/>
          </properties>
          <failure message="x" type="AssertionError"/>
        </testcase>"#;
        let cases = parse_junit_xml(xml).unwrap();
        assert_eq!(cases[0].attempt, Some(7));
        assert_eq!(cases[0].comment, "AssertionError: x");
    }

    #[test]
    fn surefire_flaky_and_rerun_failures_become_separate_rows() {
        let xml = r#"<?xml version="1.0"?>
        <testsuite>
          <testcase classname="com.example.Flaky" name="sometimes" time="0.4">
            <flakyFailure message="first blow" type="java.lang.AssertionError"><![CDATA[at Flaky.sometimes(Flaky.java:10)]]></flakyFailure>
            <flakyError message="second blow" type="java.lang.Error"><![CDATA[at Flaky.sometimes(Flaky.java:11)]]></flakyError>
          </testcase>
          <testcase classname="com.example.Retry" name="eventually fails" time="0.2">
            <rerunFailure message="attempt one" type="AssertionError">at Retry.java:1</rerunFailure>
            <failure message="still bad" type="AssertionError">at Retry.java:2</failure>
          </testcase>
        </testsuite>"#;
        let cases = parse_junit_xml(xml).unwrap();
        assert_eq!(cases.len(), 5, "{cases:?}");

        assert_eq!(cases[0].status, "failed");
        assert_eq!(cases[0].attempt, Some(1));
        assert_eq!(cases[0].raw_failure.as_ref().unwrap().message.as_deref(), Some("first blow"));
        assert_eq!(cases[1].status, "failed");
        assert_eq!(cases[1].attempt, Some(2));
        assert_eq!(cases[1].raw_failure.as_ref().unwrap().failure_type.as_deref(), Some("java.lang.Error"));
        assert_eq!(cases[2].status, "passed");
        assert_eq!(cases[2].attempt, Some(3));
        assert!(cases[2].raw_failure.is_none());

        assert_eq!(cases[3].status, "failed");
        assert_eq!(cases[3].attempt, Some(1));
        assert_eq!(cases[3].comment, "AssertionError: attempt one");
        assert_eq!(cases[4].status, "failed");
        assert_eq!(cases[4].attempt, Some(2));
        assert_eq!(cases[4].comment, "AssertionError: still bad");
        assert!(cases[4]
            .raw_failure
            .as_ref()
            .unwrap()
            .stack
            .as_deref()
            .unwrap()
            .contains("Retry.java:2"));
    }
}
