//! Every task `parse_task` refuses before any call runs, and the shapes it accepts.

use capsule_tool_calls::{parse_task, Call, MAX_CALLS};
use serde_json::json;

fn refused(task: &str) -> String {
    parse_task(task).expect_err("the task should be refused")
}

#[test]
fn text_that_is_not_json_is_refused() {
    assert!(refused("not json").contains("not JSON"));
}

#[test]
fn a_task_that_is_not_an_object_is_refused() {
    assert!(refused("[]").contains("must be a JSON object"));
    assert!(refused("\"calls\"").contains("must be a JSON object"));
}

#[test]
fn a_top_level_key_other_than_calls_is_refused() {
    let error = refused(r#"{"calls":[{"tool":"t"}],"model":"x"}"#);
    assert!(error.contains("unknown top-level key 'model'"), "{error}");
}

#[test]
fn a_task_without_calls_is_refused() {
    assert!(refused("{}").contains("no \"calls\""));
    assert!(refused(r#"{"calls":{}}"#).contains("must be a list"));
}

#[test]
fn an_empty_call_list_is_refused() {
    assert!(refused(r#"{"calls":[]}"#).contains("empty"));
}

#[test]
fn more_than_256_calls_are_refused_and_256_are_accepted() {
    let calls = |n: usize| json!({ "calls": vec![json!({"tool": "t"}); n] }).to_string();
    assert_eq!(parse_task(&calls(MAX_CALLS)).unwrap().calls.len(), 256);
    assert!(refused(&calls(MAX_CALLS + 1)).contains("at most 256"));
}

#[test]
fn an_unknown_call_key_is_refused() {
    let error = refused(r#"{"calls":[{"tool":"tool-read","inputs":{}}]}"#);
    assert!(error.contains("call 0 has unknown key 'inputs'"), "{error}");
}

#[test]
fn a_call_that_is_not_an_object_is_refused() {
    assert!(refused(r#"{"calls":["tool-read"]}"#).contains("call 0 is not an object"));
}

#[test]
fn a_missing_empty_or_non_string_tool_is_refused() {
    assert!(refused(r#"{"calls":[{"input":{}}]}"#).contains("no \"tool\""));
    assert!(refused(r#"{"calls":[{"tool":""}]}"#).contains("empty \"tool\""));
    assert!(refused(r#"{"calls":[{"tool":7}]}"#).contains("not a string"));
}

#[test]
fn an_id_outside_the_pattern_is_refused() {
    for id in ["", "Find", "-a", "_a", "a.b", "a b", &"a".repeat(65)] {
        let task = json!({"calls": [{"tool": "t", "id": id}]}).to_string();
        assert!(refused(&task).contains("^[a-z0-9]"), "{id:?}");
    }
    assert!(refused(r#"{"calls":[{"tool":"t","id":3}]}"#).contains("not a string"));
    let longest = "a".repeat(64);
    let task = json!({"calls": [{"tool": "t", "id": longest}]}).to_string();
    assert!(parse_task(&task).is_ok());
    assert!(parse_task(r#"{"calls":[{"tool":"t","id":"0a_b-c"}]}"#).is_ok());
}

#[test]
fn a_duplicate_id_is_refused() {
    let error = refused(r#"{"calls":[{"tool":"t","id":"a"},{"tool":"t","id":"a"}]}"#);
    assert!(error.contains("call 1 repeats id 'a'"), "{error}");
}

#[test]
fn a_reference_to_a_later_call_is_refused() {
    let error =
        refused(r#"{"calls":[{"tool":"t","input":{"x":{"$ref":"b#/x"}}},{"tool":"t","id":"b"}]}"#);
    assert!(error.contains("no earlier call has id 'b'"), "{error}");
}

#[test]
fn a_reference_to_an_unknown_or_its_own_id_is_refused() {
    assert!(refused(r#"{"calls":[{"tool":"t","input":{"$ref":"zz#"}}]}"#).contains("'zz'"));
    let own = r#"{"calls":[{"tool":"t","id":"a","input":{"$ref":"a#"}}]}"#;
    assert!(refused(own).contains("no earlier call has id 'a'"));
}

#[test]
fn a_reference_without_a_hash_is_refused() {
    let error = refused(r#"{"calls":[{"tool":"t","id":"a"},{"tool":"t","input":{"$ref":"a"}}]}"#);
    assert!(error.contains("with no '#'"), "{error}");
}

#[test]
fn a_pointer_without_a_leading_slash_is_refused() {
    let error = refused(r#"{"calls":[{"tool":"t","id":"a"},{"tool":"t","input":{"$ref":"a#x"}}]}"#);
    assert!(error.contains("does not start with '/'"), "{error}");
}

#[test]
fn a_ref_that_is_not_a_string_is_refused() {
    let error = refused(r#"{"calls":[{"tool":"t","id":"a"},{"tool":"t","input":{"$ref":1}}]}"#);
    assert!(error.contains("not a string"), "{error}");
}

#[test]
fn a_ref_beside_another_key_is_refused() {
    let error = refused(
        r#"{"calls":[{"tool":"t","id":"a"},{"tool":"t","input":{"p":{"$ref":"a#","x":1}}}]}"#,
    );
    assert!(error.contains("beside other keys"), "{error}");
}

#[test]
fn a_reference_deep_in_an_array_is_checked() {
    let error = refused(
        r#"{"calls":[{"tool":"t","id":"a"},{"tool":"t","input":{"l":[1,{"q":{"$ref":"b#"}}]}}]}"#,
    );
    assert!(error.contains("'b'"), "{error}");
}

#[test]
fn a_valid_task_keeps_each_call_as_written() {
    let task = parse_task(
        r#"{"calls":[{"id":"find","tool":"tool-find","input":{"pattern":"x"}},{"tool":"tool-read","input":{"path":{"$ref":"find#/matches/0/path"}}},{"tool":"tool-x"}]}"#,
    )
    .unwrap();
    assert_eq!(
        task.calls,
        vec![
            Call {
                tool: "tool-find".into(),
                input: Some(json!({"pattern": "x"})),
                id: Some("find".into()),
            },
            Call {
                tool: "tool-read".into(),
                input: Some(json!({"path": {"$ref": "find#/matches/0/path"}})),
                id: None,
            },
            Call {
                tool: "tool-x".into(),
                input: None,
                id: None,
            },
        ]
    );
}
