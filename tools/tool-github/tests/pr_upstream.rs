//! Host-target scenarios for `pr_upstream`: a capsule pinned to a fork (`forker/widgets`)
//! opening, editing and reading pull requests on the repository it forked from
//! (`acme/widgets`). Driven through `ops::run_with_env` with a fake transport that records every
//! request and log download, and panics when it runs out of replies.

use std::cell::RefCell;
use std::path::Path;

use serde_json::{json, Value};
use tool_github::config::parse_config;
use tool_github::input::OPS;
use tool_github::ops::{
    self, Download, DownloadError, HttpReply, OpStatus, Response, Route, Transport,
};

const FORK: &str = r#"{"config_version":1,"repo":"forker/widgets","pr_upstream":"acme/widgets"}"#;
const PLAIN: &str = r#"{"config_version":1,"repo":"forker/widgets"}"#;
const GATEWAY: &str = "http://127.0.0.1:1";
const API_URL: &str = "http://127.0.0.1:2";
const TOKEN: &str = "ghp_fakeForkerValue0123456789";
const LOG_URL: &str = "https://results.example.test/x/job-logs.txt?sig=SIGNED";
const UP: &str = "acme/widgets";

/// The head repo of a pull request or run that is not ours, in every shape it arrives in:
/// another owner's, the upstream itself, another repo of the fork's owner, `null` (a deleted
/// fork) and no key at all.
const FOREIGN: [Option<Option<&str>>; 5] = [
    Some(Some("stranger/widgets")),
    Some(Some("acme/widgets")),
    Some(Some("forker/other")),
    Some(None),
    None,
];

/// Strings only a foreign pull request, run or job holds.
const MARKERS: [&str; 8] = [
    "MARKER-TITLE",
    "MARKER-BODY",
    "MARKER-AUTHOR",
    "MARKER-BRANCH",
    "MARKER-LABEL",
    "MARKER-RUN",
    "stranger",
    "forker/other",
];

#[derive(Debug, Clone, PartialEq)]
struct Sent {
    direct_to: Option<String>,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Value>,
}

#[derive(Default)]
struct Fake {
    replies: Vec<HttpReply>,
    sent: Vec<Sent>,
    /// `(url, headers)` of every log download.
    fetched: Vec<(String, Vec<(String, String)>)>,
}

impl Fake {
    fn new(replies: Vec<HttpReply>) -> Self {
        Self {
            replies: replies.into_iter().rev().collect(),
            ..Self::default()
        }
    }

    fn paths(&self) -> Vec<String> {
        self.sent
            .iter()
            .map(|sent| format!("{} {}", sent.method, sent.path))
            .collect()
    }
}

impl Transport for Fake {
    fn request(
        &mut self,
        method: &str,
        path: &str,
        _headers: &[(String, String)],
        _body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        panic!("ops sends through request_via, not request ({method} {path})")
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
        Ok(self
            .replies
            .pop()
            .unwrap_or_else(|| panic!("fake ran out of replies at {method} {path}")))
    }

    fn download(
        &mut self,
        url: &str,
        headers: &[(String, String)],
        _keep_last: usize,
    ) -> Result<Download, DownloadError> {
        self.fetched.push((url.to_string(), headers.to_vec()));
        Ok(Download {
            status: 200,
            location: None,
            tail: b"one\ntwo\n".to_vec(),
            bytes_total: 8,
            newlines_total: 2,
        })
    }
}

fn reply(status: u16, body: Value) -> HttpReply {
    HttpReply {
        status,
        location: None,
        body: body.to_string().into_bytes(),
    }
}

fn ok(body: Value) -> HttpReply {
    reply(200, body)
}

fn redirect() -> HttpReply {
    HttpReply {
        status: 302,
        location: Some(LOG_URL.to_string()),
        body: Vec::new(),
    }
}

fn panicking_env(name: &str) -> Option<String> {
    panic!("the environment lookup must not be called, but was asked for {name}")
}

fn run_in(
    dir: &Path,
    config: &str,
    input: &Value,
    fake: &mut Fake,
    env: &dyn Fn(&str) -> Option<String>,
) -> Response {
    ops::run_with_env(
        Some(GATEWAY),
        Some(config),
        &input.to_string(),
        fake,
        dir,
        env,
    )
}

/// A call through the gateway, with an environment that must never be read.
fn run(config: &str, input: &Value, fake: &mut Fake) -> Response {
    run_in(Path::new("."), config, input, fake, &panicking_env)
}

/// `input` with `repo` set to the upstream.
fn up(mut input: Value) -> Value {
    input["repo"] = json!(UP);
    input
}

fn data(response: &Response) -> Value {
    serde_json::from_str(&response.data).unwrap()
}

fn keys(response: &Response) -> Vec<String> {
    data(response)
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn metadata<'a>(response: &'a Response, key: &str) -> Option<&'a str> {
    response
        .metadata
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn passed(response: &Response) -> Value {
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    data(response)
}

fn refused(response: &Response, error_kind: &str) -> Value {
    let value = data(response);
    assert_eq!(value["ok"], json!(false), "{value}");
    assert_eq!(value["error_kind"], json!(error_kind), "{value}");
    value
}

