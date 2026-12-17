//! Host-target scenarios for the GitHub Actions ops: `run_list`, `run_jobs`, `job_log` and
//! `run_rerun_failed`, driven through `ops::run_with_env` with a fake transport that records
//! every request, its route, and every log download.

use std::path::Path;

use serde_json::{json, Value};
use tool_github::log::LOG_DOWNLOAD_WINDOW_BYTES;
use tool_github::ops::{
    self, Download, DownloadError, HttpReply, OpStatus, Response, Route, Transport,
};

const C: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;
const R: &str = r#"{"config_version":1,"repo":"acme/widgets","allow_rerun":true}"#;
const GATEWAY: &str = "http://127.0.0.1:9";
const DIRECT: &str = r#"{"config_version":1,"repo":"acme/widgets","owners":{"acme":"ACME_GITHUB_PAT"},"api_url":"http://127.0.0.1:2"}"#;
const TOKEN: &str = "ghp_fakeAcmeValue0123456789";
const LOCATION: &str =
    "https://results.example.test/actions-results/x/job-logs.txt?sig=SIGNED&se=2026";
const LOG_HOST: &str = "https://results.example.test";

/// One scripted reply to a request through the gateway or `api_url`.
enum Scripted {
    Json(u16, Value),
    Raw(u16, Vec<u8>),
    Redirect(u16, Option<String>),
}

#[derive(Debug, Clone)]
struct Sent {
    direct_to: Option<String>,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Option<Value>,
}

#[derive(Debug, Clone)]
struct Fetched {
    url: String,
    headers: Vec<(String, String)>,
    keep_last: usize,
}

#[derive(Default)]
struct Fake {
    replies: Vec<Scripted>,
    downloads: Vec<Result<Download, DownloadError>>,
    sent: Vec<Sent>,
    fetched: Vec<Fetched>,
}

impl Fake {
    fn new(replies: Vec<Scripted>) -> Self {
        Self {
            replies: replies.into_iter().rev().collect(),
            ..Self::default()
        }
    }

    fn with_downloads(mut self, downloads: Vec<Result<Download, DownloadError>>) -> Self {
        self.downloads = downloads.into_iter().rev().collect();
        self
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
        let next = self
            .replies
            .pop()
            .unwrap_or_else(|| panic!("fake ran out of replies at {method} {path}"));
        Ok(match next {
            Scripted::Json(status, body) => HttpReply {
                status,
                location: None,
                body: body.to_string().into_bytes(),
            },
            Scripted::Raw(status, body) => HttpReply {
                status,
                location: None,
                body,
            },
            Scripted::Redirect(status, location) => HttpReply {
                status,
                location,
                body: Vec::new(),
            },
        })
    }

    fn download(
        &mut self,
        url: &str,
        headers: &[(String, String)],
        keep_last: usize,
    ) -> Result<Download, DownloadError> {
        self.fetched.push(Fetched {
            url: url.to_string(),
            headers: headers.to_vec(),
            keep_last,
        });
        self.downloads
            .pop()
            .unwrap_or_else(|| panic!("fake ran out of downloads at {url}"))
    }
}

fn env(name: &str) -> Option<String> {
    (name == "ACME_GITHUB_PAT").then(|| TOKEN.to_string())
}

fn run(config: &str, input: Value, fake: &mut Fake) -> Response {
    ops::run_with_env(
        Some(GATEWAY),
        Some(config),
        &input.to_string(),
        fake,
        Path::new("."),
        &env,
    )
}

fn data(response: &Response) -> Value {
    serde_json::from_str(&response.data).unwrap()
}

