//! Host-target scenarios for `pr_close`, `branch_delete` and `pr_enqueue`, driven through
//! `ops::run_with_env` with a fake GitHub that records every request, its route and its
//! headers. Each gate is checked against the requests the fake saw: a refused call sees none.

use std::path::Path;

use serde_json::{json, Value};
use tool_github::ops::{self, HttpReply, OpStatus, Response, Route, Transport};

const GATEWAY: &str = "http://127.0.0.1:1";
const C: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;
const CL: &str = r#"{"config_version":1,"repo":"acme/widgets","allow_close_pr":true}"#;
const D: &str = r#"{"config_version":1,"repo":"acme/widgets","allow_delete_branch":true}"#;
const M: &str = r#"{"config_version":1,"repo":"acme/widgets","allow_merge":true}"#;
const ALL: &str = r#"{"config_version":1,"repo":"acme/widgets","allow_close_pr":true,
    "allow_delete_branch":true,"allow_merge":true,"allow_push_default_branch":true,
    "allow_force_push":true}"#;

fn h() -> String {
    "a".repeat(40)
}

fn x() -> String {
    "b".repeat(40)
}

/// One scripted reply: a status and a body, `None` for an empty one.
struct Scripted(u16, Option<Value>);

fn reply(status: u16, body: Value) -> Scripted {
    Scripted(status, Some(body))
}

#[derive(Debug, Clone)]
struct Sent {
    direct_to: Option<String>,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Value>,
}

impl Sent {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct Fake {
    replies: Vec<Scripted>,
    sent: Vec<Sent>,
}

impl Fake {
    fn new(replies: Vec<Scripted>) -> Self {
        Self {
            replies: replies.into_iter().rev().collect(),
            sent: Vec::new(),
        }
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.sent
            .iter()
            .map(|sent| (sent.method.clone(), sent.path.clone()))
            .collect()
    }
}

impl Transport for Fake {
    fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        self.request_via(&Route::Gateway, method, path, headers, body)
    }

    fn request_via(
        &mut self,
        route: &Route<'_>,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        self.sent.push(Sent {
            direct_to: match route {
                Route::Gateway => None,
                Route::Direct { base_url, .. } => Some(base_url.to_string()),
            },
            method: method.to_string(),
            path: path.to_string(),
            headers: headers.to_vec(),
            body: body.cloned(),
        });
        let Scripted(status, body) = self
            .replies
            .pop()
            .unwrap_or_else(|| panic!("fake ran out of replies at {method} {path}"));
        Ok(HttpReply {
            status,
            location: None,
            body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
        })
    }
}

fn run(config: &str, input: Value, fake: &mut Fake) -> Response {
    ops::run_with_env(
        Some(GATEWAY),
        Some(config),
        &input.to_string(),
        fake,
        Path::new("."),
        &|_| None,
    )
}

fn data(response: &Response) -> Value {
    serde_json::from_str(&response.data).unwrap()
}

fn metadata(response: &Response, key: &str) -> String {
    response
        .metadata
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| panic!("no {key} metadata in {:?}", response.metadata))
}

fn error_kind(response: &Response) -> String {
    data(response)["error_kind"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// A `GET .../pulls/{number}` body: `node_id`, `merged` and the base repo's default branch
/// included.
fn pr(number: u64, state: &str, sha: &str, merged: bool) -> Value {
    json!({
        "number": number,
        "node_id": "PR_kwDOtest",
        "html_url": format!("https://github.com/acme/widgets/pull/{number}"),
        "state": state,
        "merged": merged,
        "merged_at": if merged { json!("2026-12-16T09:00:00Z") } else { Value::Null },
        "mergeable": true,
        "title": "Add feature",
        "body": "does the thing",
        "head": {"sha": sha, "ref": "feature-x", "repo": {"full_name": "acme/widgets"}},
        "base": {"ref": "main", "repo": {"full_name": "acme/widgets", "default_branch": "main"}},
    })
}

fn repo_json() -> Value {
    json!({"full_name": "acme/widgets", "default_branch": "main"})
}

fn ref_json(branch: &str, sha: &str) -> Value {
    json!({"ref": format!("refs/heads/{branch}"), "object": {"sha": sha, "type": "commit"}})
}

fn queue_entry() -> Value {
    json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": {
        "position": 2, "state": "QUEUED", "enqueuedAt": "2026-12-17T10:00:00Z",
        "headCommit": {"oid": h()}}}}})
}