fn assert_no_marker(response: &Response) {
    let everything = format!(
        "{}\n{}\n{:?}",
        response.summary, response.data, response.metadata
    );
    for marker in MARKERS {
        assert!(!everything.contains(marker), "{marker}: {everything}");
    }
}

fn sha() -> String {
    "a".repeat(40)
}

/// A pull request of ours from `head_repo`.
fn pr(number: u64, head_repo: &str) -> Value {
    json!({
        "number": number,
        "html_url": format!("https://github.com/{UP}/pull/{number}"),
        "state": "open",
        "mergeable": true,
        "title": "Add feature",
        "body": "does the thing",
        "head": {"sha": sha(), "ref": "topic", "repo": {"full_name": head_repo}},
        "base": {"ref": "main"},
    })
}

fn ours(number: u64) -> Value {
    pr(number, "forker/widgets")
}

/// A pull request that is not ours, holding every marker.
fn foreign_pr(number: u64, form: Option<Option<&str>>) -> Value {
    let mut pr = json!({
        "number": number,
        "html_url": format!("https://github.com/{UP}/pull/{number}"),
        "state": "open",
        "title": "MARKER-TITLE",
        "body": "MARKER-BODY",
        "user": {"login": "MARKER-AUTHOR"},
        "head": {"sha": sha(), "ref": "MARKER-BRANCH", "label": "forker:MARKER-LABEL"},
        "base": {"ref": "main"},
    });
    match form {
        Some(Some(name)) => pr["head"]["repo"] = json!({"full_name": name}),
        Some(None) => pr["head"]["repo"] = Value::Null,
        None => {}
    }
    pr
}

fn workflow_run(id: u64, head_repo: Option<Option<&str>>) -> Value {
    let mut run = json!({
        "id": id, "name": "CI", "workflow_id": 1, "event": "pull_request",
        "status": "completed", "conclusion": "success", "head_sha": sha(),
        "head_branch": "topic", "run_attempt": 1, "html_url": "u",
        "created_at": "c", "updated_at": "u",
    });
    match head_repo {
        Some(Some(name)) => run["head_repository"] = json!({"full_name": name}),
        Some(None) => run["head_repository"] = Value::Null,
        None => {}
    }
    run
}

fn foreign_run(id: u64, form: Option<Option<&str>>) -> Value {
    let mut run = workflow_run(id, form);
    run["name"] = json!("MARKER-RUN");
    run["head_branch"] = json!("MARKER-BRANCH");
    run["display_title"] = json!("MARKER-TITLE");
    run
}

fn our_run() -> Value {
    workflow_run(7, Some(Some("forker/widgets")))
}

fn jobs() -> Value {
    json!({"total_count": 1, "jobs": [{"id": 70, "name": "build", "status": "completed",
        "conclusion": "success", "steps": []}]})
}

fn job() -> Value {
    json!({"id": 70, "run_id": 7, "name": "MARKER-RUN", "head_branch": "MARKER-BRANCH"})
}

/// The five optional replies `pr_view` reads after the pull request.
fn view_tail() -> Vec<HttpReply> {
    vec![
        ok(json!([])),
        ok(json!({"check_runs": [{"name": "ci", "status": "completed", "conclusion": "success"}]})),
        ok(json!({"statuses": []})),
        ok(json!([])),
        ok(json!([])),
    ]
}

fn view_replies() -> Vec<HttpReply> {
    let mut replies = vec![ok(ours(5))];
    replies.extend(view_tail());
    replies
}

/// One valid input per op. A new op has no entry, which fails the tests that loop over `OPS`
/// until someone decides whether the upstream allows it.
fn input_for(op: &str) -> Value {
    let mut input = match op {
        "push" => json!({"head_sha": sha(), "remote_branch": "topic"}),
        "fetch" => json!({"branch": "topic"}),
        "branch_view" => json!({"branch": "topic"}),
        "pr_create" => json!({"title": "t", "head": "topic", "base": "main"}),
        "pr_view" => json!({"number": 5}),
        "pr_list" => json!({}),
        "pr_merge" => json!({"number": 5, "expected_head_sha": sha(), "method": "merge"}),
        "pr_edit" => json!({"number": 5, "title": "t"}),
        "run_list" => json!({"head_sha": sha()}),
        "run_jobs" => json!({"run_id": 7}),
        "job_log" => json!({"job_id": 70}),
        "run_rerun_failed" => json!({"run_id": 7}),
        "pr_close" => json!({"number": 5, "comment": "closing"}),
        "branch_delete" => json!({"branch": "topic"}),
        "pr_enqueue" => json!({"number": 5, "expected_head_sha": sha()}),
        other => panic!("no input for {other}: say whether pr_upstream allows it"),
    };
    input["op"] = json!(op);
    input
}

const ALLOWED: [&str; 7] = [
    "pr_create",
    "pr_view",
    "pr_list",
    "pr_edit",
    "run_list",
    "run_jobs",
    "job_log",
];