fn metadata(response: &Response, key: &str) -> Option<String> {
    response
        .metadata
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

/// A served log: its bytes as a `Download` the transport would return for them, all held.
fn served(bytes: &[u8]) -> Result<Download, DownloadError> {
    Ok(Download {
        status: 200,
        location: None,
        tail: bytes.to_vec(),
        bytes_total: bytes.len() as u64,
        newlines_total: bytes.iter().filter(|&&b| b == b'\n').count() as u64,
    })
}

fn served_status(status: u16, location: Option<&str>) -> Result<Download, DownloadError> {
    Ok(Download {
        status,
        location: location.map(str::to_string),
        tail: b"<Error><Code>AuthenticationFailed</Code><Detail>storage says sig=SIGNED</Detail></Error>"
            .to_vec(),
        bytes_total: 88,
        newlines_total: 0,
    })
}

/// No part of the signed URL but its origin reaches any part of `response`.
fn assert_no_signed_url(response: &Response) {
    let everything = format!(
        "{}\n{}\n{:?}",
        response.summary, response.data, response.metadata
    );
    for needle in [
        "SIGNED",
        "sig=",
        "se=2026",
        "/actions-results/",
        "job-logs.txt",
    ] {
        assert!(
            !everything.contains(needle),
            "the result names {needle}: {everything}"
        );
    }
}

fn redirect_to(location: &str) -> Scripted {
    Scripted::Redirect(302, Some(location.to_string()))
}

fn numbered(count: usize) -> Vec<u8> {
    (1..=count)
        .map(|n| format!("line {n}\n"))
        .collect::<String>()
        .into_bytes()
}

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

// ── run_list ─────────────────────────────────────────────────────────────────

fn workflow_run(id: u64, name: &str, status: &str, conclusion: Value) -> Value {
    json!({
        "id": id, "name": name, "workflow_id": 9000 + id, "event": "push",
        "status": status, "conclusion": conclusion, "head_sha": SHA, "head_branch": "feature-x",
        "run_attempt": 1, "html_url": format!("https://github.com/acme/widgets/actions/runs/{id}"),
        "url": format!("https://api.example.test/runs/{id}"),
        "created_at": "2026-12-17T10:00:00Z", "updated_at": "2026-12-17T10:05:00Z",
        "actor": {"login": "someone"}, "repository": {"full_name": "acme/widgets"},
        "jobs_url": "x", "logs_url": "y", "display_title": "t",
    })
}

#[test]
fn s1_run_list_returns_each_run_with_exactly_its_fields() {
    let mut fake = Fake::new(vec![Scripted::Json(
        200,
        json!({"total_count": 2, "workflow_runs": [
            workflow_run(12, "CI", "completed", json!("failure")),
            workflow_run(11, "Lint", "in_progress", Value::Null),
        ]}),
    )]);
    let response = run(C, json!({"op": "run_list", "head_sha": SHA}), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(fake.sent.len(), 1);
    assert_eq!(fake.sent[0].method, "GET");
    assert_eq!(
        fake.sent[0].path,
        format!("/repos/acme/widgets/actions/runs?head_sha={SHA}&per_page=100")
    );
    assert_eq!(fake.sent[0].headers, ops::standard_headers(None));
    let value = data(&response);
    assert_eq!(value["ok"], json!(true));
    assert_eq!(value["head_sha"], json!(SHA));
    assert_eq!(value["total_count"], json!(2));
    assert_eq!(
        value["runs"],
        json!([
            {"id": 12, "name": "CI", "workflow_id": 9012, "event": "push", "status": "completed",
             "conclusion": "failure", "head_sha": SHA, "head_branch": "feature-x",
             "run_attempt": 1, "url": "https://github.com/acme/widgets/actions/runs/12",
             "created_at": "2026-12-17T10:00:00Z", "updated_at": "2026-12-17T10:05:00Z"},
            {"id": 11, "name": "Lint", "workflow_id": 9011, "event": "push",
             "status": "in_progress", "conclusion": null, "head_sha": SHA,
             "head_branch": "feature-x", "run_attempt": 1,
             "url": "https://github.com/acme/widgets/actions/runs/11",
             "created_at": "2026-12-17T10:00:00Z", "updated_at": "2026-12-17T10:05:00Z"},
        ])
    );
    assert_eq!(value.as_object().unwrap().len(), 4);
    assert_eq!(metadata(&response, "state_effect").as_deref(), Some("read"));
    assert_eq!(
        metadata(&response, "resource_id").as_deref(),
        Some("github:acme/widgets:actions")
    );
}

#[test]
fn s2_a_missing_short_or_non_hex_head_sha_sends_nothing() {
    for input in [
        json!({"op": "run_list"}),
        json!({"op": "run_list", "head_sha": "0123abc"}),
        json!({"op": "run_list", "head_sha": "z".repeat(40)}),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(C, input.clone(), &mut fake);
        let value = data(&response);
        assert_eq!(value["error_kind"], json!("invalid_input"), "{input}");
        assert_eq!(response.status, OpStatus::Failed);
        assert!(
            value["message"].as_str().unwrap().contains("head_sha"),
            "{value}"
        );
        assert!(fake.sent.is_empty() && fake.fetched.is_empty());
    }
}

#[test]
fn run_list_without_a_workflow_runs_array_is_response_invalid() {
    let mut fake = Fake::new(vec![Scripted::Json(200, json!({"total_count": 0}))]);
    let response = run(C, json!({"op": "run_list", "head_sha": SHA}), &mut fake);
    assert_eq!(data(&response)["error_kind"], json!("response_invalid"));
}

// ── run_jobs ─────────────────────────────────────────────────────────────────

fn step(number: u64, name: &str, conclusion: Value) -> Value {
    json!({"number": number, "name": name, "status": "completed", "conclusion": conclusion,
           "started_at": "s", "completed_at": "c"})
}

#[test]
fn s3_run_jobs_lists_each_job_with_its_failed_steps() {
    let jobs = json!({"total_count": 3, "jobs": [
        {"id": 501, "run_id": 77, "name": "test", "status": "completed", "conclusion": "failure",
         "started_at": "2026-12-17T10:00:00Z", "completed_at": "2026-12-17T10:04:00Z",
         "html_url": "https://github.com/acme/widgets/actions/runs/77/job/501",
         "runner_name": "r", "labels": ["ubuntu-latest"],
         "steps": [step(1, "Set up job", json!("success")), step(2, "Build", json!("success")),
                   step(3, "Test", json!("failure")), step(4, "Upload", json!("skipped")),
                   step(5, "Slow", json!("timed_out")), step(6, "Later", json!("cancelled")),
                   step(7, "Pending", Value::Null)]},
        {"id": 502, "name": "lint", "status": "completed", "conclusion": "success",
         "started_at": "a", "completed_at": "b", "html_url": "u502",
         "steps": [step(1, "Lint", json!("success"))]},
        {"id": 503, "name": "docs", "status": "queued", "conclusion": null,
         "started_at": "a", "completed_at": null, "html_url": "u503"},
    ]});
    let mut fake = Fake::new(vec![Scripted::Json(200, jobs)]);
    let response = run(C, json!({"op": "run_jobs", "run_id": 77}), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(fake.sent.len(), 1);
    assert_eq!(fake.sent[0].method, "GET");
    assert_eq!(
        fake.sent[0].path,
        "/repos/acme/widgets/actions/runs/77/jobs?filter=latest&per_page=100"
    );
    let value = data(&response);
    assert_eq!(value["run_id"], json!(77));
    assert_eq!(value["total_count"], json!(3));
    assert_eq!(
        value["jobs"],
        json!([
            {"id": 501, "name": "test", "status": "completed", "conclusion": "failure",
             "started_at": "2026-12-17T10:00:00Z", "completed_at": "2026-12-17T10:04:00Z",
             "url": "https://github.com/acme/widgets/actions/runs/77/job/501",
             "failed_steps": [
                {"number": 3, "name": "Test", "conclusion": "failure"},
                {"number": 5, "name": "Slow", "conclusion": "timed_out"},
                {"number": 6, "name": "Later", "conclusion": "cancelled"},
             ]},
            {"id": 502, "name": "lint", "status": "completed", "conclusion": "success",
             "started_at": "a", "completed_at": "b", "url": "u502", "failed_steps": []},
            {"id": 503, "name": "docs", "status": "queued", "conclusion": null,
             "started_at": "a", "completed_at": null, "url": "u503", "failed_steps": []},
        ])
    );
    assert!(
        response.summary.contains("test (501)"),
        "{}",
        response.summary
    );
    assert_eq!(metadata(&response, "state_effect").as_deref(), Some("read"));
}

// ── job_log ──────────────────────────────────────────────────────────────────

fn job_log(tail_lines: Option<usize>) -> Value {
    match tail_lines {
        Some(n) => json!({"op": "job_log", "job_id": 555, "tail_lines": n}),
        None => json!({"op": "job_log", "job_id": 555}),
    }
}

#[test]
fn s4_job_log_follows_the_redirect_with_only_a_user_agent() {
    let log = b"one\ntwo\nthree\n";
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(log)]);
    let response = run(C, job_log(None), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(fake.sent.len(), 1);
    assert_eq!(fake.sent[0].direct_to, None);
    assert_eq!(fake.sent[0].method, "GET");
    assert_eq!(
        fake.sent[0].path,
        "/repos/acme/widgets/actions/jobs/555/logs"
    );
    assert_eq!(fake.sent[0].headers, ops::standard_headers(None));
    assert_eq!(fake.fetched.len(), 1);
    assert_eq!(fake.fetched[0].url, LOCATION);
    assert_eq!(
        fake.fetched[0].headers,
        vec![("user-agent".to_string(), "tool-github".to_string())]
    );
    assert_eq!(fake.fetched[0].keep_last, LOG_DOWNLOAD_WINDOW_BYTES);
    assert_eq!(
        data(&response),
        json!({"ok": true, "job_id": 555, "log": "one\ntwo\nthree", "truncated": false,
               "lines_total": 3, "lines_returned": 3, "bytes_total": 14,
               "log_host": LOG_HOST})
    );
    assert_no_signed_url(&response);
    assert_eq!(metadata(&response, "state_effect").as_deref(), Some("read"));
}

#[test]
fn s4_on_the_direct_route_the_download_still_carries_no_token() {
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(b"ok\n")]);
    let response = run(DIRECT, job_log(None), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(
        fake.sent[0].direct_to.as_deref(),
        Some("http://127.0.0.1:2")
    );
    assert!(fake.sent[0]
        .headers
        .iter()
        .any(|(name, value)| name == "authorization" && value.contains(TOKEN)));
    assert_eq!(
        fake.fetched[0].headers,
        vec![("user-agent".to_string(), "tool-github".to_string())]
    );
    assert_eq!(data(&response)["log_host"], json!(LOG_HOST));
    assert_no_signed_url(&response);
}

#[test]
fn the_direct_route_redacts_its_token_from_a_log_that_prints_it() {
    let log = format!("echo {TOKEN}\n");
    let mut fake =
        Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(log.as_bytes())]);
    let response = run(DIRECT, job_log(None), &mut fake);
    assert!(!response.data.contains(TOKEN), "{}", response.data);
    assert_eq!(data(&response)["log"], json!("echo [redacted]"));
}