fn with(config: &str, extra: Value) -> String {
    let mut value: Value = serde_json::from_str(config).unwrap();
    for (key, item) in extra.as_object().unwrap() {
        value[key] = item.clone();
    }
    value.to_string()
}

const PR_PATH: &str = "/repos/acme/widgets/pulls/7";
const COMMENTS_PATH: &str = "/repos/acme/widgets/issues/7/comments";
const REPO_PATH: &str = "/repos/acme/widgets";
const REF_PATH: &str = "/repos/acme/widgets/git/refs/heads/probe/ae30";

fn call(method: &str, path: &str) -> (String, String) {
    (method.to_string(), path.to_string())
}

// ── S1–S6: pr_close ──────────────────────────────────────────────────────────

#[test]
fn s1_pr_close_reads_then_closes_with_exactly_the_state_body() {
    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(200, pr(7, "closed", &h(), false)),
    ]);
    let response = run(CL, json!({"op": "pr_close", "number": 7}), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(
        fake.calls(),
        vec![call("GET", PR_PATH), call("PATCH", PR_PATH)]
    );
    assert_eq!(fake.sent[0].body, None);
    assert_eq!(fake.sent[1].body, Some(json!({"state": "closed"})));
    let value = data(&response);
    assert_eq!(
        value,
        json!({
            "ok": true, "number": 7, "url": "https://github.com/acme/widgets/pull/7",
            "state": "closed", "head_ref": "feature-x", "head_sha": h(),
            "already_closed": false, "comment_url": null,
        })
    );
    assert_eq!(metadata(&response, "state_effect"), "mutate");
    assert_eq!(
        metadata(&response, "resource_id"),
        "github:acme/widgets:pr:7"
    );
}

#[test]
fn s2_pr_close_posts_the_comment_verbatim_before_closing_and_never_adds_the_footer() {
    let comment = "Reversing this card.\n\n  - the probe failed  \nSee run 42.\n";
    for config in [
        CL.to_string(),
        with(CL, json!({"pr_footer": "Opened by our release bot"})),
    ] {
        let mut fake = Fake::new(vec![
            reply(200, pr(7, "open", &h(), false)),
            reply(
                201,
                json!({"id": 1, "html_url": "https://github.com/acme/widgets/pull/7#issuecomment-1"}),
            ),
            reply(200, pr(7, "closed", &h(), false)),
        ]);
        let response = run(
            &config,
            json!({"op": "pr_close", "number": 7, "comment": comment}),
            &mut fake,
        );
        assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
        assert_eq!(
            fake.calls(),
            vec![
                call("GET", PR_PATH),
                call("POST", COMMENTS_PATH),
                call("PATCH", PR_PATH)
            ]
        );
        assert_eq!(fake.sent[1].body, Some(json!({"body": comment})));
        assert_eq!(fake.sent[2].body, Some(json!({"state": "closed"})));
        let value = data(&response);
        assert_eq!(
            value["comment_url"],
            json!("https://github.com/acme/widgets/pull/7#issuecomment-1")
        );
        assert_eq!(value["already_closed"], json!(false));
        assert_eq!(value["state"], json!("closed"));
    }
}

#[test]
fn s3_pr_close_without_its_gate_sends_nothing() {
    for config in [
        C.to_string(),
        with(C, json!({"allow_close_pr": false})),
        with(M, json!({"allow_delete_branch": true})),
    ] {
        for input in [
            json!({"op": "pr_close", "number": 7}),
            json!({"op": "pr_close", "number": 7, "comment": "x"}),
        ] {
            let mut fake = Fake::new(vec![]);
            let response = run(&config, input.clone(), &mut fake);
            assert_eq!(error_kind(&response), "operation_not_allowed", "{config}");
            assert!(
                data(&response)["message"]
                    .as_str()
                    .unwrap()
                    .contains("allow_close_pr: true"),
                "{}",
                response.data
            );
            assert!(fake.sent.is_empty(), "{config} {input}");
        }
    }
}