/// The replies each allowed op needs on `repo`, its pull requests and runs from `head_repo`.
fn replies_for(op: &str, upstream: bool) -> Vec<HttpReply> {
    match op {
        "pr_create" => vec![reply(201, ours(5))],
        "pr_view" => view_replies(),
        "pr_list" => vec![ok(json!([ours(5)]))],
        "pr_edit" if upstream => vec![ok(ours(5)), ok(ours(5))],
        "pr_edit" => vec![ok(ours(5))],
        "run_list" => vec![ok(json!({"total_count": 1, "workflow_runs": [our_run()]}))],
        "run_jobs" if upstream => vec![ok(our_run()), ok(jobs())],
        "run_jobs" => vec![ok(jobs())],
        "job_log" if upstream => vec![ok(job()), ok(our_run()), redirect()],
        "job_log" => vec![redirect()],
        other => panic!("no replies for {other}"),
    }
}

// ── S1 ───────────────────────────────────────────────────────────────────────

fn config_with(pr_upstream: Value) -> String {
    json!({"config_version": 1, "repo": "forker/widgets", "pr_upstream": pr_upstream}).to_string()
}

#[test]
fn s1_pr_upstream_parses_keeping_the_operators_spelling() {
    let config = parse_config(&config_with(json!("Acme/Widgets"))).unwrap();
    assert_eq!(config.pr_upstream.as_deref(), Some("Acme/Widgets"));
    assert_eq!(parse_config(PLAIN).unwrap().pr_upstream, None);
}

#[test]
fn s1_a_value_that_is_not_one_owner_name_is_refused() {
    for bad in [
        json!(5),
        json!(true),
        json!(["acme/widgets"]),
        Value::Null,
        json!(""),
        json!("widgets"),
        json!("a/b/c"),
        json!("/widgets"),
        json!("acme/"),
    ] {
        let mut fake = Fake::default();
        let response = run(&config_with(bad.clone()), &input_for("pr_list"), &mut fake);
        let value = refused(&response, "config_invalid");
        let message = value["message"].as_str().unwrap();
        assert!(
            message.starts_with("pr_upstream must be"),
            "{bad}: {message}"
        );
        assert!(fake.sent.is_empty());
    }
}

#[test]
fn s1_pr_upstream_needs_a_single_repo_other_than_itself() {
    let several = json!({"config_version": 1, "repos": ["forker/widgets"],
        "pr_upstream": "acme/widgets"});
    let message = parse_config(&several.to_string()).unwrap_err();
    assert!(
        message.contains("pr_upstream needs a single repo"),
        "{message}"
    );

    for same in ["forker/widgets", "Forker/Widgets"] {
        let message = parse_config(&config_with(json!(same))).unwrap_err();
        assert!(
            message.starts_with("pr_upstream names the pinned repo"),
            "{message}"
        );
    }

    let owners = json!({"config_version": 1, "repo": "forker/widgets",
        "pr_upstream": "acme/widgets", "owners": {"acme": "ACME_PAT"}});
    let message = parse_config(&owners.to_string()).unwrap_err();
    assert!(
        message.contains("owners maps 'acme', which owns no pinned repo"),
        "{message}"
    );
}

// ── S2 ───────────────────────────────────────────────────────────────────────

#[test]
fn s2_without_pr_upstream_the_repo_is_refused_as_before() {
    for op in OPS {
        let mut fake = Fake::default();
        let response = run(PLAIN, &up(input_for(op)), &mut fake);
        let value = refused(&response, "repo_not_allowed");
        assert_eq!(
            value["message"],
            json!(
                "repo 'acme/widgets' is not pinned by this tool's config:; this tool's entry \
                 may only touch forker/widgets"
            ),
            "{op}"
        );
        assert!(fake.sent.is_empty());
    }
}

#[test]
fn a_repo_that_is_neither_pinned_nor_the_upstream_is_told_of_both() {
    let mut fake = Fake::default();
    let mut input = input_for("pr_list");
    input["repo"] = json!("stranger/widgets");
    let value = refused(&run(FORK, &input, &mut fake), "repo_not_allowed");
    let message = value["message"].as_str().unwrap();
    assert!(message.contains("forker/widgets"), "{message}");
    assert!(message.contains("pr_upstream acme/widgets"), "{message}");
    assert!(fake.sent.is_empty());
}

// ── S3 ───────────────────────────────────────────────────────────────────────

/// Every gate `config:` has, open.
const EVERYTHING: &str = r#"{"config_version":1,"repo":"forker/widgets",
    "pr_upstream":"acme/widgets","allow_merge":true,"allow_close_pr":true,
    "allow_delete_branch":true,"allow_rerun":true,"allow_force_push":true,
    "allow_push_default_branch":true,"merge_methods":["merge","squash","rebase"]}"#;

#[test]
fn s3_each_op_on_the_upstream_is_allowed_or_refused() {
    for op in OPS {
        let input = up(input_for(op));
        if ALLOWED.contains(op) {
            let mut fake = Fake::new(replies_for(op, true));
            passed(&run(EVERYTHING, &input, &mut fake));
            assert!(!fake.sent.is_empty(), "{op}");
            for sent in &fake.sent {
                assert!(
                    sent.path.starts_with("/repos/acme/widgets/"),
                    "{op}: {sent:?}"
                );
            }
        } else {
            let mut fake = Fake::default();
            let response = run(EVERYTHING, &input, &mut fake);
            let value = refused(&response, "operation_not_allowed");
            assert_eq!(
                value["message"],
                json!(format!(
                    "{op} is not allowed on the upstream acme/widgets: this tool runs only \
                     pr_create, pr_view, pr_edit, pr_list, run_list, run_jobs and job_log there, \
                     and no config: key changes this; leave \"repo\" out to use the pinned repo \
                     forker/widgets"
                ))
            );
            assert!(fake.sent.is_empty() && fake.fetched.is_empty(), "{op}");
        }
    }
}