#[test]
fn a_non_default_port_is_part_of_the_log_host() {
    let mut fake = Fake::new(vec![redirect_to(
        "https://Results.Example.Test:8443/blob?sig=SIGNED",
    )])
    .with_downloads(vec![served(b"x\n")]);
    let response = run(C, job_log(None), &mut fake);
    assert_eq!(
        data(&response)["log_host"],
        json!("https://results.example.test:8443")
    );
    let mut fake = Fake::new(vec![redirect_to(
        "https://results.example.test:443/b?sig=SIGNED",
    )])
    .with_downloads(vec![served(b"x\n")]);
    let response = run(C, job_log(None), &mut fake);
    assert_eq!(data(&response)["log_host"], json!(LOG_HOST));
}

#[test]
fn s5_a_long_log_is_cut_to_its_last_lines_after_a_marker() {
    let log = numbered(2000);
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(&log)]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    let text = value["log"].as_str().unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    assert_eq!(
        lines[0],
        "[tool-github: 1500 lines cut, showing the last 500 of 2000 lines]"
    );
    let expected: Vec<String> = (1501..=2000).map(|n| format!("line {n}")).collect();
    assert_eq!(lines[1..], expected[..]);
    assert_eq!(value["truncated"], json!(true));
    assert_eq!(value["lines_total"], json!(2000));
    assert_eq!(value["lines_returned"], json!(500));
    assert!(response.summary.contains("cut"), "{}", response.summary);

    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(&log)]);
    let response = run(C, job_log(Some(50)), &mut fake);
    let value = data(&response);
    let lines: Vec<&str> = value["log"].as_str().unwrap().split('\n').collect();
    assert_eq!(
        lines[0],
        "[tool-github: 1950 lines cut, showing the last 50 of 2000 lines]"
    );
    let expected: Vec<String> = (1951..=2000).map(|n| format!("line {n}")).collect();
    assert_eq!(lines[1..], expected[..]);
    assert_eq!(value["lines_returned"], json!(50));
}