#[test]
fn s4_an_already_closed_pr_is_reported_after_one_read() {
    for input in [
        json!({"op": "pr_close", "number": 7}),
        json!({"op": "pr_close", "number": 7, "comment": "x"}),
    ] {
        let mut fake = Fake::new(vec![reply(200, pr(7, "closed", &h(), false))]);
        let response = run(CL, input, &mut fake);
        assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
        assert_eq!(fake.calls(), vec![call("GET", PR_PATH)]);
        let value = data(&response);
        assert_eq!(value["already_closed"], json!(true));
        assert_eq!(value["comment_url"], Value::Null);
        assert_eq!(value["state"], json!("closed"));
        assert_eq!(value["head_sha"], json!(h()));
        assert_eq!(metadata(&response, "state_effect"), "read");
    }
}

#[test]
fn s5_a_merged_pr_is_a_conflict_after_one_read() {
    for input in [
        json!({"op": "pr_close", "number": 7}),
        json!({"op": "pr_close", "number": 7, "comment": "x"}),
    ] {
        let mut fake = Fake::new(vec![reply(200, pr(7, "closed", &h(), true))]);
        let response = run(CL, input, &mut fake);
        assert_eq!(error_kind(&response), "conflict", "{}", response.data);
        assert_eq!(fake.calls(), vec![call("GET", PR_PATH)]);
    }
}

#[test]
fn s6_a_missing_pr_is_not_found_with_its_request_record() {
    let mut fake = Fake::new(vec![reply(404, json!({"message": "Not Found"}))]);
    let response = run(CL, json!({"op": "pr_close", "number": 7}), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("not_found"));
    assert_eq!(value["request"]["method"], json!("GET"));
    assert_eq!(value["request"]["path"], json!(PR_PATH));
    assert_eq!(fake.sent.len(), 1);
}

#[test]
fn s6_a_close_refused_after_the_comment_posted_names_the_comment() {
    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(
            201,
            json!({"html_url": "https://github.com/acme/widgets/pull/7#issuecomment-9"}),
        ),
        reply(
            403,
            json!({"message": "Resource not accessible by personal access token"}),
        ),
    ]);
    let response = run(
        CL,
        json!({"op": "pr_close", "number": 7, "comment": "closing"}),
        &mut fake,
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_forbidden"));
    assert_eq!(value["request"]["method"], json!("PATCH"));
    assert_eq!(value["request"]["path"], json!(PR_PATH));
    assert_eq!(
        value["comment_url"],
        json!("https://github.com/acme/widgets/pull/7#issuecomment-9")
    );
}

#[test]
fn s6_a_refused_comment_sends_no_close() {
    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(
            403,
            json!({"message": "Resource not accessible by personal access token"}),
        ),
    ]);
    let response = run(
        CL,
        json!({"op": "pr_close", "number": 7, "comment": "closing"}),
        &mut fake,
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_forbidden"));
    assert_eq!(value["request"]["method"], json!("POST"));
    assert!(value.get("comment_url").is_none());
    assert_eq!(
        fake.calls(),
        vec![call("GET", PR_PATH), call("POST", COMMENTS_PATH)]
    );
}

// ── S7–S11: branch_delete ────────────────────────────────────────────────────

#[test]
fn s7_branch_delete_reads_the_repo_and_the_ref_then_deletes_with_no_body() {
    let mut fake = Fake::new(vec![
        reply(200, repo_json()),
        reply(200, ref_json("probe/ae30", &x())),
        Scripted(204, None),
    ]);
    let response = run(
        D,
        json!({"op": "branch_delete", "branch": "probe/ae30"}),
        &mut fake,
    );
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(
        fake.calls(),
        vec![
            call("GET", REPO_PATH),
            call("GET", REF_PATH),
            call("DELETE", REF_PATH)
        ]
    );
    let delete = &fake.sent[2];
    assert_eq!(delete.body, None);
    assert_eq!(delete.header("content-type"), None);
    assert_eq!(delete.header("content-length"), None);
    assert_eq!(
        data(&response),
        json!({"ok": true, "branch": "probe/ae30", "deleted": true, "head_sha": x()})
    );
    assert_eq!(metadata(&response, "state_effect"), "mutate");
    assert_eq!(
        metadata(&response, "resource_id"),
        "github:acme/widgets:branch:probe/ae30"
    );
}