#[test]
fn a_call_on_the_pinned_repo_is_the_same_with_and_without_pr_upstream() {
    for op in ALLOWED {
        for repo in [None, Some("Forker/Widgets")] {
            let mut input = input_for(op);
            if let Some(repo) = repo {
                input["repo"] = json!(repo);
            }
            let mut plain = Fake::new(replies_for(op, false));
            let mut forked = Fake::new(replies_for(op, false));
            let without = run(PLAIN, &input, &mut plain);
            let with = run(FORK, &input, &mut forked);
            passed(&without);
            assert_eq!(with, without, "{op}");
            assert_eq!(forked.sent, plain.sent, "{op}");
            assert_eq!(forked.fetched, plain.fetched, "{op}");
        }
    }
}

// ── S4, S5, S6, S7 ───────────────────────────────────────────────────────────

fn create(head: &str) -> Value {
    up(json!({"op": "pr_create", "title": "t", "head": head, "base": "main"}))
}

#[test]
fn s4_pr_create_opens_from_the_pinned_repos_branch() {
    for head in ["topic", "forker:topic", "Forker:topic"] {
        let mut fake = Fake::new(vec![reply(201, ours(5))]);
        let response = run(FORK, &create(head), &mut fake);
        let value = passed(&response);
        assert_eq!(fake.paths(), ["POST /repos/acme/widgets/pulls"]);
        assert_eq!(
            fake.sent[0].body,
            Some(json!({"title": "t", "head": "forker:topic", "base": "main"})),
            "{head}"
        );
        assert_eq!(value["number"], json!(5));
        assert_eq!(
            value["url"],
            json!("https://github.com/acme/widgets/pull/5")
        );
        assert_eq!(value["head_sha"], json!(sha()));
        assert_eq!(
            metadata(&response, "resource_id"),
            Some("github:acme/widgets:pr:5")
        );
    }
}

#[test]
fn s4_the_upstream_is_sent_in_the_operators_spelling() {
    let mut fake = Fake::new(vec![reply(201, ours(5))]);
    let mut input = create("topic");
    input["repo"] = json!("ACME/Widgets");
    passed(&run(FORK, &input, &mut fake));
    assert_eq!(fake.paths(), ["POST /repos/acme/widgets/pulls"]);
}

#[test]
fn s4_body_file_and_pr_footer_apply_on_the_upstream() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("body.md"), "from a file").unwrap();
    let config = json!({"config_version": 1, "repo": "forker/widgets",
        "pr_upstream": "acme/widgets", "pr_footer": "Footer line"})
    .to_string();
    let mut created = ours(5);
    created["body"] = json!("from a file\n\nFooter line");
    let mut fake = Fake::new(vec![reply(201, created)]);
    let mut input = create("topic");
    input["body_file"] = json!("body.md");
    let value = passed(&run_in(
        dir.path(),
        &config,
        &input,
        &mut fake,
        &panicking_env,
    ));
    assert_eq!(value["body_verified"], json!(true));
    assert_eq!(
        fake.sent[0].body.as_ref().unwrap()["body"],
        json!("from a file\n\nFooter line")
    );
}

#[test]
fn s5_pr_create_refuses_any_other_head_before_anything_is_sent() {
    // `owners` with a panicking lookup: the head is refused before the credential is read.
    let config = r#"{"config_version":1,"repo":"forker/widgets","pr_upstream":"acme/widgets",
        "owners":{"forker":"FORKER_PAT"}}"#;
    for (head, error_kind) in [
        ("stranger:topic", "repo_not_allowed"),
        ("acme:topic", "repo_not_allowed"),
        ("forker:", "invalid_input"),
        ("forker:a:b", "invalid_input"),
        ("forker/widgets:topic", "repo_not_allowed"),
        ("bad..name", "invalid_input"),
    ] {
        let mut fake = Fake::default();
        refused(&run(config, &create(head), &mut fake), error_kind);
        assert!(fake.sent.is_empty(), "{head}");
    }
}

#[test]
fn s6_two_repos_of_one_owner_send_head_repo_as_owner_and_name() {
    for pinned in ["acme/widgets-fork", "Acme/widgets-fork"] {
        let config =
            json!({"config_version": 1, "repo": pinned, "pr_upstream": "acme/widgets"}).to_string();
        let owner = pinned.split('/').next().unwrap();
        let mut fake = Fake::new(vec![reply(201, pr(5, "acme/widgets-fork"))]);
        passed(&run(&config, &create("topic"), &mut fake));
        let body = fake.sent[0].body.as_ref().unwrap();
        assert_eq!(body["head"], json!(format!("{owner}:topic")));
        assert_eq!(body["head_repo"], json!(pinned));

        // Not on the pinned repo.
        let mut fake = Fake::new(vec![reply(201, pr(6, "acme/widgets-fork"))]);
        let input = json!({"op": "pr_create", "title": "t", "head": "topic", "base": "main"});
        passed(&run(&config, &input, &mut fake));
        assert_eq!(fake.sent[0].body.as_ref().unwrap().get("head_repo"), None);
    }
}