#[test]
fn s5_the_byte_cap_keeps_the_last_consecutive_lines() {
    let line = |n: usize| format!("{n:0>199}");
    let log: Vec<u8> = (1..=600)
        .map(|n| format!("{}\n", line(n)))
        .collect::<String>()
        .into_bytes();
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(&log)]);
    let response = run(C, job_log(Some(600)), &mut fake);
    let value = data(&response);
    let text = value["log"].as_str().unwrap();
    assert!(text.len() <= 65536, "{}", text.len());
    let lines: Vec<&str> = text.split('\n').collect();
    assert!(lines[0].starts_with("[tool-github: "), "{}", lines[0]);
    let first: usize = lines[1].parse().unwrap();
    let expected: Vec<String> = (first..=600).map(line).collect();
    assert_eq!(lines[1..], expected[..]);
    assert_eq!(value["lines_returned"], json!(600 - first + 1));
    assert_eq!(value["truncated"], json!(true));
}

#[test]
fn s5_one_line_over_the_cap_keeps_its_end_on_a_character_boundary() {
    let line: String = "ab€".repeat(20_000);
    assert!(line.len() >= 100_000);
    let mut fake =
        Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(line.as_bytes())]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    let text = value["log"].as_str().unwrap();
    assert!(text.len() <= 65536, "{}", text.len());
    let (marker, kept) = text.split_once('\n').unwrap();
    assert!(marker.starts_with("[tool-github: "), "{marker}");
    assert!(line.ends_with(kept));
    assert!(kept.len() > 65000, "{}", kept.len());
    assert_eq!(value["lines_total"], json!(1));
    assert_eq!(value["truncated"], json!(true));
}