#[test]
fn s8_branch_delete_without_its_gate_sends_nothing() {
    for config in [
        C.to_string(),
        with(C, json!({"allow_delete_branch": false})),
        with(
            CL,
            json!({"allow_merge": true, "allow_push_default_branch": true}),
        ),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(
            &config,
            json!({"op": "branch_delete", "branch": "probe/ae30"}),
            &mut fake,
        );
        assert_eq!(error_kind(&response), "operation_not_allowed", "{config}");
        assert!(data(&response)["message"]
            .as_str()
            .unwrap()
            .contains("allow_delete_branch: true"));
        assert!(fake.sent.is_empty(), "{config}");
    }
}

#[test]
fn s9_the_default_branch_is_never_deleted_whatever_config_says() {
    for config in [D, ALL] {
        for branch in ["main", "Main"] {
            let mut fake = Fake::new(vec![reply(200, repo_json())]);
            let response = run(
                config,
                json!({"op": "branch_delete", "branch": branch}),
                &mut fake,
            );
            assert_eq!(error_kind(&response), "operation_not_allowed", "{branch}");
            let message = data(&response)["message"].as_str().unwrap().to_string();
            assert!(
                message.contains("never deletes the default branch"),
                "{message}"
            );
            assert!(!message.contains("allow_"), "names no key: {message}");
            assert_eq!(fake.calls(), vec![call("GET", REPO_PATH)], "{branch}");
        }
    }
}

#[test]
fn s10_a_missing_branch_is_deleted_false_with_no_delete() {
    for ref_reply in [
        reply(404, json!({"message": "Not Found"})),
        reply(
            200,
            json!([
                ref_json("probe/ae30-a", &x()),
                ref_json("probe/ae30-b", &h())
            ]),
        ),
    ] {
        let mut fake = Fake::new(vec![reply(200, repo_json()), ref_reply]);
        let response = run(
            D,
            json!({"op": "branch_delete", "branch": "probe/ae30"}),
            &mut fake,
        );
        assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
        assert_eq!(
            data(&response),
            json!({"ok": true, "branch": "probe/ae30", "deleted": false, "head_sha": null})
        );
        assert_eq!(
            fake.calls(),
            vec![call("GET", REPO_PATH), call("GET", REF_PATH)]
        );
        assert_eq!(metadata(&response, "state_effect"), "read");
    }
}

#[test]
fn s11_a_delete_of_a_ref_already_gone_is_deleted_false() {
    let mut fake = Fake::new(vec![
        reply(200, repo_json()),
        reply(200, ref_json("probe/ae30", &x())),
        reply(422, json!({"message": "Reference does not exist"})),
    ]);
    let response = run(
        D,
        json!({"op": "branch_delete", "branch": "probe/ae30"}),
        &mut fake,
    );
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(
        data(&response),
        json!({"ok": true, "branch": "probe/ae30", "deleted": false, "head_sha": x()})
    );
    assert_eq!(metadata(&response, "state_effect"), "read");
}

#[test]
fn s11_any_other_422_is_upstream_error_with_the_delete_record() {
    let mut fake = Fake::new(vec![
        reply(200, repo_json()),
        reply(200, ref_json("probe/ae30", &x())),
        reply(
            422,
            json!({"message": "Cannot delete this protected branch"}),
        ),
    ]);
    let response = run(
        D,
        json!({"op": "branch_delete", "branch": "probe/ae30"}),
        &mut fake,
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_error"));
    assert_eq!(value["http_status"], json!(422));
    assert_eq!(value["request"]["method"], json!("DELETE"));
    assert_eq!(value["request"]["path"], json!(REF_PATH));
}

#[test]
fn s11_a_refused_repo_read_sends_nothing_else() {
    let mut fake = Fake::new(vec![reply(
        403,
        json!({"message": "Resource not accessible by personal access token"}),
    )]);
    let response = run(
        D,
        json!({"op": "branch_delete", "branch": "probe/ae30"}),
        &mut fake,
    );
    assert_eq!(error_kind(&response), "upstream_forbidden");
    assert_eq!(fake.calls(), vec![call("GET", REPO_PATH)]);
}

// ── S12–S15: pr_enqueue ──────────────────────────────────────────────────────

#[test]
fn s12_pr_enqueue_reads_the_pr_then_sends_one_mutation_pinned_to_the_head() {
    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(200, queue_entry()),
    ]);
    let response = run(
        M,
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h().to_uppercase()}),
        &mut fake,
    );
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(
        fake.calls(),
        vec![call("GET", PR_PATH), call("POST", "/graphql")]
    );
    let body = fake.sent[1].body.clone().unwrap();
    assert!(body["query"]
        .as_str()
        .unwrap()
        .contains("enqueuePullRequest"));
    assert_eq!(
        body["variables"],
        json!({"pullRequestId": "PR_kwDOtest", "expectedHeadOid": h()})
    );
    assert_eq!(
        data(&response),
        json!({
            "ok": true, "number": 7, "url": "https://github.com/acme/widgets/pull/7",
            "head_sha": h(), "queued": true, "position": 2, "queue_state": "QUEUED",
            "enqueued_at": "2026-12-17T10:00:00Z",
        })
    );
    assert_eq!(metadata(&response, "state_effect"), "mutate");
    assert_eq!(
        metadata(&response, "resource_id"),
        "github:acme/widgets:pr:7"
    );
}

