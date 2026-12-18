//! `run_calls` against a scripted invoker: order, stopping, the reports written, and references.

pub mod common;

use capsule_tool_calls::{
    parse_task, run_calls, Attachment, CallOutcome, CallStatus, Outcome, Report, ToolStatus,
};
use common::{outcome, passed, Answer, FakeInvoker};
use serde_json::{json, Value};

/// Runs `task` against `answers` and returns the final report, every report written, and the
/// calls the invoker saw.
/// The calls the invoker saw, as `(tool, data)`.
type Seen = Vec<(String, Option<String>)>;

fn run(task: &str, answers: Vec<Answer>) -> (Report, Vec<Report>, Seen) {
    let task = parse_task(task).expect("the task parses");
    let mut invoker = FakeInvoker::new(answers);
    let mut written = Vec::new();
    let report = run_calls(&task, &mut invoker, &mut |r: &Report| {
        written.push(r.clone())
    });
    (report, written, invoker.calls)
}

fn statuses(report: &Report) -> Vec<CallStatus> {
    report.calls.iter().map(|c| c.status).collect()
}

const THREE: &str =
    r#"{"calls":[{"tool":"a","input":{"n":0}},{"tool":"b","input":{"n":1}},{"tool":"c"}]}"#;

#[test]
fn every_call_runs_in_order_and_the_run_passes() {
    let (report, _, calls) = run(THREE, vec![passed(None), passed(Some("{}")), passed(None)]);
    assert_eq!(
        calls,
        vec![
            ("a".to_string(), Some(r#"{"n":0}"#.to_string())),
            ("b".to_string(), Some(r#"{"n":1}"#.to_string())),
            ("c".to_string(), None),
        ]
    );
    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.failed_call, None);
    assert_eq!(report.error, None);
    assert_eq!(statuses(&report), [CallStatus::Passed; 3]);
    assert_eq!(report.failure_line(), None);
}

fn stops_at_the_second_call(answer: Answer, status: CallStatus, detail: &str) {
    let (report, written, calls) = run(THREE, vec![passed(None), answer]);
    assert_eq!(calls.len(), 2, "the third call is never invoked");
    assert_eq!(
        statuses(&report),
        [CallStatus::Passed, status, CallStatus::NotRun]
    );
    assert_eq!(report.outcome, Outcome::Failed);
    assert_eq!(report.failed_call, Some(1));
    let error = format!("call 1 (b) {}: {detail}", status.as_str());
    assert_eq!(report.error.as_deref(), Some(error.as_str()));
    assert_eq!(
        report.failure_line(),
        Some(format!("capsule-tool-calls: {error}"))
    );
    // Before the first call, after each of the two calls, and once the outcome is decided.
    assert_eq!(written.len(), 4);
    assert_eq!(written.last(), Some(&report));
}

#[test]
fn a_failed_call_stops_the_run() {
    stops_at_the_second_call(
        Ok(outcome(ToolStatus::Failed, "2 tests failed", None)),
        CallStatus::Failed,
        "2 tests failed",
    );
}

#[test]
fn an_error_call_stops_the_run() {
    stops_at_the_second_call(
        Ok(outcome(
            ToolStatus::Error,
            "path escapes the work folder",
            None,
        )),
        CallStatus::Error,
        "path escapes the work folder",
    );
}

#[test]
fn a_refused_call_stops_the_run_and_keeps_the_message_verbatim() {
    let refusal = "tool 'b' is not declared in manifest allowlist";
    stops_at_the_second_call(Err(refusal.to_string()), CallStatus::Refused, refusal);
    let (report, _, _) = run(THREE, vec![passed(None), Err(refusal.to_string())]);
    assert_eq!(report.calls[1].error.as_deref(), Some(refusal));
    assert_eq!(report.calls[1].summary, None);
}

#[test]
fn a_first_call_that_fails_leaves_every_other_call_not_run() {
    let (report, _, calls) = run(THREE, vec![Err("no".to_string())]);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        statuses(&report),
        [CallStatus::Refused, CallStatus::NotRun, CallStatus::NotRun]
    );
    for entry in &report.calls[1..] {
        assert_eq!(entry.input, None);
        assert_eq!(entry.summary, None);
        assert_eq!(entry.error, None);
    }
}

#[test]
fn the_report_is_written_before_the_first_call_and_after_each_call() {
    let (report, written, _) = run(THREE, vec![passed(None), passed(None), passed(None)]);
    assert_eq!(written.len(), 5);
    assert_eq!(written[0].outcome, Outcome::Running);
    assert_eq!(statuses(&written[0]), [CallStatus::NotRun; 3]);
    assert_eq!(
        statuses(&written[1]),
        [CallStatus::Passed, CallStatus::NotRun, CallStatus::NotRun]
    );
    assert_eq!(
        statuses(&written[2]),
        [CallStatus::Passed, CallStatus::Passed, CallStatus::NotRun]
    );
    for w in &written[..4] {
        assert_eq!(w.outcome, Outcome::Running);
    }
    assert_eq!(statuses(&written[3]), [CallStatus::Passed; 3]);
    assert_eq!(written[4], report);
    assert_eq!(report.outcome, Outcome::Passed);
}

#[test]
fn the_report_written_before_any_call_names_every_call() {
    let (_, written, _) = run(
        r#"{"calls":[{"id":"x","tool":"a"},{"tool":"b"}]}"#,
        vec![passed(None), passed(None)],
    );
    let first: Value = serde_json::from_str(&written[0].to_json()).unwrap();
    assert_eq!(first["outcome"], "running");
    assert_eq!(first["calls"][0]["id"], "x");
    assert_eq!(first["calls"][1]["tool"], "b");
    assert_eq!(first["calls"][1]["status"], "not_run");
}

/// A first call `src` whose data is `data`, then a call to `use` whose input is `input`.
fn reference_task(input: Value) -> String {
    json!({"calls": [{"id": "src", "tool": "src"}, {"tool": "use", "input": input}]}).to_string()
}

fn resolved(input: Value, data: &str) -> (Value, String) {
    let (report, _, calls) = run(
        &reference_task(input),
        vec![passed(Some(data)), passed(None)],
    );
    assert_eq!(report.outcome, Outcome::Passed, "{report:?}");
    (
        report.calls[1].input.clone().unwrap(),
        calls[1].1.clone().unwrap(),
    )
}

const DATA: &str = r#"{"prs":[{"number":42,"head_sha":"abc","labels":{"a":1}}],"n":null}"#;

#[test]
fn a_reference_to_a_number_stays_a_number() {
    let (input, sent) = resolved(json!({"number": {"$ref": "src#/prs/0/number"}}), DATA);
    assert_eq!(input, json!({"number": 42}));
    assert_eq!(sent, r#"{"number":42}"#);
}

#[test]
fn a_reference_to_a_string_stays_a_string() {
    let (input, _) = resolved(json!({"sha": {"$ref": "src#/prs/0/head_sha"}}), DATA);
    assert_eq!(input, json!({"sha": "abc"}));
}

#[test]
fn a_reference_to_an_object_stays_an_object() {
    let (input, _) = resolved(json!({"l": {"$ref": "src#/prs/0/labels"}}), DATA);
    assert_eq!(input, json!({"l": {"a": 1}}));
}

#[test]
fn a_reference_to_null_is_null() {
    let (input, _) = resolved(json!({"n": {"$ref": "src#/n"}}), DATA);
    assert_eq!(input, json!({"n": null}));
}

#[test]
fn an_empty_pointer_takes_the_whole_value() {
    let (input, _) = resolved(json!({"all": {"$ref": "src#"}}), DATA);
    assert_eq!(
        input,
        json!({"all": serde_json::from_str::<Value>(DATA).unwrap()})
    );
    let (input, _) = resolved(json!({"$ref": "src#/prs/0"}), DATA);
    assert_eq!(input["number"], 42);
}

#[test]
fn references_resolve_inside_arrays_and_at_depth() {
    let (input, _) = resolved(
        json!({"list": [1, {"$ref": "src#/prs/0/number"}], "deep": {"x": {"$ref": "src#/prs/0/head_sha"}}}),
        DATA,
    );
    assert_eq!(input, json!({"list": [1, 42], "deep": {"x": "abc"}}));
}

#[test]
fn a_reference_can_name_any_earlier_passed_call() {
    let task = json!({"calls": [
        {"id": "a", "tool": "t"},
        {"id": "b", "tool": "t"},
        {"tool": "t", "input": {"x": {"$ref": "a#/v"}, "y": {"$ref": "b#/v"}}},
    ]})
    .to_string();
    let (report, _, _) = run(
        &task,
        vec![
            passed(Some(r#"{"v":1}"#)),
            passed(Some(r#"{"v":"two"}"#)),
            passed(None),
        ],
    );
    assert_eq!(report.calls[2].input, Some(json!({"x": 1, "y": "two"})));
}

fn invalid(data: Option<&str>, pointer: &str, reason: &str) {
    let r = format!("src#{pointer}");
    let (report, written, calls) = run(
        &reference_task(json!({"path": {"$ref": r}})),
        vec![passed(data)],
    );
    assert_eq!(calls.len(), 1, "the tool is not invoked");
    assert_eq!(statuses(&report), [CallStatus::Passed, CallStatus::Invalid]);
    assert_eq!(report.outcome, Outcome::Failed);
    assert_eq!(report.failed_call, Some(1));
    let error = report.calls[1].error.as_deref().unwrap();
    assert!(error.contains(&format!("\"$ref\": \"{r}\"")), "{error}");
    assert!(error.contains(reason), "{error}");
    assert_eq!(report.calls[1].input, None);
    assert!(report
        .error
        .as_deref()
        .unwrap()
        .starts_with("call 1 (use) invalid: "));
    assert_eq!(written.len(), 4);
}

#[test]
fn a_reference_to_absent_data_is_invalid() {
    invalid(None, "/x", "returned no data");
}

#[test]
fn a_reference_to_data_that_is_not_json_is_invalid() {
    invalid(Some("plain text"), "/x", "not JSON");
}

#[test]
fn a_pointer_that_finds_nothing_is_invalid() {
    invalid(
        Some(r#"{"matches":[]}"#),
        "/matches/0/path",
        "finds nothing",
    );
}

#[test]
fn the_result_uses_the_exact_field_names() {
    let task = r#"{"calls":[{"id":"one","tool":"a","input":{"k":"v"}},{"tool":"b"}]}"#;
    let rich = CallOutcome {
        status: ToolStatus::Passed,
        summary: Some("done".into()),
        data: Some(r#"{"x": 1}"#.into()),
        data_path: Some("out/data.json".into()),
        truncated: true,
        metadata: vec![
            ("k".into(), "first".into()),
            ("k".into(), "second".into()),
            ("j".into(), "only".into()),
        ],
        attachments: vec![Attachment {
            media_type: "image/png".into(),
            path: "shot.png".into(),
        }],
    };
    let (report, _, _) = run(task, vec![Ok(rich), Err("refused here".into())]);
    let value: Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(
        value,
        json!({
            "outcome": "failed",
            "failed_call": 1,
            "error": "call 1 (b) refused: refused here",
            "calls": [
                {
                    "index": 0,
                    "id": "one",
                    "tool": "a",
                    "status": "passed",
                    "input": {"k": "v"},
                    "summary": "done",
                    "data": "{\"x\": 1}",
                    "data_path": "out/data.json",
                    "truncated": true,
                    "metadata": {"j": "only", "k": "first"},
                    "attachments": [{"media_type": "image/png", "path": "shot.png"}],
                    "error": null
                },
                {
                    "index": 1,
                    "id": null,
                    "tool": "b",
                    "status": "refused",
                    "input": null,
                    "summary": null,
                    "data": null,
                    "data_path": null,
                    "truncated": false,
                    "metadata": {},
                    "attachments": [],
                    "error": "refused here"
                }
            ]
        })
    );
    assert!(report.to_json().ends_with("}\n"));
}

#[test]
fn every_status_has_its_wire_name() {
    for (status, name) in [
        (CallStatus::Passed, "passed"),
        (CallStatus::Failed, "failed"),
        (CallStatus::Error, "error"),
        (CallStatus::Refused, "refused"),
        (CallStatus::Invalid, "invalid"),
        (CallStatus::NotRun, "not_run"),
    ] {
        assert_eq!(serde_json::to_value(status).unwrap(), name);
        assert_eq!(status.as_str(), name);
    }
}

#[test]
fn a_refused_task_reports_no_calls() {
    let report = Report::refused("\"calls\" is empty; give at least one call");
    let value: Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(
        value,
        json!({
            "outcome": "failed",
            "failed_call": null,
            "error": "task refused: \"calls\" is empty; give at least one call",
            "calls": []
        })
    );
    assert_eq!(
        report.failure_line().as_deref(),
        Some("capsule-tool-calls: task refused: \"calls\" is empty; give at least one call")
    );
}