#[test]
fn s6_colour_codes_a_bom_crlf_and_bad_bytes_do_not_stop_the_log() {
    let mut log = b"\xef\xbb\xbf\x1b[31merror\x1b[0m: boom\r\n\x1b]0;title\x07after".to_vec();
    log.extend_from_slice(b" title\r\nbad \xff byte\r\n");
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served(&log)]);
    let response = run(C, job_log(None), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    let value = data(&response);
    let text = value["log"].as_str().unwrap();
    assert!(text.contains("error: boom"), "{text:?}");
    assert!(!text.contains('\u{1b}') && !text.contains('\u{feff}') && !text.contains('\r'));
    assert_eq!(text, "error: boom\nafter title\nbad \u{fffd} byte");
    assert_eq!(value["lines_total"], json!(3));
}

#[test]
fn s7_a_denied_log_host_names_the_origin_and_both_lists() {
    let mut fake =
        Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![Err(DownloadError::Denied)]);
    let response = run(C, job_log(None), &mut fake);
    assert_eq!(response.status, OpStatus::Error);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("log_host_not_allowed"));
    assert_eq!(value["log_host"], json!(LOG_HOST));
    let message = value["message"].as_str().unwrap();
    assert!(message.contains(LOG_HOST), "{message}");
    assert!(
        message.contains("tool-github entry's capabilities.network.allow"),
        "{message}"
    );
    assert!(
        message.contains("the capsule's capabilities.network.allow"),
        "{message}"
    );
    assert_no_signed_url(&response);
    assert!(value.get("request").is_none());
}

#[test]
fn s8_a_storage_refusal_is_upstream_error_without_its_body() {
    let mut fake =
        Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served_status(403, None)]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_error"));
    assert_eq!(value["http_status"], json!(403));
    assert_eq!(value["log_host"], json!(LOG_HOST));
    assert!(value.get("request").is_none(), "{value}");
    assert!(!response.data.contains("AuthenticationFailed"), "{value}");
    assert_no_signed_url(&response);
}

#[test]
fn s8_a_second_redirect_is_never_followed() {
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![served_status(
        302,
        Some("https://elsewhere.example.test/next?sig=SIGNED"),
    )]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_error"));
    assert_eq!(value["http_status"], json!(302));
    assert!(
        value["message"]
            .as_str()
            .unwrap()
            .contains("follows one redirect only"),
        "{value}"
    );
    assert_eq!(fake.fetched.len(), 1);
    assert!(!response.data.contains("elsewhere"), "{value}");
    assert_no_signed_url(&response);
}