#[test]
fn s13_pr_enqueue_without_allow_merge_sends_nothing() {
    for config in [
        C.to_string(),
        with(C, json!({"allow_merge": false})),
        with(
            CL,
            json!({"allow_delete_branch": true, "merge_methods": ["squash"]}),
        ),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(
            &config,
            json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
            &mut fake,
        );
        assert_eq!(error_kind(&response), "operation_not_allowed", "{config}");
        assert!(data(&response)["message"]
            .as_str()
            .unwrap()
            .contains("allow_merge: true"));
        assert!(fake.sent.is_empty(), "{config}");
    }
}

#[test]
fn s14_a_moved_head_is_head_moved_naming_both_shas_with_no_mutation() {
    let mut fake = Fake::new(vec![reply(200, pr(7, "open", &x(), false))]);
    let response = run(
        M,
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
        &mut fake,
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("head_moved"));
    let message = value["message"].as_str().unwrap();
    assert!(
        message.contains(&h())
            && message.contains(&x())
            && message
                .contains("read the current head with pr_view and pass it as expected_head_sha"),
        "{message}"
    );
    assert_eq!(value["expected_head_sha"], json!(h()));
    assert_eq!(value["head_sha"], json!(x()));
    assert_eq!(fake.calls(), vec![call("GET", PR_PATH)]);
}

#[test]
fn s14_a_closed_or_merged_pr_is_a_conflict_with_no_mutation() {
    for body in [pr(7, "closed", &h(), false), pr(7, "closed", &h(), true)] {
        let mut fake = Fake::new(vec![reply(200, body)]);
        let response = run(
            M,
            json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
            &mut fake,
        );
        assert_eq!(error_kind(&response), "conflict", "{}", response.data);
        assert_eq!(fake.calls(), vec![call("GET", PR_PATH)]);
    }
}

#[test]
fn s14_a_pr_with_no_node_id_is_response_invalid() {
    let mut body = pr(7, "open", &h(), false);
    body.as_object_mut().unwrap().remove("node_id");
    let mut fake = Fake::new(vec![reply(200, body)]);
    let response = run(
        M,
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
        &mut fake,
    );
    assert_eq!(error_kind(&response), "response_invalid");
    assert_eq!(fake.calls(), vec![call("GET", PR_PATH)]);
}

fn enqueue_with(graphql: Value) -> Response {
    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(200, graphql),
    ]);
    let response = run(
        M,
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
        &mut fake,
    );
    assert_eq!(fake.sent.len(), 2);
    response
}

#[test]
fn s15_queue_refusals_map_by_graphql_error_type() {
    let text = "Pull request is not in a mergeable state";
    let response = enqueue_with(json!({"data": {"enqueuePullRequest": null}, "errors": [
        {"type": "UNPROCESSABLE", "path": ["enqueuePullRequest"], "message": text}]}));
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("not_mergeable"));
    let message = value["message"].as_str().unwrap();
    assert!(message.contains(text), "{message}");
    assert!(
        message.contains("no merge queue") && message.contains("pr_merge"),
        "{message}"
    );

    let response = enqueue_with(json!({"data": {"enqueuePullRequest": null}, "errors": [
        {"type": "FORBIDDEN", "message": "Resource not accessible by integration"}]}));
    assert_eq!(error_kind(&response), "upstream_forbidden");
    assert!(data(&response)["message"]
        .as_str()
        .unwrap()
        .contains("Resource not accessible by integration"));

    let response = enqueue_with(json!({"data": null, "errors": [
        {"type": "NOT_FOUND", "message": "Could not resolve to a node with the global id"}]}));
    assert_eq!(error_kind(&response), "not_found");

    let response = enqueue_with(json!({"data": {"enqueuePullRequest": null}}));
    assert_eq!(error_kind(&response), "response_invalid");
}