#[test]
fn s7_a_created_pull_request_with_the_wrong_head_repo_is_head_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("body.md"), "from a file").unwrap();
    for form in FOREIGN {
        for body_key in ["body", "body_file"] {
            // The stored body differs from the one sent too.
            let mut fake = Fake::new(vec![reply(201, foreign_pr(5, form))]);
            let mut input = create("topic");
            input[body_key] = json!(if body_key == "body" {
                "text"
            } else {
                "body.md"
            });
            let response = run_in(dir.path(), FORK, &input, &mut fake, &panicking_env);
            let value = refused(&response, "head_mismatch");
            assert_eq!(response.status, OpStatus::Error);
            assert_eq!(value["number"], json!(5));
            assert_eq!(
                value["url"],
                json!("https://github.com/acme/widgets/pull/5")
            );
            assert_eq!(
                value["message"],
                json!(
                    "PR #5 exists at https://github.com/acme/widgets/pull/5, but its head is \
                     not a branch of the pinned repo forker/widgets; a person has to close it, \
                     because this tool cannot close a pull request on the upstream acme/widgets"
                )
            );
            assert_eq!(
                fake.paths(),
                ["POST /repos/acme/widgets/pulls"],
                "nothing to clean up"
            );
            assert_no_marker(&response);
        }
    }
}

// ── S8, S9 ───────────────────────────────────────────────────────────────────

#[test]
fn s8_pr_view_on_the_upstream_reads_what_it_reads_on_a_pinned_repo() {
    let mut replies = vec![ok(pr(5, "Forker/Widgets"))];
    replies.extend(view_tail());
    let mut upstream = Fake::new(replies);
    let on_upstream = run(FORK, &up(input_for("pr_view")), &mut upstream);
    passed(&on_upstream);

    let mut pinned = Fake::new(view_replies());
    let on_pinned = run(FORK, &input_for("pr_view"), &mut pinned);
    passed(&on_pinned);

    let moved: Vec<String> = pinned
        .paths()
        .iter()
        .map(|path| path.replace("forker/widgets", UP))
        .collect();
    assert_eq!(upstream.paths(), moved);
    assert_eq!(keys(&on_upstream), keys(&on_pinned));
    assert_eq!(data(&on_upstream)["checks"], data(&on_pinned)["checks"]);
}

#[test]
fn s8_pr_edit_reads_then_patches_on_the_upstream_and_only_patches_on_a_pinned_repo() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("body.md"), "from a file").unwrap();
    let config = json!({"config_version": 1, "repo": "forker/widgets",
        "pr_upstream": "acme/widgets", "pr_footer": "Footer line"})
    .to_string();
    for (key, given, sent) in [
        ("title", "new title", "new title"),
        ("body", "new body", "new body\n\nFooter line"),
        ("body_file", "body.md", "from a file\n\nFooter line"),
    ] {
        let mut stored = pr(5, "Forker/Widgets");
        stored["body"] = json!(sent);
        let mut input = json!({"op": "pr_edit", "number": 5});
        input[key] = json!(given);
        let patch = if key == "title" {
            json!({"title": sent})
        } else {
            json!({"body": sent})
        };

        let mut upstream = Fake::new(vec![ok(stored.clone()), ok(stored.clone())]);
        let on_upstream = run_in(
            dir.path(),
            &config,
            &up(input.clone()),
            &mut upstream,
            &panicking_env,
        );
        passed(&on_upstream);
        assert_eq!(
            upstream.paths(),
            [
                "GET /repos/acme/widgets/pulls/5",
                "PATCH /repos/acme/widgets/pulls/5"
            ]
        );
        assert_eq!(upstream.sent[1].body, Some(patch.clone()), "{key}");

        let mut pinned = Fake::new(vec![ok(stored)]);
        let on_pinned = run_in(dir.path(), &config, &input, &mut pinned, &panicking_env);
        passed(&on_pinned);
        assert_eq!(pinned.paths(), ["PATCH /repos/forker/widgets/pulls/5"]);
        assert_eq!(keys(&on_upstream), keys(&on_pinned));
    }
}

#[test]
fn s9_pr_view_and_pr_edit_refuse_a_pull_request_that_is_not_ours() {
    for op in ["pr_view", "pr_edit"] {
        let mut texts = Vec::new();
        for form in FOREIGN {
            let mut fake = Fake::new(vec![ok(foreign_pr(5, form))]);
            let response = run(FORK, &up(input_for(op)), &mut fake);
            refused(&response, "repo_not_allowed");
            assert_eq!(
                fake.paths(),
                ["GET /repos/acme/widgets/pulls/5"],
                "{op} {form:?}"
            );
            assert_no_marker(&response);
            texts.push(response);
        }
        assert_eq!(
            data(&texts[0]),
            json!({"ok": false, "error_kind": "repo_not_allowed", "message":
                "PR #5 on the upstream acme/widgets is not from the pinned repo forker/widgets; \
                 this tool reads and edits on the upstream only what comes from forker/widgets"})
        );
        assert!(texts.windows(2).all(|pair| pair[0] == pair[1]), "{op}");
    }
}