#[test]
fn s8_a_failed_download_is_transport_error_naming_only_the_origin() {
    let mut fake = Fake::new(vec![redirect_to(LOCATION)]).with_downloads(vec![Err(
        DownloadError::Failed(format!("connection reset fetching '{LOCATION}'")),
    )]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("transport_error"));
    assert_eq!(value["log_host"], json!(LOG_HOST));
    assert!(
        value["message"].as_str().unwrap().contains(LOG_HOST),
        "{value}"
    );
    assert_no_signed_url(&response);
}

#[test]
fn s9_a_missing_or_expired_log_is_not_found_with_no_download() {
    let mut fake = Fake::new(vec![Scripted::Json(404, json!({"message": "Not Found"}))]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("not_found"));
    assert_eq!(value["http_status"], json!(404));
    assert_eq!(value["request"]["method"], json!("GET"));
    assert_eq!(
        value["request"]["path"],
        json!("/repos/acme/widgets/actions/jobs/555/logs")
    );
    assert_eq!(value["request"]["status"], json!(404));
    assert!(fake.fetched.is_empty());

    let mut fake = Fake::new(vec![Scripted::Json(410, json!({"message": "Gone"}))]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("not_found"));
    assert_eq!(value["http_status"], json!(410));
    assert!(
        value["message"]
            .as_str()
            .unwrap()
            .contains("expired or was deleted"),
        "{value}"
    );
    assert_eq!(value["request"]["status"], json!(410));
    assert_eq!(value["request"]["github_message"], json!("Gone"));
    assert!(fake.fetched.is_empty());
}