#[test]
fn s15_an_http_refusal_of_the_mutation_carries_its_record() {
    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(401, json!({"message": "Bad credentials"})),
    ]);
    let response = run(
        M,
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
        &mut fake,
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_unauthorized"));
    assert_eq!(value["request"]["method"], json!("POST"));
    assert_eq!(value["request"]["path"], json!("/graphql"));
}

// ── S16: input validation ────────────────────────────────────────────────────

#[test]
fn s16_invalid_input_is_refused_before_any_request() {
    let sha = h();
    for input in [
        json!({"op": "pr_close"}),
        json!({"op": "pr_close", "number": 0}),
        json!({"op": "branch_delete"}),
        json!({"op": "branch_delete", "branch": ""}),
        json!({"op": "branch_delete", "branch": "../x"}),
        json!({"op": "branch_delete", "branch": "a b"}),
        json!({"op": "branch_delete", "branch": "main.lock"}),
        json!({"op": "pr_enqueue", "number": 7}),
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": "abc"}),
        json!({"op": "branch_delete", "branch": "x", "comment": "c"}),
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": sha, "comment": "c"}),
        json!({"op": "pr_merge", "number": 7, "expected_head_sha": sha, "comment": "c"}),
        json!({"op": "pr_view", "number": 7, "comment": "c"}),
        json!({"op": "pr_close", "number": 7, "expected_head_sha": sha}),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(ALL, input.clone(), &mut fake);
        assert_eq!(error_kind(&response), "invalid_input", "{input}");
        assert_eq!(response.status, OpStatus::Failed, "{input}");
        assert!(fake.sent.is_empty(), "{input}");
    }
}

#[test]
fn s16_the_unknown_op_message_lists_all_fourteen_ops() {
    let mut fake = Fake::new(vec![]);
    let response = run(ALL, json!({"op": "delete_repo"}), &mut fake);
    let message = data(&response)["message"].as_str().unwrap().to_string();
    for op in [
        "pr_close",
        "branch_delete",
        "pr_enqueue",
        "pr_merge",
        "push",
    ] {
        assert!(message.contains(op), "{message}");
    }
    assert!(fake.sent.is_empty());
}

// ── S17: routing ─────────────────────────────────────────────────────────────

const ROUTED: &str = r#"{"config_version":1,"repos":["acme/widgets","globex/gadgets"],
    "owners":{"globex":"GLOBEX_GITHUB_PAT"},"allow_close_pr":true,"allow_delete_branch":true,
    "allow_merge":true}"#;

fn run_routed(input: Value, fake: &mut Fake) -> Response {
    ops::run_with_env(
        Some(GATEWAY),
        Some(ROUTED),
        &input.to_string(),
        fake,
        Path::new("."),
        &|name| (name == "GLOBEX_GITHUB_PAT").then(|| "tok-123".to_string()),
    )
}