#[test]
fn s9_an_unreadable_body_file_is_refused_before_the_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut fake = Fake::default();
    let input = up(json!({"op": "pr_edit", "number": 5, "body_file": "absent.md"}));
    refused(
        &run_in(dir.path(), FORK, &input, &mut fake, &panicking_env),
        "invalid_input",
    );
    assert!(fake.sent.is_empty());
}

// ── S10 ──────────────────────────────────────────────────────────────────────

/// A full page: our pull request `first` and 99 foreign ones, of every form.
fn full_page(first: u64) -> Value {
    let mut items = vec![ours(first)];
    items.extend((0..99).map(|i| foreign_pr(1000 + i, FOREIGN[i as usize % FOREIGN.len()])));
    json!(items)
}

#[test]
fn s10_pr_list_returns_only_ours() {
    for (head, query) in [
        (None, ""),
        (Some("topic"), "head=forker%3Atopic&"),
        (Some("forker:topic"), "head=forker%3Atopic&"),
    ] {
        let mut items = vec![ours(5), pr(6, "FORKER/widgets")];
        items.extend(FOREIGN.iter().map(|form| foreign_pr(9, *form)));
        let mut fake = Fake::new(vec![ok(json!(items))]);
        let mut input = up(json!({"op": "pr_list"}));
        if let Some(head) = head {
            input["head"] = json!(head);
        }
        let response = run(FORK, &input, &mut fake);
        let value = passed(&response);
        assert_eq!(
            fake.paths(),
            [format!(
                "GET /repos/acme/widgets/pulls?{query}per_page=100&page=1"
            )]
        );
        let numbers: Vec<&Value> = value["prs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| &item["number"])
            .collect();
        assert_eq!(numbers, [&json!(5), &json!(6)]);
        assert_eq!(value["complete"], json!(true));
        assert_eq!(
            metadata(&response, "resource_id"),
            Some("github:acme/widgets:pulls")
        );
        assert_no_marker(&response);

        let mut pinned = Fake::new(vec![ok(json!([ours(5)]))]);
        let on_pinned = passed(&run(FORK, &json!({"op": "pr_list"}), &mut pinned));
        assert_eq!(
            value["prs"][0]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            on_pinned["prs"][0]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>()
        );
    }
}

/// GitHub answers `head=<owner>:<branch>` with nothing for a branch of a second repo of the base
/// repo's owner, so the tool sends no filter there and matches the branch itself.
#[test]
fn s10_two_repos_of_one_owner_match_the_head_branch_in_the_tool() {
    let config = r#"{"config_version":1,"repo":"acme/widgets-fork","pr_upstream":"acme/widgets"}"#;
    for head in ["topic", "Acme:topic"] {
        let mut other_branch = pr(6, "acme/widgets-fork");
        other_branch["head"]["ref"] = json!("Topic");
        let items = json!([pr(5, "acme/widgets-fork"), other_branch, pr(7, UP)]);
        let mut fake = Fake::new(vec![ok(items)]);
        let value = passed(&run(
            config,
            &up(json!({"op": "pr_list", "head": head})),
            &mut fake,
        ));
        assert_eq!(
            fake.paths(),
            ["GET /repos/acme/widgets/pulls?per_page=100&page=1"]
        );
        let numbers: Vec<&Value> = value["prs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| &item["number"])
            .collect();
        assert_eq!(numbers, [&json!(5)], "{head}");
    }
}

#[test]
fn s10_a_foreign_head_filter_is_refused_with_nothing_sent() {
    let mut fake = Fake::default();
    let input = up(json!({"op": "pr_list", "head": "stranger:topic"}));
    refused(&run(FORK, &input, &mut fake), "repo_not_allowed");
    assert!(fake.sent.is_empty());
}

#[test]
fn s10_reading_stops_at_a_short_page() {
    let mut fake = Fake::new(vec![ok(full_page(1)), ok(json!([ours(2)]))]);
    let response = run(
        FORK,
        &up(json!({"op": "pr_list", "state": "all"})),
        &mut fake,
    );
    let value = passed(&response);
    assert_eq!(
        fake.paths(),
        [
            "GET /repos/acme/widgets/pulls?state=all&per_page=100&page=1",
            "GET /repos/acme/widgets/pulls?state=all&per_page=100&page=2",
        ]
    );
    assert_eq!(value["prs"].as_array().unwrap().len(), 2);
    assert_eq!(value["complete"], json!(true));
    assert!(
        !response.summary.contains("incomplete"),
        "{}",
        response.summary
    );
    assert_no_marker(&response);
}

#[test]
fn s10_reading_stops_after_ten_full_pages_and_says_so() {
    let mut fake = Fake::new((1..=10).map(|page| ok(full_page(page))).collect());
    let response = run(FORK, &up(json!({"op": "pr_list"})), &mut fake);
    let value = passed(&response);
    assert_eq!(fake.sent.len(), 10);
    assert_eq!(value["prs"].as_array().unwrap().len(), 10);
    assert_eq!(value["complete"], json!(false));
    assert!(
        response.summary.contains("incomplete"),
        "{}",
        response.summary
    );
}

#[test]
fn s10_a_failed_page_is_the_error_never_a_partial_list() {
    for (failed, error_kind) in [
        (reply(500, json!({"message": "boom"})), "upstream_error"),
        (ok(json!({"message": "not a list"})), "response_invalid"),
    ] {
        let mut fake = Fake::new(vec![ok(full_page(1)), failed]);
        let response = run(FORK, &up(json!({"op": "pr_list"})), &mut fake);
        let value = refused(&response, error_kind);
        assert_eq!(value.get("prs"), None);
    }
}

#[test]
fn s10_pr_list_on_the_pinned_repo_is_one_unpaged_request() {
    let mut fake = Fake::new(vec![ok(json!([ours(5)]))]);
    let value = passed(&run(FORK, &json!({"op": "pr_list"}), &mut fake));
    assert_eq!(fake.paths(), ["GET /repos/forker/widgets/pulls"]);
    assert_eq!(value.get("complete"), None);
}

// ── S11 ──────────────────────────────────────────────────────────────────────

fn runs_reply(total_count: u64) -> HttpReply {
    let mut runs = vec![our_run(), workflow_run(8, Some(Some("Forker/Widgets")))];
    runs.extend(FOREIGN.iter().map(|form| foreign_run(9, *form)));
    ok(json!({"total_count": total_count, "workflow_runs": runs}))
}

#[test]
fn s11_run_list_returns_only_our_runs() {
    for (total_count, complete) in [(7, true), (187, false)] {
        let mut fake = Fake::new(vec![runs_reply(total_count)]);
        let response = run(FORK, &up(input_for("run_list")), &mut fake);
        let value = passed(&response);
        assert_eq!(
            fake.paths(),
            [format!(
                "GET /repos/acme/widgets/actions/runs?head_sha={}&per_page=100",
                sha()
            )]
        );
        let ids: Vec<&Value> = value["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|run| &run["id"])
            .collect();
        assert_eq!(ids, [&json!(7), &json!(8)]);
        assert_eq!(value["total_count"], json!(2));
        assert_eq!(value["complete"], json!(complete));
        assert!(
            response
                .summary
                .contains("5 run(s) of other repositories left out"),
            "{}",
            response.summary
        );
        assert_eq!(response.summary.contains("incomplete"), !complete);
        assert!(!response.summary.contains("187"), "{}", response.summary);
        assert_no_marker(&response);
    }
}

#[test]
fn s11_run_list_on_the_pinned_repo_has_no_complete_key() {
    let mut fake = Fake::new(vec![runs_reply(187)]);
    let value = passed(&run(FORK, &input_for("run_list"), &mut fake));
    assert_eq!(value["total_count"], json!(187));
    assert_eq!(value["runs"].as_array().unwrap().len(), 7);
    assert_eq!(value.get("complete"), None);
}

// ── S12, S13 ─────────────────────────────────────────────────────────────────

#[test]
fn s12_run_jobs_and_job_log_work_on_our_runs() {
    let mut fake = Fake::new(replies_for("run_jobs", true));
    let response = run(FORK, &up(input_for("run_jobs")), &mut fake);
    passed(&response);
    assert_eq!(
        fake.paths(),
        [
            "GET /repos/acme/widgets/actions/runs/7",
            "GET /repos/acme/widgets/actions/runs/7/jobs?filter=latest&per_page=100",
        ]
    );
    let mut pinned = Fake::new(replies_for("run_jobs", false));
    let on_pinned = run(FORK, &input_for("run_jobs"), &mut pinned);
    assert_eq!(keys(&response), keys(&on_pinned));
    assert_eq!(
        pinned.paths(),
        ["GET /repos/forker/widgets/actions/runs/7/jobs?filter=latest&per_page=100"]
    );

    let mut fake = Fake::new(replies_for("job_log", true));
    let response = run(FORK, &up(input_for("job_log")), &mut fake);
    passed(&response);
    assert_eq!(
        fake.paths(),
        [
            "GET /repos/acme/widgets/actions/jobs/70",
            "GET /repos/acme/widgets/actions/runs/7",
            "GET /repos/acme/widgets/actions/jobs/70/logs",
        ]
    );
    assert_eq!(
        fake.fetched,
        [(LOG_URL.to_string(), ops::download_headers())]
    );
    assert_no_marker(&response);
    let mut pinned = Fake::new(replies_for("job_log", false));
    let on_pinned = run(FORK, &input_for("job_log"), &mut pinned);
    assert_eq!(keys(&response), keys(&on_pinned));
    assert_eq!(
        pinned.paths(),
        ["GET /repos/forker/widgets/actions/jobs/70/logs"]
    );
}

#[test]
fn s13_run_jobs_and_job_log_refuse_a_run_that_is_not_ours() {
    for (op, before, subject) in [
        ("run_jobs", vec![], "run 7"),
        ("job_log", vec![ok(job())], "job 70"),
    ] {
        let mut texts = Vec::new();
        for form in FOREIGN {
            let mut replies = before.clone();
            replies.push(ok(foreign_run(7, form)));
            let sent = replies.len();
            let mut fake = Fake::new(replies);
            let response = run(FORK, &up(input_for(op)), &mut fake);
            let value = refused(&response, "repo_not_allowed");
            assert_eq!(
                value["message"],
                json!(format!(
                    "{subject} on the upstream acme/widgets is not from the pinned repo \
                     forker/widgets; this tool reads and edits on the upstream only what comes \
                     from forker/widgets"
                ))
            );
            assert_eq!(fake.sent.len(), sent, "{op} {form:?}");
            assert!(fake.fetched.is_empty());
            assert_no_marker(&response);
            texts.push(response);
        }
        assert!(texts.windows(2).all(|pair| pair[0] == pair[1]), "{op}");
    }
}

#[test]
fn s13_a_job_with_no_usable_run_id_is_response_invalid() {
    for run_id in [Value::Null, json!(0), json!(-1), json!("7"), json!(1.5)] {
        let mut fake = Fake::new(vec![ok(json!({"id": 70, "run_id": run_id}))]);
        let response = run(FORK, &up(input_for("job_log")), &mut fake);
        refused(&response, "response_invalid");
        assert_eq!(fake.sent.len(), 1, "{run_id}");
    }
}

#[test]
fn s13_a_404_on_the_job_or_the_run_is_not_found() {
    let gone = || reply(404, json!({"message": "Not Found"}));
    for (op, replies) in [
        ("job_log", vec![gone()]),
        ("job_log", vec![ok(job()), gone()]),
        ("run_jobs", vec![gone()]),
    ] {
        let sent = replies.len();
        let mut fake = Fake::new(replies);
        let response = run(FORK, &up(input_for(op)), &mut fake);
        refused(&response, "not_found");
        assert_eq!(fake.sent.len(), sent);
        assert!(fake.fetched.is_empty());
        assert_no_marker(&response);
    }
}

// ── S14 ──────────────────────────────────────────────────────────────────────

fn with_owners() -> String {
    json!({"config_version": 1, "repo": "forker/widgets", "pr_upstream": "acme/widgets",
        "owners": {"forker": "FORKER_PAT"}, "api_url": API_URL})
    .to_string()
}

const CREDENTIAL_OPS: [&str; 3] = ["pr_create", "pr_edit", "job_log"];

#[test]
fn s14_the_pinned_owners_token_is_used_and_the_download_carries_none() {
    for op in CREDENTIAL_OPS {
        let asked = RefCell::new(Vec::new());
        let env = |name: &str| {
            asked.borrow_mut().push(name.to_string());
            (name == "FORKER_PAT").then(|| TOKEN.to_string())
        };
        let mut fake = Fake::new(replies_for(op, true));
        let response = run_in(
            Path::new("."),
            &with_owners(),
            &up(input_for(op)),
            &mut fake,
            &env,
        );
        passed(&response);
        assert_eq!(*asked.borrow(), ["FORKER_PAT"]);
        for sent in &fake.sent {
            assert_eq!(sent.direct_to.as_deref(), Some(API_URL), "{op}");
            assert!(sent
                .headers
                .contains(&("authorization".to_string(), format!("Bearer {TOKEN}"))));
        }
        for (_, headers) in &fake.fetched {
            assert_eq!(headers, &ops::download_headers());
        }
        assert!(!format!("{response:?}").contains(TOKEN));
    }
}

#[test]
fn s14_an_unset_variable_is_credential_missing() {
    for op in CREDENTIAL_OPS {
        let mut fake = Fake::default();
        let response = run_in(
            Path::new("."),
            &with_owners(),
            &up(input_for(op)),
            &mut fake,
            &|_| None,
        );
        let value = refused(&response, "credential_missing");
        let message = value["message"].as_str().unwrap();
        assert!(message.contains("owner 'forker'"), "{message}");
        assert!(message.contains("FORKER_PAT"), "{message}");
        assert!(fake.sent.is_empty());
    }
}

#[test]
fn s14_without_owners_the_gateway_is_used_or_missing() {
    for op in CREDENTIAL_OPS {
        let mut fake = Fake::new(replies_for(op, true));
        passed(&run(FORK, &up(input_for(op)), &mut fake));
        assert!(fake.sent.iter().all(|sent| sent.direct_to.is_none()));

        let mut fake = Fake::default();
        let response = ops::run_with_env(
            None,
            Some(FORK),
            &up(input_for(op)).to_string(),
            &mut fake,
            Path::new("."),
            &panicking_env,
        );
        refused(&response, "gateway_missing");
        assert!(fake.sent.is_empty());
    }
}

#[test]
fn s14_a_refused_op_reads_no_variable() {
    for op in OPS.iter().filter(|op| !ALLOWED.contains(op)) {
        let mut fake = Fake::default();
        refused(
            &run(&with_owners(), &up(input_for(op)), &mut fake),
            "operation_not_allowed",
        );
        assert!(fake.sent.is_empty());
    }
}