#[test]
fn a_forbidden_log_request_is_upstream_forbidden_with_its_record() {
    let mut fake = Fake::new(vec![Scripted::Json(
        403,
        json!({"message": "Resource not accessible by personal access token"}),
    )]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_forbidden"));
    assert_eq!(value["request"]["status"], json!(403));
    assert!(fake.fetched.is_empty());
}

#[test]
fn s10_an_unfollowable_location_is_response_invalid_with_no_download() {
    for (location, may_name) in [
        (None, None),
        (Some("/actions-results/x/job-logs.txt?sig=SIGNED"), None),
        (Some("actions-results/x/job-logs.txt?sig=SIGNED"), None),
        (
            Some("http://results.example.test/x/job-logs.txt?sig=SIGNED"),
            Some("http://results.example.test"),
        ),
        (
            Some("https://user:pw@results.example.test/x/job-logs.txt?sig=SIGNED"),
            Some("https://results.example.test"),
        ),
        (
            Some("ftp://results.example.test/x/job-logs.txt?sig=SIGNED"),
            Some("\"ftp\""),
        ),
        (Some("https:///x/job-logs.txt?sig=SIGNED"), None),
        // Junk after an IPv6 bracket would be dialled as part of the host.
        (Some("http://[::1]evil.example.test/x?sig=SIGNED"), None),
        (Some("https://results.example.test:+443/x?sig=SIGNED"), None),
        (Some("http://127.0.0.1?sig=SIGNED"), None),
        (Some("http://127.0.0.1#@results.example.test/x"), None),
        (
            Some("https://results.example.test:99999/x?sig=SIGNED"),
            None,
        ),
    ] {
        let mut fake = Fake::new(vec![Scripted::Redirect(302, location.map(str::to_string))]);
        let response = run(C, job_log(None), &mut fake);
        let value = data(&response);
        assert_eq!(
            value["error_kind"],
            json!("response_invalid"),
            "{location:?}"
        );
        assert!(fake.fetched.is_empty(), "{location:?}");
        assert_no_signed_url(&response);
        assert!(!response.data.contains("user:pw"), "{value}");
        if let Some(name) = may_name {
            assert!(
                response.summary.contains(name),
                "{location:?}: {}",
                response.summary
            );
        }
    }
}

#[test]
fn s10_loopback_http_locations_are_followed() {
    for (location, origin) in [
        (
            "http://127.0.0.1:4567/blob/job-logs.txt?sig=SIGNED",
            "http://127.0.0.1:4567",
        ),
        (
            "http://localhost:4567/blob/job-logs.txt?sig=SIGNED",
            "http://localhost:4567",
        ),
        (
            "http://[::1]:4567/blob/job-logs.txt?sig=SIGNED",
            "http://[::1]:4567",
        ),
    ] {
        let mut fake = Fake::new(vec![redirect_to(location)]).with_downloads(vec![served(b"ok\n")]);
        let response = run(C, job_log(None), &mut fake);
        assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
        assert_eq!(fake.fetched[0].url, location);
        assert_eq!(data(&response)["log_host"], json!(origin));
        assert_no_signed_url(&response);
    }
}

#[test]
fn s11_a_log_in_the_gateway_reply_is_used_as_it_is() {
    let mut body = b"\x1b[32mok\x1b[0m {not json\r\n".to_vec();
    body.extend_from_slice(&numbered(600));
    let mut fake = Fake::new(vec![Scripted::Raw(200, body.clone())]);
    let response = run(C, job_log(None), &mut fake);
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert!(fake.fetched.is_empty());
    let value = data(&response);
    assert_eq!(value["log_host"], Value::Null);
    assert_eq!(value["lines_total"], json!(601));
    assert_eq!(value["lines_returned"], json!(500));
    assert_eq!(value["bytes_total"], json!(body.len()));
    assert_eq!(value["truncated"], json!(true));
    assert!(value["log"]
        .as_str()
        .unwrap()
        .ends_with("line 599\nline 600"));

    let mut fake = Fake::new(vec![Scripted::Raw(
        200,
        b"\x1b[1mshort\x1b[0m\r\n".to_vec(),
    )]);
    let response = run(C, job_log(None), &mut fake);
    let value = data(&response);
    assert_eq!(value["log"], json!("short"));
    assert_eq!(value["truncated"], json!(false));
}

// ── run_rerun_failed ─────────────────────────────────────────────────────────

#[test]
fn s12_rerun_without_allow_rerun_sends_nothing() {
    for config in [
        C,
        r#"{"config_version":1,"repo":"acme/widgets","allow_rerun":false}"#,
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(
            config,
            json!({"op": "run_rerun_failed", "run_id": 77}),
            &mut fake,
        );
        let value = data(&response);
        assert_eq!(value["error_kind"], json!("operation_not_allowed"));
        assert!(
            value["message"]
                .as_str()
                .unwrap()
                .contains("allow_rerun: true"),
            "{value}"
        );
        assert!(fake.sent.is_empty() && fake.fetched.is_empty());
    }
}

#[test]
fn s13_rerun_is_one_post_of_an_empty_object() {
    let mut fake = Fake::new(vec![Scripted::Json(201, json!({}))]);
    let response = run(
        R,
        json!({"op": "run_rerun_failed", "run_id": 77}),
        &mut fake,
    );
    assert_eq!(response.status, OpStatus::Passed, "{}", response.data);
    assert_eq!(fake.sent.len(), 1);
    assert_eq!(fake.sent[0].method, "POST");
    assert_eq!(
        fake.sent[0].path,
        "/repos/acme/widgets/actions/runs/77/rerun-failed-jobs"
    );
    assert_eq!(fake.sent[0].body, Some(json!({})));
    assert_eq!(fake.sent[0].headers, ops::standard_headers(Some(2)));
    assert!(fake.sent[0]
        .headers
        .contains(&("content-length".to_string(), "2".to_string())));
    assert_eq!(
        data(&response),
        json!({"ok": true, "run_id": 77, "rerun_requested": true})
    );
    assert_eq!(
        metadata(&response, "state_effect").as_deref(),
        Some("mutate")
    );
}

#[test]
fn s14_a_refused_rerun_carries_its_record() {
    let mut fake = Fake::new(vec![Scripted::Json(
        403,
        json!({"message": "This workflow is already running"}),
    )]);
    let response = run(
        R,
        json!({"op": "run_rerun_failed", "run_id": 77}),
        &mut fake,
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("upstream_forbidden"));
    assert_eq!(value["http_status"], json!(403));
    assert_eq!(value["request"]["method"], json!("POST"));
    assert_eq!(value["request"]["body"], json!("{}"));
    assert_eq!(value["request"]["body_bytes"], json!(2));
    assert_eq!(
        value["request"]["github_message"],
        json!("This workflow is already running")
    );
}

// ── refusals decided before anything is sent ─────────────────────────────────

#[test]
fn s15_bad_ids_are_refused_naming_the_field_with_nothing_sent() {
    for (input, field) in [
        (json!({"op": "run_jobs", "run_id": -1}), "run_id"),
        (json!({"op": "run_jobs", "run_id": "77"}), "run_id"),
        (json!({"op": "run_jobs"}), "run_id"),
        (json!({"op": "run_rerun_failed", "run_id": 0}), "run_id"),
        (json!({"op": "job_log", "job_id": "555"}), "job_id"),
        (json!({"op": "job_log"}), "job_id"),
        (
            json!({"op": "job_log", "job_id": 1, "tail_lines": 5001}),
            "tail_lines",
        ),
    ] {
        let mut fake = Fake::new(vec![]);
        let response = run(R, input.clone(), &mut fake);
        let value = data(&response);
        assert_eq!(value["error_kind"], json!("invalid_input"), "{input}");
        assert!(
            value["message"].as_str().unwrap().contains(field),
            "{input}: {value}"
        );
        assert!(fake.sent.is_empty() && fake.fetched.is_empty());
    }
}

#[test]
fn s15_the_unknown_op_message_lists_all_eleven_ops() {
    let mut fake = Fake::new(vec![]);
    let response = run(C, json!({"op": "workflow_dispatch"}), &mut fake);
    let message = data(&response)["message"].as_str().unwrap().to_string();
    for op in [
        "push",
        "fetch",
        "pr_create",
        "pr_view",
        "pr_list",
        "pr_merge",
        "pr_edit",
        "run_list",
        "run_jobs",
        "job_log",
        "run_rerun_failed",
    ] {
        assert!(message.contains(op), "{message}");
    }
}

#[test]
fn every_config_refusal_sends_and_downloads_nothing() {
    let cases = [
        (
            Some(r#"{"config_version":1,"repo":"acme/widgets","allow_rerun":"yes"}"#),
            Some(GATEWAY),
            json!({"op": "job_log", "job_id": 1}),
            "config_invalid",
        ),
        (
            Some(C),
            Some(GATEWAY),
            json!({"op": "job_log", "job_id": 1, "repo": "globex/x"}),
            "repo_not_allowed",
        ),
        (
            Some(C),
            None,
            json!({"op": "job_log", "job_id": 1}),
            "gateway_missing",
        ),
        (
            Some(
                r#"{"config_version":1,"repo":"acme/widgets","owners":{"acme":"UNSET_PAT"},"api_url":"http://127.0.0.1:2"}"#,
            ),
            Some(GATEWAY),
            json!({"op": "run_list", "head_sha": SHA}),
            "credential_missing",
        ),
    ];
    for (config, gateway, input, kind) in cases {
        let mut fake = Fake::new(vec![]);
        let response = ops::run_with_env(
            gateway,
            config,
            &input.to_string(),
            &mut fake,
            Path::new("."),
            &env,
        );
        assert_eq!(data(&response)["error_kind"], json!(kind), "{input}");
        assert!(fake.sent.is_empty() && fake.fetched.is_empty(), "{kind}");
    }
}

#[test]
fn a_transport_that_cannot_download_fails_the_log_as_a_transport_error() {
    /// A gateway-only transport with the default `download`.
    struct GatewayOnly;
    impl Transport for GatewayOnly {
        fn request(
            &mut self,
            _method: &str,
            _path: &str,
            _headers: &[(String, String)],
            _body: Option<&Value>,
        ) -> Result<HttpReply, String> {
            Ok(HttpReply {
                status: 302,
                location: Some(LOCATION.to_string()),
                body: Vec::new(),
            })
        }
    }
    let response = ops::run(
        Some(GATEWAY),
        Some(C),
        &job_log(None).to_string(),
        &mut GatewayOnly,
        Path::new("."),
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("transport_error"));
    assert!(
        value["message"]
            .as_str()
            .unwrap()
            .contains("does not follow log redirects"),
        "{value}"
    );
    assert_no_signed_url(&response);
}