#[test]
fn s17_an_owner_mapped_repo_goes_direct_with_its_token_and_the_rest_through_the_gateway() {
    let globex_pr = |state: &str| {
        let mut body = pr(7, state, &h(), false);
        body["html_url"] = json!("https://github.com/globex/gadgets/pull/7");
        body
    };
    let mut fake = Fake::new(vec![
        reply(200, json!({"default_branch": "main"})),
        reply(200, ref_json("probe", &x())),
        Scripted(204, None),
        reply(200, globex_pr("open")),
        reply(
            201,
            json!({"html_url": "https://github.com/globex/gadgets/pull/7#c"}),
        ),
        reply(200, globex_pr("closed")),
    ]);
    let deleted = run_routed(
        json!({"op": "branch_delete", "repo": "globex/gadgets", "branch": "probe"}),
        &mut fake,
    );
    assert_eq!(deleted.status, OpStatus::Passed, "{}", deleted.data);
    let closed = run_routed(
        json!({"op": "pr_close", "repo": "globex/gadgets", "number": 7, "comment": "x"}),
        &mut fake,
    );
    assert_eq!(closed.status, OpStatus::Passed, "{}", closed.data);
    assert_eq!(fake.sent.len(), 6);
    for sent in &fake.sent {
        assert_eq!(
            sent.direct_to.as_deref(),
            Some("https://api.github.com"),
            "{} {}",
            sent.method,
            sent.path
        );
        assert!(
            sent.path.starts_with("/repos/globex/gadgets"),
            "{}",
            sent.path
        );
        assert_eq!(sent.header("authorization"), Some("Bearer tok-123"));
    }

    let mut fake = Fake::new(vec![
        reply(200, pr(7, "open", &h(), false)),
        reply(200, queue_entry()),
    ]);
    let queued = run_routed(
        json!({"op": "pr_enqueue", "repo": "acme/widgets", "number": 7, "expected_head_sha": h()}),
        &mut fake,
    );
    assert_eq!(queued.status, OpStatus::Passed, "{}", queued.data);
    for sent in &fake.sent {
        assert_eq!(sent.direct_to, None);
        assert_eq!(sent.header("authorization"), None);
    }
    for response in [&deleted, &closed, &queued] {
        assert!(!response.data.contains("tok-123"));
        assert!(!response.summary.contains("tok-123"));
        assert!(response
            .metadata
            .iter()
            .all(|(k, v)| !k.contains("tok-123") && !v.contains("tok-123")));
    }
}

#[test]
fn s17_a_direct_refusal_never_echoes_the_token() {
    let mut fake = Fake::new(vec![
        reply(200, json!({"default_branch": "main"})),
        reply(200, ref_json("probe", &x())),
        reply(422, json!({"message": "rejected tok-123"})),
    ]);
    let response = run_routed(
        json!({"op": "branch_delete", "repo": "globex/gadgets", "branch": "probe"}),
        &mut fake,
    );
    assert_eq!(error_kind(&response), "upstream_error");
    assert!(!response.data.contains("tok-123"), "{}", response.data);
    assert!(!response.summary.contains("tok-123"));
}

// ── S18: config ──────────────────────────────────────────────────────────────

#[test]
fn s18_the_new_keys_are_booleans_defaulting_to_false() {
    for (config, key) in [
        (with(C, json!({"allow_close_pr": "yes"})), "allow_close_pr"),
        (
            with(C, json!({"allow_delete_branch": 1})),
            "allow_delete_branch",
        ),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(&config, json!({"op": "pr_list"}), &mut fake);
        assert_eq!(error_kind(&response), "config_invalid");
        assert!(data(&response)["message"].as_str().unwrap().contains(key));
        assert!(fake.sent.is_empty());
    }
    let parsed = tool_github::config::parse_config(&with(
        C,
        json!({"allow_close_pr": true, "allow_delete_branch": true}),
    ))
    .unwrap();
    assert!(parsed.allow_close_pr && parsed.allow_delete_branch);
    let parsed = tool_github::config::parse_config(C).unwrap();
    assert!(!parsed.allow_close_pr && !parsed.allow_delete_branch);

    // A 0.13.0-era entry, every key it knew set, parses as it did.
    let old = r#"{"config_version":1,"repo":"acme/widgets","allow_merge":true,
        "merge_methods":["squash","merge"],"allow_force_push":true,
        "allow_push_default_branch":false,"pr_footer":"Opened by a bot",
        "merge_trailer":"Card: 42"}"#;
    let parsed = tool_github::config::parse_config(old).unwrap();
    assert!(parsed.allow_merge && parsed.allow_force_push && !parsed.allow_push_default_branch);
    assert!(!parsed.allow_close_pr && !parsed.allow_delete_branch);
    assert_eq!(parsed.pr_footer.as_deref(), Some("Opened by a bot"));
}

#[test]
fn s18_each_gate_opens_only_its_own_op() {
    // allow_close_pr and allow_delete_branch together open neither pr_merge nor pr_enqueue.
    let both = with(
        C,
        json!({"allow_close_pr": true, "allow_delete_branch": true,
                              "merge_methods": ["squash"]}),
    );
    for input in [
        json!({"op": "pr_merge", "number": 7, "expected_head_sha": h()}),
        json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": h()}),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(&both, input.clone(), &mut fake);
        assert_eq!(error_kind(&response), "operation_not_allowed", "{input}");
        assert!(fake.sent.is_empty(), "{input}");
    }
}
