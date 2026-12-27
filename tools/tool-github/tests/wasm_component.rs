//! Host-target integration test for the compiled `tool-github` **wasm32-wasip2
//! component**, run through Wasmtime with `wasi:http` linked.
//!
//! Two things can only be proved here, not by the host unit/scenario tests against `ops::run`
//! directly: the component's `wasi:http` transport really does address only
//! `MURMUR_GATEWAY_ENDPOINT`, carrying the standard headers and no credential header of its
//! own making; and the gateway address is read out of the guest environment, its absence
//! failing closed with nothing sent.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::{DirPerms, FilePerms, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};
use wasmtime_wasi_http::p2::{WasiHttpCtxView, WasiHttpView};
use wasmtime_wasi_http::WasiHttpCtx;

mod bindings {
    wasmtime::component::bindgen!({
        world: "tool",
        path: "../../wit/guest",
    });
}
use bindings::exports::murmur::tool::run::{Status, ToolInput, ToolResult};
use bindings::Tool;

struct HostState {
    table: ResourceTable,
    wasi: WasiCtx,
    http: WasiHttpCtx,
    hooks: Hooks,
}

/// Where the host refuses a request to one port with `ErrorCode::HttpRequestDenied`, as murmur
/// refuses a host outside the entry's `capabilities.network.allow`.
#[derive(Clone, Copy)]
enum Deny {
    /// `outgoing-handler.handle` itself returns the error.
    AtHandle(u16),
    /// The response future resolves to the error.
    InFuture(u16),
}

/// The default `wasi:http` behaviour, except a refusal [`Deny`] names.
#[derive(Default)]
struct Hooks {
    deny: Option<Deny>,
}

impl wasmtime_wasi_http::p2::WasiHttpHooks for Hooks {
    fn send_request(
        &mut self,
        request: http::Request<wasmtime_wasi_http::p2::body::HyperOutgoingBody>,
        config: wasmtime_wasi_http::p2::types::OutgoingRequestConfig,
    ) -> wasmtime_wasi_http::p2::HttpResult<wasmtime_wasi_http::p2::types::HostFutureIncomingResponse>
    {
        use wasmtime_wasi_http::p2::bindings::http::types::ErrorCode;
        use wasmtime_wasi_http::p2::types::HostFutureIncomingResponse;
        let port = request.uri().port_u16();
        match self.deny {
            Some(Deny::AtHandle(denied)) if port == Some(denied) => {
                Err(ErrorCode::HttpRequestDenied.into())
            }
            Some(Deny::InFuture(denied)) if port == Some(denied) => Ok(
                HostFutureIncomingResponse::ready(Ok(Err(ErrorCode::HttpRequestDenied))),
            ),
            _ => Ok(wasmtime_wasi_http::p2::default_send_request(
                request, config,
            )),
        }
    }
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl WasiHttpView for HostState {
    fn http(&mut self) -> WasiHttpCtxView<'_> {
        WasiHttpCtxView {
            ctx: &mut self.http,
            table: &mut self.table,
            hooks: &mut self.hooks,
        }
    }
}

static BUILD: Once = Once::new();

/// Path to the compiled component, building it if absent. `cargo test --workspace` (CI)
/// runs before the separate wasm build step, so the test cannot assume the artifact
/// already exists.
///
/// `TOOL_GITHUB_COMPONENT` names a prebuilt component to run instead, unbuilt: the timing
/// tests below compare an earlier release's component with this one that way.
fn component_path() -> PathBuf {
    if let Some(path) = std::env::var_os("TOOL_GITHUB_COMPONENT") {
        return PathBuf::from(path);
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../target"));
    let wasm = target.join("wasm32-wasip2/release/tool_github.wasm");

    BUILD.call_once(|| {
        let status = Command::new(env!("CARGO"))
            .args([
                "build",
                "-p",
                "tool-github",
                "--target",
                "wasm32-wasip2",
                "--release",
            ])
            .current_dir(manifest.join("../.."))
            .status()
            .expect("failed to spawn `cargo build` for the wasm component");
        assert!(status.success(), "cargo build of the wasm component failed");
    });

    assert!(
        wasm.exists(),
        "compiled component not found at {}",
        wasm.display()
    );
    wasm
}

fn run_component(gateway: Option<&str>, config: Option<&str>, data: &str) -> ToolResult {
    let workdir = tempfile::tempdir().unwrap();
    run_component_in_dir(workdir.path(), gateway, config, data)
}

/// Like [`run_component`], but preopens `dir` itself as the guest's `.` rather than a fresh
/// empty tempdir — so `push` reading a real repository's objects (loose and packed alike) goes
/// through actual WASI filesystem calls inside the compiled `wasm32-wasip2` component, not just
/// a host-native `cargo test`.
fn run_component_in_dir(
    dir: &Path,
    gateway: Option<&str>,
    config: Option<&str>,
    data: &str,
) -> ToolResult {
    run_component_with_env(dir, gateway, config, data, &[])
}

/// [`run_component_in_dir`] with `extra_env` added to the guest environment.
fn run_component_with_env(
    dir: &Path,
    gateway: Option<&str>,
    config: Option<&str>,
    data: &str,
    extra_env: &[(&str, &str)],
) -> ToolResult {
    run_component_hooked(dir, gateway, config, data, extra_env, Hooks::default()).0
}

/// [`run_component_with_env`], with how long the guest's `run` call took: compiling and
/// instantiating the component is not counted.
fn run_component_timed(
    dir: &Path,
    gateway: Option<&str>,
    config: Option<&str>,
    data: &str,
    extra_env: &[(&str, &str)],
) -> (ToolResult, Duration) {
    run_component_hooked(dir, gateway, config, data, extra_env, Hooks::default())
}

/// [`run_component_timed`] with the host's `wasi:http` behaviour set by `hooks`.
fn run_component_hooked(
    dir: &Path,
    gateway: Option<&str>,
    config: Option<&str>,
    data: &str,
    extra_env: &[(&str, &str)],
    hooks: Hooks,
) -> (ToolResult, Duration) {
    let mut engine_config = Config::new();
    engine_config.wasm_component_model(true);
    let engine = Engine::new(&engine_config).expect("engine");
    let component = Component::from_file(&engine, component_path()).expect("load component");

    let mut linker: Linker<HostState> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker).expect("add wasi to linker");
    wasmtime_wasi_http::p2::add_only_http_to_linker_sync(&mut linker).expect("add wasi:http");

    let mut builder = WasiCtxBuilder::new();
    builder
        .preopened_dir(dir, ".", DirPerms::all(), FilePerms::all())
        .expect("preopen");
    if let Some(gateway) = gateway {
        builder.env(tool_github::GATEWAY_ENDPOINT_ENV, gateway);
    }
    if let Some(config) = config {
        builder.env(tool_github::ARTIFACT_CONFIG_ENV, config);
    }
    for (name, value) in extra_env {
        builder.env(name, value);
    }
    let mut store = Store::new(
        &engine,
        HostState {
            table: ResourceTable::new(),
            wasi: builder.build(),
            http: WasiHttpCtx::new(),
            hooks,
        },
    );
    let tool = Tool::instantiate(&mut store, &component, &linker).expect("instantiate");
    let input = ToolInput {
        data: Some(data.to_string()),
        log_path: None,
    };
    let started = Instant::now();
    let result = tool
        .murmur_tool_run()
        .call_run(&mut store, &input)
        .expect("call run");
    let elapsed = started.elapsed();
    assert!(
        result.attachments.is_empty(),
        "this tool attaches no image, so ToolResult.attachments is empty"
    );
    (result, elapsed)
}

/// [`run_component_in_dir`] on a spawned thread, failing once `deadline` passes: a guest that
/// writes a body over the host's two 1 MiB body chunks before dispatching the request never
/// returns, because nothing drains the body until the request is handed to the host.
fn run_component_within(
    dir: PathBuf,
    gateway: Option<String>,
    config: Option<String>,
    data: String,
    deadline: Duration,
) -> ToolResult {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = run_component_in_dir(&dir, gateway.as_deref(), config.as_deref(), &data);
        let _ = sender.send(result);
    });
    match receiver.recv_timeout(deadline) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!(
            "the component was still running after {deadline:?}: the request body never left \
             the guest"
        ),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            panic!("the component thread panicked; see its message above")
        }
    }
}

#[derive(Debug, Clone)]
struct Recorded {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Value,
}

struct FakeGithub {
    endpoint: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeGithub {
    fn start(status_line: &'static str, body: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                if let Some(request) = read_request(&mut stream) {
                    recorded.lock().unwrap().push(request);
                }
                let response = format!(
                    "{status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self { endpoint, requests }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Recorded> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(i) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    // A request whose body has no `content-length`, such as a `DELETE` with nothing in it,
    // arrives chunked.
    let chunked = headers
        .iter()
        .any(|(name, value)| name == "transfer-encoding" && value == "chunked");
    let mut body = buffer[header_end + 4..].to_vec();
    while if chunked {
        !body.ends_with(b"0\r\n\r\n")
    } else {
        body.len() < length
    } {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    if chunked {
        body = dechunk(&body)?;
    }
    Some(Recorded {
        request_line,
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

/// The bytes a `transfer-encoding: chunked` body carries; `None` when it is cut short.
fn dechunk(mut framed: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line_end = framed.windows(2).position(|w| w == b"\r\n")?;
        let size = std::str::from_utf8(&framed[..line_end]).ok()?;
        let size = usize::from_str_radix(size, 16).ok()?;
        if size == 0 {
            return Some(body);
        }
        let data = framed.get(line_end + 2..)?;
        body.extend_from_slice(data.get(..size)?);
        framed = data.get(size + 2..)?;
    }
}

const CONFIG: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;

#[test]
fn pr_view_is_one_get_carrying_the_standard_headers_and_no_credential() {
    let pr = json!({
        "number": 1, "state": "open", "mergeable": true, "title": "t", "body": "b",
        "user": {"login": "someone"},
        "head": {"sha": "a".repeat(40), "ref": "feature-x"},
        "base": {"ref": "main"},
    });
    // pr_view issues six GETs; the fake answers every request the same way, which is enough
    // for the header/credential assertions below (the PR body does not parse as any optional
    // part's shape, so those parts come back empty — irrelevant here).
    let fake = FakeGithub::start("HTTP/1.1 200 OK", pr.to_string());
    let result = run_component(
        Some(&fake.endpoint),
        Some(CONFIG),
        r#"{"op":"pr_view","number":1}"#,
    );

    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    let requests = fake.requests();
    assert!(
        requests[0]
            .request_line
            .starts_with("GET /repos/acme/widgets/pulls/1 "),
        "{}",
        requests[0].request_line
    );
    let names: Vec<&str> = requests[0]
        .headers
        .iter()
        .map(|(n, _)| n.as_str())
        .collect();
    assert!(names.contains(&"user-agent"), "{names:?}");
    let user_agent = requests[0]
        .headers
        .iter()
        .find(|(n, _)| n == "user-agent")
        .map(|(_, v)| v.as_str());
    assert_eq!(user_agent, Some("tool-github"));
    assert!(names.contains(&"accept"), "{names:?}");
    assert!(names.contains(&"x-github-api-version"), "{names:?}");
    for forbidden in ["authorization", "x-api-key"] {
        assert!(
            !names.contains(&forbidden),
            "the tool must send no {forbidden} header: {names:?}"
        );
    }
}

#[test]
fn pr_view_without_checks_read_passes_with_checks_null_and_a_missing_entry() {
    let sha = "a".repeat(40);
    let pr = json!({
        "number": 1, "state": "open", "mergeable": true, "mergeable_state": "unstable",
        "draft": false, "title": "Add feature", "body": "does the thing",
        "html_url": "https://github.com/acme/widgets/pull/1",
        "head": {"sha": sha, "ref": "feature-x"},
        "base": {"ref": "main"},
    });
    let forbidden = json!({"message": "Resource not accessible by personal access token"});
    let fake = ScriptedGithub::start(vec![
        ("HTTP/1.1 200 OK", pr),
        ("HTTP/1.1 200 OK", json!([])),
        ("HTTP/1.1 403 Forbidden", forbidden.clone()),
        ("HTTP/1.1 403 Forbidden", forbidden),
        ("HTTP/1.1 200 OK", json!([])),
        ("HTTP/1.1 200 OK", json!([])),
    ]);
    let result = run_component(
        Some(&fake.endpoint),
        Some(CONFIG),
        r#"{"op":"pr_view","number":1}"#,
    );

    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    assert_eq!(
        result.summary.as_deref(),
        Some(
            "PR #1 is open; missing checks (HTTP 403, needs Checks: read), \
             checks (HTTP 403, needs Commit statuses: read)"
        )
    );
    let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
    assert_eq!(data["ok"], json!(true));
    assert_eq!(data["head_sha"], json!(sha));
    assert_eq!(data["mergeable_state"], json!("unstable"));
    assert_eq!(data["reviews"], json!([]));
    assert_eq!(data["checks"], Value::Null);
    assert_eq!(data["missing"][0]["field"], json!("checks"));
    assert_eq!(data["missing"][0]["http_status"], json!(403));
    assert_eq!(
        data["missing"][0]["error_kind"],
        json!("upstream_forbidden")
    );
    assert_eq!(data["missing"][0]["needs"], json!("Checks: read"));
    assert_eq!(data["missing"][1]["needs"], json!("Commit statuses: read"));
    assert_eq!(data["comments"], json!([]));
    assert_eq!(data["unverified_commits"], json!(0));

    let requests = fake.requests();
    let lines: Vec<&str> = requests.iter().map(|r| r.request_line.as_str()).collect();
    let expected = pr_view_paths(&sha);
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for (line, path) in lines.iter().zip(&expected) {
        assert!(line.starts_with(&format!("GET {path} ")), "{line}");
    }
    for request in &requests {
        assert!(
            request
                .headers
                .iter()
                .all(|(name, _)| name != "authorization"),
            "{}",
            request.request_line
        );
    }
}

/// The six paths `pr_view` of PR 1 sends, in order, when every list fits on one page.
fn pr_view_paths(sha: &str) -> Vec<String> {
    vec![
        "/repos/acme/widgets/pulls/1".to_string(),
        "/repos/acme/widgets/pulls/1/reviews".to_string(),
        format!("/repos/acme/widgets/commits/{sha}/check-runs"),
        format!("/repos/acme/widgets/commits/{sha}/status?per_page=100"),
        "/repos/acme/widgets/issues/1/comments?per_page=100&page=1".to_string(),
        "/repos/acme/widgets/pulls/1/commits?per_page=100&page=1".to_string(),
    ]
}

#[test]
fn the_wasm_component_reads_a_merged_pr_without_commit_status_access() {
    let sha = "a".repeat(40);
    let merged_at = "2026-12-01T10:00:00Z";
    let pr = json!({
        "number": 1, "state": "closed", "mergeable": null, "merged_at": merged_at,
        "draft": false, "title": "Add feature", "body": "does the thing",
        "html_url": "https://github.com/acme/widgets/pull/1",
        "head": {"sha": sha, "ref": "feature-x"},
        "base": {"ref": "main"},
    });
    let fake = ScriptedGithub::start(vec![
        ("HTTP/1.1 200 OK", pr),
        ("HTTP/1.1 200 OK", json!([])),
        (
            "HTTP/1.1 200 OK",
            json!({"check_runs": [{"name": "ci", "status": "completed", "conclusion": "success"}]}),
        ),
        (
            "HTTP/1.1 403 Forbidden",
            json!({"message": "Resource not accessible by personal access token"}),
        ),
        (
            "HTTP/1.1 200 OK",
            json!([{"user": {"login": "ada"}, "body": "Superseded by #2",
                    "created_at": "2026-12-01T09:00:00Z"}]),
        ),
        (
            "HTTP/1.1 200 OK",
            json!([{"commit": {"verification": {"verified": false}}}]),
        ),
    ]);
    let result = run_component(
        Some(&fake.endpoint),
        Some(CONFIG),
        r#"{"op":"pr_view","number":1}"#,
    );

    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    assert_eq!(
        result.summary.as_deref(),
        Some("PR #1 is merged; missing checks (HTTP 403, needs Commit statuses: read)")
    );
    let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
    assert_eq!(data["state"], json!("closed"));
    assert_eq!(data["merged"], json!(true));
    assert_eq!(data["merged_at"], json!(merged_at));
    assert_eq!(
        data["checks"],
        json!([{"name": "ci", "kind": "check_run", "status": "completed", "conclusion": "success"}])
    );
    assert_eq!(data["missing"].as_array().unwrap().len(), 1, "{data}");
    assert_eq!(data["missing"][0]["field"], json!("checks"));
    assert_eq!(data["missing"][0]["http_status"], json!(403));
    assert_eq!(data["missing"][0]["needs"], json!("Commit statuses: read"));
    assert_eq!(
        data["comments"],
        json!([{"user": "ada", "body": "Superseded by #2", "created_at": "2026-12-01T09:00:00Z"}])
    );
    assert_eq!(data["unverified_commits"], json!(1));

    let requests = fake.requests();
    let lines: Vec<&str> = requests.iter().map(|r| r.request_line.as_str()).collect();
    let expected = pr_view_paths(&sha);
    assert_eq!(lines.len(), expected.len(), "{lines:?}");
    for (line, path) in lines.iter().zip(&expected) {
        assert!(line.starts_with(&format!("GET {path} ")), "{line}");
    }
    for request in &requests {
        assert!(
            request
                .headers
                .iter()
                .all(|(name, _)| name != "authorization"),
            "{}",
            request.request_line
        );
    }
}

#[test]
fn an_unset_or_empty_gateway_is_refused_with_nothing_sent() {
    let fake = FakeGithub::start("HTTP/1.1 200 OK", json!({}).to_string());
    for gateway in [None, Some("")] {
        let result = run_component(gateway, Some(CONFIG), r#"{"op":"pr_view","number":1}"#);
        assert!(matches!(result.status, Status::Error));
        let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
        assert_eq!(data["error_kind"], json!("gateway_missing"), "{gateway:?}");
    }
    assert!(fake.requests().is_empty(), "nothing may reach the upstream");
}

fn created_pr() -> Value {
    json!({
        "number": 9, "state": "open", "mergeable": null, "title": "Add feature", "body": "b",
        "user": {"login": "someone"},
        "head": {"sha": "c".repeat(40), "ref": "feature-x"},
        "base": {"ref": "main"},
    })
}

#[test]
fn pr_create_with_no_footer_sends_the_body_untouched() {
    let fake = FakeGithub::start("HTTP/1.1 201 Created", created_pr().to_string());
    let input = r#"{"op":"pr_create","title":"Add feature","body":"does the thing","head":"feature-x","base":"main"}"#;
    let result = run_component(Some(&fake.endpoint), Some(CONFIG), input);
    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );

    let requests = fake.requests();
    assert!(
        requests[0]
            .request_line
            .starts_with("POST /repos/acme/widgets/pulls "),
        "{}",
        requests[0].request_line
    );
    assert_eq!(requests[0].body["body"], json!("does the thing"));
}

#[test]
fn pr_create_with_a_footer_line_sends_it_appended() {
    let fake = FakeGithub::start("HTTP/1.1 201 Created", created_pr().to_string());
    let config =
        r#"{"config_version":1,"repo":"acme/widgets","pr_footer":"Opened by our release bot"}"#;
    let input = r#"{"op":"pr_create","title":"Add feature","body":"does the thing","head":"feature-x","base":"main"}"#;
    let result = run_component(Some(&fake.endpoint), Some(config), input);
    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );

    let requests = fake.requests();
    assert_eq!(
        requests[0].body["body"],
        json!("does the thing\n\nOpened by our release bot")
    );
}

// ── body_file: the body read inside the component, through the guest's `.` preopen ───────

/// A fake GitHub answering every pull-request call with a PR whose `body` echoes the `body`
/// the request carried: `201 Created` for a `POST`, `200 OK` otherwise.
struct PrBodyEchoGithub {
    endpoint: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl PrBodyEchoGithub {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let status_line = if request.request_line.starts_with("POST ") {
                    "HTTP/1.1 201 Created"
                } else {
                    "HTTP/1.1 200 OK"
                };
                let mut pr = created_pr();
                pr["body"] = request.body.get("body").cloned().unwrap_or(Value::Null);
                recorded.lock().unwrap().push(request);
                let body = pr.to_string();
                let response = format!(
                    "{status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self { endpoint, requests }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

/// A 30-line Markdown body with a GFM table, a line with trailing spaces and a non-ASCII char.
fn table_body(tag: &str) -> String {
    let mut lines = vec![
        format!("## Summary ({tag})"),
        String::new(),
        "Trailing spaces follow — café.  ".to_string(),
        String::new(),
        "| Field | Before | After |".to_string(),
        "|-------|--------|-------|".to_string(),
        "| count | 0 | 1 |".to_string(),
        "| name | old | new |".to_string(),
        "| flag | false | true |".to_string(),
        String::new(),
    ];
    let mut n = 1;
    while lines.len() < 30 {
        lines.push(format!("- point {n} for {tag}"));
        n += 1;
    }
    lines.join("\n") + "\n"
}

#[test]
fn the_wasm_component_opens_and_edits_a_pr_from_body_files_in_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let v1 = table_body("v1");
    let v2 = table_body("v2");
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/pr-body.md"), &v1).unwrap();
    std::fs::write(dir.path().join("pr-body-v2.md"), &v2).unwrap();
    let fake = PrBodyEchoGithub::start();

    let create = json!({"op": "pr_create", "title": "Add feature", "head": "feature-x",
                        "base": "main", "draft": true, "body_file": "sub/pr-body.md"});
    let edit = json!({"op": "pr_edit", "number": 9, "body_file": "pr-body-v2.md"});
    for (input, file, text) in [
        (&create, "sub/pr-body.md", &v1),
        (&edit, "pr-body-v2.md", &v2),
    ] {
        let result = run_component_in_dir(
            dir.path(),
            Some(&fake.endpoint),
            Some(CONFIG),
            &input.to_string(),
        );
        assert!(
            matches!(result.status, Status::Passed),
            "{input}: {:?}",
            result.summary
        );
        let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
        assert_eq!(data["body_verified"], json!(true), "{data}");
        assert_eq!(data["body_file"], json!(file));
        assert_eq!(data["body_bytes"], json!(text.len()));
    }

    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0]
            .request_line
            .starts_with("POST /repos/acme/widgets/pulls "),
        "{}",
        requests[0].request_line
    );
    assert_eq!(requests[0].body["body"], json!(v1));
    assert!(
        requests[1]
            .request_line
            .starts_with("PATCH /repos/acme/widgets/pulls/9 "),
        "{}",
        requests[1].request_line
    );
    assert_eq!(requests[1].body, json!({"body": v2}));
}

#[test]
fn the_wasm_component_refuses_an_absolute_body_file_with_nothing_sent() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/pr-body.md"), table_body("v1")).unwrap();
    let fake = PrBodyEchoGithub::start();
    let input = json!({"op": "pr_create", "title": "Add feature", "head": "feature-x",
                       "base": "main", "body_file": "/sub/pr-body.md"});
    let result = run_component_in_dir(
        dir.path(),
        Some(&fake.endpoint),
        Some(CONFIG),
        &input.to_string(),
    );
    assert!(
        matches!(result.status, Status::Failed),
        "{:?}",
        result.summary
    );
    let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
    assert_eq!(data["error_kind"], json!("invalid_input"));
    assert!(fake.requests().is_empty());
}

// ── the mandatory runtime spike: reading real packfiles inside the compiled wasm32-wasip2 ──
// ── component, through actual WASI filesystem calls under Wasmtime, not just `cargo test` ──

fn base64_decode(text: &str) -> Vec<u8> {
    const TABLE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let clean: Vec<u8> = text
        .bytes()
        .filter(|&b| b != b'=' && !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::new();
    for chunk in clean.chunks(4) {
        let values: Vec<u32> = chunk
            .iter()
            .map(|&b| TABLE.find(b as char).unwrap() as u32)
            .collect();
        let n = values
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, v)| acc | (v << (18 - 6 * i)));
        out.push((n >> 16) as u8);
        if values.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if values.len() > 3 {
            out.push(n as u8);
        }
    }
    out
}

fn hex_decode(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn object_sha(kind: &str, content: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let header = format!("{kind} {}\0", content.len());
    let mut store = header.into_bytes();
    store.extend_from_slice(content);
    let mut hasher = Sha1::new();
    hasher.update(&store);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn identity_tail(name: &str, email: &str, date: &str) -> String {
    let year: i64 = date[0..4].parse().unwrap();
    let month: i64 = date[5..7].parse().unwrap();
    let day: i64 = date[8..10].parse().unwrap();
    let hour: i64 = date[11..13].parse().unwrap();
    let minute: i64 = date[14..16].parse().unwrap();
    let second: i64 = date[17..19].parse().unwrap();
    let sign = &date[19..20];
    let oh: i64 = date[20..22].parse().unwrap();
    let om: i64 = date[23..25].parse().unwrap();
    let offset_minutes = if sign == "-" {
        -(oh * 60 + om)
    } else {
        oh * 60 + om
    };
    let days = days_from_civil(year, month, day);
    let local_seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    let seconds = local_seconds - offset_minutes * 60;
    format!("{name} <{email}> {seconds} {sign}{oh:02}{om:02}")
}

/// A real (TCP, threaded) fake GitHub that recomputes git object hashes for every blob/tree/
/// commit it is asked to create, so a passing push through it proves the compiled component
/// really did read and correctly reconstruct the fixture's packed and loose objects — not that
/// some canned sha was echoed back.
struct EchoGithub {
    endpoint: String,
    refs: Arc<Mutex<std::collections::HashMap<String, String>>>,
}

impl EchoGithub {
    fn start(default_branch: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let refs = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let refs_thread = Arc::clone(&refs);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let (status_line, body) = handle(&request, default_branch, &refs_thread);
                let response = format!(
                    "{status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self { endpoint, refs }
    }
}

fn handle(
    request: &Recorded,
    default_branch: &str,
    refs: &Arc<Mutex<std::collections::HashMap<String, String>>>,
) -> (&'static str, String) {
    let mut parts = request.request_line.split(' ');
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    let body = &request.body;

    if path.ends_with("/git/blobs") {
        let content = base64_decode(body["content"].as_str().unwrap());
        return (
            "HTTP/1.1 201 Created",
            json!({"sha": object_sha("blob", &content)}).to_string(),
        );
    }
    if path.ends_with("/git/trees") {
        let mut content = Vec::new();
        for entry in body["tree"].as_array().unwrap() {
            // Like GitHub: only six-digit modes are accepted, and a directory is stored as `40000`.
            let mode = match entry["mode"].as_str().unwrap() {
                "040000" => "40000",
                mode @ ("100644" | "100755" | "120000" | "160000") => mode,
                _ => {
                    return (
                        "HTTP/1.1 422 Unprocessable Entity",
                        json!({"message": "Must supply a valid tree.mode"}).to_string(),
                    )
                }
            };
            let name = entry["path"].as_str().unwrap();
            let sha = entry["sha"].as_str().unwrap();
            content.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            content.extend_from_slice(&hex_decode(sha));
        }
        return (
            "HTTP/1.1 201 Created",
            json!({"sha": object_sha("tree", &content)}).to_string(),
        );
    }
    if path.ends_with("/git/commits") {
        let mut header = format!("tree {}\n", body["tree"].as_str().unwrap());
        for parent in body["parents"].as_array().unwrap() {
            header.push_str(&format!("parent {}\n", parent.as_str().unwrap()));
        }
        let author = &body["author"];
        let committer = &body["committer"];
        header.push_str(&format!(
            "author {}\n",
            identity_tail(
                author["name"].as_str().unwrap(),
                author["email"].as_str().unwrap(),
                author["date"].as_str().unwrap()
            )
        ));
        header.push_str(&format!(
            "committer {}\n",
            identity_tail(
                committer["name"].as_str().unwrap(),
                committer["email"].as_str().unwrap(),
                committer["date"].as_str().unwrap()
            )
        ));
        let content = format!("{header}\n{}", body["message"].as_str().unwrap());
        return (
            "HTTP/1.1 201 Created",
            json!({"sha": object_sha("commit", content.as_bytes())}).to_string(),
        );
    }
    if path.contains("/git/refs/heads/") && method == "GET" {
        let branch = path.rsplit('/').next().unwrap();
        return match refs.lock().unwrap().get(branch) {
            Some(sha) => (
                "HTTP/1.1 200 OK",
                json!({"object": {"sha": sha}}).to_string(),
            ),
            None => (
                "HTTP/1.1 404 Not Found",
                json!({"message": "not found"}).to_string(),
            ),
        };
    }
    if path.ends_with("/git/refs") && method == "POST" {
        let ref_name = body["ref"].as_str().unwrap();
        let branch = ref_name.strip_prefix("refs/heads/").unwrap();
        let sha = body["sha"].as_str().unwrap().to_string();
        refs.lock().unwrap().insert(branch.to_string(), sha.clone());
        return (
            "HTTP/1.1 201 Created",
            json!({"ref": ref_name, "object": {"sha": sha}}).to_string(),
        );
    }
    if path == "/repos/acme/widgets" {
        return (
            "HTTP/1.1 200 OK",
            json!({"default_branch": default_branch}).to_string(),
        );
    }
    (
        "HTTP/1.1 404 Not Found",
        json!({"message": format!("unhandled path {path}")}).to_string(),
    )
}

fn fixture_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// The mandatory runtime spike this slice's design required before writing anything else:
/// `gix_pack::index::File::from_data`/`gix_pack::data::File::from_data`, fed bytes read with
/// `std::fs::read` (never `at(path)`, a no-op mmap stub on WASI), reading a commit, a tree and
/// an `OFS_DELTA`-compressed blob — for real, inside the compiled `wasm32-wasip2` component,
/// executing under Wasmtime with WASI filesystem access to a real cloned-and-repacked
/// repository. It passed: this test is that proof, kept as permanent regression coverage
/// rather than a throwaway.
#[test]
fn the_wasm_component_reads_a_real_packed_and_loose_repository() {
    let git_dir = fixture_dir("packed_clone");
    let fake = EchoGithub::start("main");
    let head_sha = "f310270529aa5bd40cc65dfba01b276bc296e087";
    let input = format!(r#"{{"op":"push","head_sha":"{head_sha}","remote_branch":"feature-x"}}"#);
    let result = run_component_in_dir(&git_dir, Some(&fake.endpoint), Some(CONFIG), &input);

    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    assert_eq!(
        fake.refs.lock().unwrap().get("feature-x"),
        Some(&head_sha.to_string()),
        "the fake independently recomputed the same sha for every object the guest uploaded, \
         proving the packed and loose objects were read and reconstructed correctly"
    );
}

/// The same proof again over `tests/fixtures/mixed_cross_pack`: loose objects, an intra-pack
/// `OFS_DELTA` blob, and a `REF_DELTA` blob whose base lives only in a *different* opened pack.
#[test]
fn the_wasm_component_resolves_a_cross_pack_ref_delta() {
    let git_dir = fixture_dir("mixed_cross_pack");
    let fake = EchoGithub::start("main");
    let head_sha = "9ff22a1025d8dc260a991c94d2680b14bd7e9608";
    let input = format!(r#"{{"op":"push","head_sha":"{head_sha}","remote_branch":"feature-x"}}"#);
    let result = run_component_in_dir(&git_dir, Some(&fake.endpoint), Some(CONFIG), &input);

    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    assert_eq!(
        fake.refs.lock().unwrap().get("feature-x"),
        Some(&head_sha.to_string())
    );
}

// ── fetch: rebuilt objects and the remote-tracking ref written through WASI ──────────────────

/// A fake GitHub answering each request by its path from a fixed table, for a guest whose
/// requests are known in advance.
struct RoutedGithub {
    endpoint: String,
}

impl RoutedGithub {
    fn start(routes: std::collections::HashMap<String, String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let path = request
                    .request_line
                    .split(' ')
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let (status_line, body) = match routes.get(&path) {
                    Some(body) => ("HTTP/1.1 200 OK", body.clone()),
                    None => (
                        "HTTP/1.1 404 Not Found",
                        json!({"message": format!("unhandled path {path}")}).to_string(),
                    ),
                };
                let response = format!(
                    "{status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self { endpoint }
    }
}

/// GitHub's read API over every object reachable from `tip` in `git_dir`: the branch ref, one
/// GraphQL history page, and each tree and (text) blob.
fn read_routes(git_dir: &std::path::Path, tip: &str) -> std::collections::HashMap<String, String> {
    use tool_github::git::date::to_iso8601;
    use tool_github::git::object::{parse_commit, parse_tree, ObjectKind};

    let store = tool_github::git::store::ObjectStore::open(git_dir).unwrap();
    let mut routes = std::collections::HashMap::new();
    routes.insert(
        "/repos/acme/widgets/git/refs/heads/main".to_string(),
        json!({"object": {"sha": tip}}).to_string(),
    );
    let mut history = Vec::new();
    let mut stack = vec![tip.to_string()];
    while let Some(sha) = stack.pop() {
        let raw = store.read(&sha).unwrap();
        match raw.kind {
            ObjectKind::Commit => {
                let commit = parse_commit(&raw.content).unwrap();
                history.push(json!({
                    "oid": sha,
                    "message": commit.message.strip_suffix('\n').unwrap(),
                    "tree": {"oid": commit.tree},
                    "parents": {"nodes": commit.parents.iter().map(|p| json!({"oid": p})).collect::<Vec<_>>()},
                    "author": {"name": commit.author.name, "email": commit.author.email, "date": to_iso8601(&commit.author)},
                    "committer": {"name": commit.committer.name, "email": commit.committer.email, "date": to_iso8601(&commit.committer)},
                    "signature": null,
                }));
                stack.push(commit.tree);
                stack.extend(commit.parents);
            }
            ObjectKind::Tree => {
                let entries = parse_tree(&raw.content).unwrap();
                let listed: Vec<Value> = entries
                    .iter()
                    .map(|e| json!({"path": e.name, "mode": e.api_mode(), "type": e.api_type(), "sha": e.sha}))
                    .collect();
                routes.insert(
                    format!("/repos/acme/widgets/git/trees/{sha}"),
                    json!({"sha": sha, "tree": listed, "truncated": false}).to_string(),
                );
                stack.extend(entries.into_iter().map(|e| e.sha));
            }
            _ => {
                let content = String::from_utf8(raw.content).unwrap();
                routes.insert(
                    format!("/repos/acme/widgets/git/blobs/{sha}"),
                    json!({"sha": sha, "content": content, "encoding": "utf-8"}).to_string(),
                );
            }
        }
    }
    routes.insert(
        "/graphql".to_string(),
        json!({"data": {"repository": {"object": {"history": {"nodes": history}}}}}).to_string(),
    );
    routes
}

#[test]
fn the_wasm_component_fetches_a_branch_into_an_empty_repository() {
    let head_sha = "f310270529aa5bd40cc65dfba01b276bc296e087";
    let fake = RoutedGithub::start(read_routes(&fixture_dir("packed_clone"), head_sha));
    let target = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(target.path().join("objects")).unwrap();

    let result = run_component_in_dir(
        target.path(),
        Some(&fake.endpoint),
        Some(CONFIG),
        r#"{"op":"fetch","branch":"main"}"#,
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?} {:?}",
        result.summary,
        result.data
    );

    assert_eq!(
        std::fs::read_to_string(target.path().join("refs/remotes/origin/main")).unwrap(),
        format!("{head_sha}\n")
    );
    let store = tool_github::git::store::ObjectStore::open(target.path()).unwrap();
    let source_dir = fixture_dir("packed_clone");
    let source = tool_github::git::store::ObjectStore::open(&source_dir).unwrap();
    let mut stack = vec![head_sha.to_string()];
    while let Some(sha) = stack.pop() {
        let fetched = store
            .read(&sha)
            .unwrap_or_else(|e| panic!("{sha} was not written: {e:?}"));
        assert_eq!(fetched.content, source.read(&sha).unwrap().content, "{sha}");
        match fetched.kind {
            tool_github::git::object::ObjectKind::Commit => {
                let commit = tool_github::git::object::parse_commit(&fetched.content).unwrap();
                stack.push(commit.tree);
                stack.extend(commit.parents);
            }
            tool_github::git::object::ObjectKind::Tree => {
                stack.extend(
                    tool_github::git::object::parse_tree(&fetched.content)
                        .unwrap()
                        .into_iter()
                        .map(|e| e.sha),
                );
            }
            _ => {}
        }
    }
}

// ── request bodies past the host's body buffer ───────────────────────────────────────────────

/// How long a large-body call may take before it counts as the hang: the body is a few MiB on
/// loopback, so a healthy call finishes in seconds.
const LARGE_BODY_DEADLINE: Duration = Duration::from_secs(90);

/// `n` bytes that do not repeat over any short period, so neither git nor base64 shrinks them.
fn noise(n: usize) -> Vec<u8> {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// `git <args>` in `dir`, isolated from the user's and the system's git config; panics unless
/// it succeeds and returns stdout, trimmed.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .expect("spawning git");
    assert!(
        output.status.success(),
        "git {args:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// A 2.5 MiB file uploads as a blob whose base64 body is about 3.4 MiB, past both of the host's
/// 1 MiB body chunks. The fake recomputes every sha from what it received, so the ref it ends
/// up holding the head commit proves the blob arrived whole.
#[test]
fn a_push_whose_blob_body_passes_two_mib_completes() {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    std::fs::write(repo.path().join("big.bin"), noise(5 << 19)).unwrap();
    git(repo.path(), &["add", "big.bin"]);
    git(
        repo.path(),
        &[
            "-c",
            "user.name=Large Body",
            "-c",
            "user.email=large-body@example.invalid",
            "commit",
            "-q",
            "-m",
            "add a file larger than two MiB",
        ],
    );
    let head_sha = git(repo.path(), &["rev-parse", "HEAD"]);

    let fake = EchoGithub::start("main");
    let result = run_component_within(
        repo.path().join(".git"),
        Some(fake.endpoint.clone()),
        Some(CONFIG.to_string()),
        format!(r#"{{"op":"push","head_sha":"{head_sha}","remote_branch":"big-blob"}}"#),
        LARGE_BODY_DEADLINE,
    );

    assert!(
        matches!(result.status, Status::Passed),
        "{:?} {:?}",
        result.summary,
        result.data
    );
    assert_eq!(
        fake.refs.lock().unwrap().get("big-blob"),
        Some(&head_sha),
        "the fake recomputed the same sha for every object the guest uploaded"
    );
}

/// A gateway address that refuses connections: the host drops the request, and the body
/// channel with it, without reading any of the body. A 3 MiB body keeps the guest blocked in
/// its write loop until then, so the write deterministically sees the stream closed, and the
/// result must report the host's refusal rather than a body-write error.
#[test]
fn a_request_refused_before_its_body_is_read_reports_the_refusal() {
    let refused = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let input = json!({
        "op": "pr_create",
        "title": "Add feature",
        "body": "a long pull request description ".repeat(3 << 15),
        "head": "feature-x",
        "base": "main",
    });
    let workdir = tempfile::tempdir().unwrap();
    let result = run_component_within(
        workdir.path().to_path_buf(),
        Some(refused),
        Some(CONFIG.to_string()),
        input.to_string(),
        LARGE_BODY_DEADLINE,
    );

    assert!(!matches!(result.status, Status::Passed), "{result:?}");
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    assert_eq!(data["error_kind"], json!("transport_error"), "{data}");
    let text = format!("{} {data}", result.summary.as_deref().unwrap_or_default());
    assert!(text.contains("ConnectionRefused"), "{text}");
    for body_write_error in [
        "check-write failed",
        "write failed",
        "flush failed",
        "failed to finalize request body",
    ] {
        assert!(
            !text.contains(body_write_error),
            "the refusal must not surface as a body-write error: {text}"
        );
    }
}

// ── pr_merge with commit_identity: the tool-built squash through the compiled component ────

/// A loopback server answering requests in a fixed order, one scripted reply each (the last
/// one repeats), recording what it received.
struct ScriptedGithub {
    endpoint: String,
    port: u16,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl ScriptedGithub {
    /// JSON replies, then HTTP 500 once they run out.
    fn start(replies: Vec<(&'static str, Value)>) -> Self {
        let exhausted = (
            "HTTP/1.1 500 Internal Server Error",
            json!({"message": "the fake ran out of scripted replies"}),
        );
        Self::start_raw(
            replies
                .into_iter()
                .chain([exhausted])
                .map(|(status_line, body)| {
                    (
                        status_line,
                        "content-type: application/json\r\n".to_string(),
                        body.to_string().into_bytes(),
                    )
                })
                .collect(),
        )
    }

    /// Replies of `(status line, extra header lines each ending CRLF, body)`.
    fn start_raw(replies: Vec<(&'static str, String, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let endpoint = format!("http://127.0.0.1:{port}");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            for (index, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                recorded.lock().unwrap().push(request);
                let (status_line, headers, body) = &replies[index.min(replies.len() - 1)];
                let head = format!(
                    "{status_line}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
        });
        Self {
            endpoint,
            port,
            requests,
        }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

#[test]
fn the_wasm_component_squashes_as_the_configured_identity() {
    let base = "1".repeat(40);
    let head = "2".repeat(40);
    let tree = "3".repeat(40);
    let squashed = "5".repeat(40);
    let test_merge = "6".repeat(40);
    let pr = json!({
        "number": 1, "state": "open", "mergeable": true, "title": "Add feature",
        "body": "does the thing", "merge_commit_sha": test_merge,
        "head": {"sha": head, "ref": "feature-x", "repo": {"full_name": "acme/widgets"}},
        "base": {"ref": "main", "repo": {"full_name": "acme/widgets", "default_branch": "main"}},
    });
    let fake = ScriptedGithub::start(vec![
        ("HTTP/1.1 200 OK", pr),
        (
            "HTTP/1.1 200 OK",
            json!({"sha": test_merge, "tree": {"sha": tree}, "parents": [{"sha": base}, {"sha": head}]}),
        ),
        ("HTTP/1.1 201 Created", json!({"sha": squashed})),
        ("HTTP/1.1 200 OK", json!({"object": {"sha": head}})),
        ("HTTP/1.1 200 OK", json!({"object": {"sha": squashed}})),
        ("HTTP/1.1 200 OK", json!({"object": {"sha": squashed}})),
    ]);
    let config = json!({
        "config_version": 1, "repo": "acme/widgets", "allow_merge": true,
        "merge_methods": ["squash"],
        "merge_trailer": "Co-authored-by: Release Bot <bot@example.com>",
        "commit_identity": {"name": "Release Bot", "email": "bot@example.com"},
    })
    .to_string();
    let input = json!({"op": "pr_merge", "number": 1, "expected_head_sha": head}).to_string();
    let result = run_component(Some(&fake.endpoint), Some(&config), &input);
    assert!(
        matches!(result.status, Status::Passed),
        "{:?} {:?}",
        result.summary,
        result.data
    );
    let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
    assert_eq!(data["merge_sha"], json!(squashed));
    assert_eq!(
        data["identity"],
        json!({"name": "Release Bot", "email": "bot@example.com"})
    );

    let person = json!({"name": "Release Bot", "email": "bot@example.com"});
    let expected: Vec<(String, Value)> = vec![
        ("GET /repos/acme/widgets/pulls/1".to_string(), Value::Null),
        (
            format!("GET /repos/acme/widgets/git/commits/{test_merge}"),
            Value::Null,
        ),
        (
            "POST /repos/acme/widgets/git/commits".to_string(),
            json!({
                "message": "Add feature (#1)\n\ndoes the thing\n\nCo-authored-by: Release Bot <bot@example.com>",
                "tree": tree,
                "parents": [base],
                "author": person,
                "committer": person,
            }),
        ),
        (
            "GET /repos/acme/widgets/git/refs/heads/feature-x".to_string(),
            Value::Null,
        ),
        (
            "PATCH /repos/acme/widgets/git/refs/heads/feature-x".to_string(),
            json!({"sha": squashed, "force": true}),
        ),
        (
            "PATCH /repos/acme/widgets/git/refs/heads/main".to_string(),
            json!({"sha": squashed, "force": false}),
        ),
    ];
    let actual: Vec<(String, Value)> = fake
        .requests()
        .into_iter()
        .map(|request| {
            let line = request
                .request_line
                .rsplit_once(' ')
                .map(|(line, _version)| line.to_string())
                .unwrap_or(request.request_line);
            (line, request.body)
        })
        .collect();
    assert_eq!(actual, expected);
}

// ── one credential per owner ────────────────────────────────────────────────

const OWNER_TOKEN: &str = "ghp_fakeGlobexValue0123456789";

fn two_owners(api_url: &str) -> String {
    json!({
        "config_version": 1,
        "repos": ["acme/widgets", "globex/gadgets"],
        "owners": {"globex": "GLOBEX_GITHUB_PAT"},
        "api_url": api_url,
    })
    .to_string()
}

fn run_with_owner_token(gateway: &str, config: &str, data: &str) -> ToolResult {
    let workdir = tempfile::tempdir().unwrap();
    run_component_with_env(
        workdir.path(),
        Some(gateway),
        Some(config),
        data,
        &[("GLOBEX_GITHUB_PAT", OWNER_TOKEN)],
    )
}

fn authorization(request: &Recorded) -> Option<&str> {
    request
        .headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str())
}

#[test]
fn the_wasm_component_sends_each_owner_by_its_own_route_and_token() {
    let gateway = FakeGithub::start("HTTP/1.1 200 OK", "[]".to_string());
    let api = FakeGithub::start("HTTP/1.1 200 OK", "[]".to_string());
    let config = two_owners(&api.endpoint);

    let result = run_with_owner_token(
        &gateway.endpoint,
        &config,
        r#"{"op":"pr_list","repo":"globex/gadgets"}"#,
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    let direct = api.requests();
    assert_eq!(direct.len(), 1);
    assert!(
        direct[0]
            .request_line
            .starts_with("GET /repos/globex/gadgets/pulls "),
        "{}",
        direct[0].request_line
    );
    assert_eq!(
        authorization(&direct[0]),
        Some(format!("Bearer {OWNER_TOKEN}").as_str())
    );
    assert!(gateway.requests().is_empty(), "nothing went to the gateway");
    assert!(!format!("{result:?}").contains(OWNER_TOKEN));

    let result = run_with_owner_token(
        &gateway.endpoint,
        &config,
        r#"{"op":"pr_list","repo":"acme/widgets"}"#,
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    let brokered = gateway.requests();
    assert_eq!(brokered.len(), 1);
    assert!(
        brokered[0]
            .request_line
            .starts_with("GET /repos/acme/widgets/pulls "),
        "{}",
        brokered[0].request_line
    );
    assert_eq!(authorization(&brokered[0]), None);
    assert_eq!(api.requests().len(), 1, "nothing more went direct");
    assert!(!format!("{result:?}").contains(OWNER_TOKEN));
}

#[test]
fn the_wasm_component_returns_the_request_record_for_a_refused_direct_call() {
    let gateway = FakeGithub::start("HTTP/1.1 200 OK", "[]".to_string());
    let refusing = FakeGithub::start(
        "HTTP/1.1 422 Unprocessable Entity",
        json!({"message": format!("Validation Failed for {OWNER_TOKEN}"),
               "errors": [{"resource": "PullRequest", "field": "head", "code": "invalid"}]})
        .to_string(),
    );
    let result = run_with_owner_token(
        &gateway.endpoint,
        &two_owners(&refusing.endpoint),
        r#"{"op":"pr_create","repo":"globex/gadgets","title":"t","head":"feature-x","base":"main"}"#,
    );
    assert!(
        matches!(result.status, Status::Error),
        "{:?}",
        result.summary
    );
    assert!(
        !format!("{result:?}").contains(OWNER_TOKEN),
        "the token reached the ToolResult: {result:?}"
    );
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    assert_eq!(data["error_kind"], json!("upstream_error"));
    assert_eq!(data["http_status"], json!(422));
    let record = &data["request"];
    assert_eq!(record["method"], json!("POST"));
    assert_eq!(record["path"], json!("/repos/globex/gadgets/pulls"));
    assert_eq!(record["credential"], json!("GLOBEX_GITHUB_PAT"));
    assert_eq!(record["status"], json!(422));
    assert_eq!(
        record["github_message"],
        json!("Validation Failed for [redacted]")
    );
    assert_eq!(
        record["errors"],
        json!([{"resource": "PullRequest", "field": "head", "code": "invalid"}])
    );
    let sent = refusing.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(record["body"], json!(sent[0].body.to_string()));
    assert_eq!(record["body_truncated"], json!(false));
    assert!(gateway.requests().is_empty());
}

// ── job_log: GitHub's redirect to its results storage, followed by the compiled component ───

/// A fake GitHub answering every request with a 302 to `location`.
fn redirecting_github(location: &str) -> ScriptedGithub {
    ScriptedGithub::start_raw(vec![(
        "HTTP/1.1 302 Found",
        format!("location: {location}\r\n"),
        Vec::new(),
    )])
}

/// A 3 MiB log of 49152 lines, each 64 bytes: `<7-digit number> ` then 55 `x` and `\n`.
fn three_mib_log() -> Vec<u8> {
    let mut log = Vec::with_capacity(3 * 1024 * 1024);
    for n in 1..=49152 {
        log.extend_from_slice(format!("{n:07} {}\n", "x".repeat(55)).as_bytes());
    }
    assert_eq!(log.len(), 3 * 1024 * 1024);
    log
}

fn result_text(result: &ToolResult) -> String {
    format!(
        "{:?}\n{:?}\n{:?}",
        result.summary, result.data, result.metadata
    )
}

#[test]
fn the_wasm_component_follows_the_log_redirect_without_the_token() {
    let colour =
        b"\xef\xbb\xbf\x1b[31merror\x1b[0m: boom\r\n\x1b]0;title\x07second\r\nthird\r\n".to_vec();
    let big = three_mib_log();
    let storage = ScriptedGithub::start_raw(vec![
        (
            "HTTP/1.1 200 OK",
            "content-type: text/plain\r\n".to_string(),
            colour,
        ),
        (
            "HTTP/1.1 200 OK",
            "content-type: text/plain\r\n".to_string(),
            big,
        ),
    ]);
    let location = format!("{}/blob/job-logs.txt?sig=SIGNED", storage.endpoint);
    let github = redirecting_github(&location);
    let input = r#"{"op":"job_log","job_id":555}"#;

    let first = run_component(Some(&github.endpoint), Some(CONFIG), input);
    assert!(
        matches!(first.status, Status::Passed),
        "{}",
        result_text(&first)
    );
    let value: Value = serde_json::from_str(first.data.as_deref().unwrap()).unwrap();
    assert_eq!(value["log"], json!("error: boom\nsecond\nthird"));
    assert_eq!(value["truncated"], json!(false));
    assert_eq!(value["lines_total"], json!(3));
    assert_eq!(value["log_host"], json!(storage.endpoint));

    let second = run_component(Some(&github.endpoint), Some(CONFIG), input);
    assert!(
        matches!(second.status, Status::Passed),
        "{}",
        result_text(&second)
    );
    let value: Value = serde_json::from_str(second.data.as_deref().unwrap()).unwrap();
    assert_eq!(value["bytes_total"], json!(3 * 1024 * 1024));
    assert_eq!(value["lines_total"], json!(49152));
    assert_eq!(value["lines_returned"], json!(500));
    assert_eq!(value["truncated"], json!(true));
    let log = value["log"].as_str().unwrap();
    assert!(log.starts_with(
        "[tool-github: 48652 lines cut, showing the last 500 of 49152 lines]\n0048653 "
    ));
    assert!(log.ends_with(&format!("0049152 {}", "x".repeat(55))));

    let github_requests = github.requests();
    assert_eq!(github_requests.len(), 2);
    for request in &github_requests {
        assert!(
            request
                .request_line
                .starts_with("GET /repos/acme/widgets/actions/jobs/555/logs "),
            "{}",
            request.request_line
        );
    }
    let fetched = storage.requests();
    assert_eq!(fetched.len(), 2);
    for request in &fetched {
        assert_eq!(
            request.request_line,
            "GET /blob/job-logs.txt?sig=SIGNED HTTP/1.1"
        );
        let names: Vec<&str> = request.headers.iter().map(|(n, _)| n.as_str()).collect();
        for forbidden in ["authorization", "accept", "x-github-api-version"] {
            assert!(!names.contains(&forbidden), "{names:?}");
        }
        assert!(request
            .headers
            .contains(&("user-agent".to_string(), "tool-github".to_string())));
    }
    for result in [&first, &second] {
        assert!(
            !result_text(result).contains("SIGNED"),
            "{}",
            result_text(result)
        );
    }
}

#[test]
fn the_wasm_component_reports_a_refused_log_host_either_way_the_host_refuses_it() {
    for deny in [Deny::AtHandle, Deny::InFuture] {
        let storage = ScriptedGithub::start_raw(vec![(
            "HTTP/1.1 200 OK",
            String::new(),
            b"never served\n".to_vec(),
        )]);
        let location = format!("{}/blob/job-logs.txt?sig=SIGNED", storage.endpoint);
        let github = redirecting_github(&location);
        let workdir = tempfile::tempdir().unwrap();
        let result = run_component_hooked(
            workdir.path(),
            Some(&github.endpoint),
            Some(CONFIG),
            r#"{"op":"job_log","job_id":555}"#,
            &[],
            Hooks {
                deny: Some(deny(storage.port)),
            },
        )
        .0;
        assert!(
            matches!(result.status, Status::Error),
            "{}",
            result_text(&result)
        );
        let value: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
        assert_eq!(
            value["error_kind"],
            json!("log_host_not_allowed"),
            "{value}"
        );
        assert_eq!(value["log_host"], json!(storage.endpoint));
        assert!(
            value["message"]
                .as_str()
                .unwrap()
                .contains(&storage.endpoint),
            "{value}"
        );
        assert!(!result_text(&result).contains("SIGNED"));
        assert!(storage.requests().is_empty());
        assert_eq!(github.requests().len(), 1);
    }
}

// ── fetch over a slow network: several requests in flight ────────────────────────────────────

/// A fake GitHub answering from a fixed table like [`RoutedGithub`], but serving every
/// connection on its own thread and holding each response back by `latency`, the way a distant
/// API does. It counts the requests it answered and the most connections it held open at once.
struct SlowGithub {
    endpoint: String,
    requests: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
}

impl SlowGithub {
    fn start(routes: std::collections::HashMap<String, String>, latency: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(routes);
        let requests = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(AtomicUsize::new(0));
        let (counted, peaked) = (Arc::clone(&requests), Arc::clone(&peak));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let (routes, counted, peaked, open) = (
                    Arc::clone(&routes),
                    Arc::clone(&counted),
                    Arc::clone(&peaked),
                    Arc::clone(&open),
                );
                thread::spawn(move || {
                    let now_open = open.fetch_add(1, Ordering::SeqCst) + 1;
                    peaked.fetch_max(now_open, Ordering::SeqCst);
                    if let Some(request) = read_request(&mut stream) {
                        counted.fetch_add(1, Ordering::SeqCst);
                        thread::sleep(latency);
                        let path = request.request_line.split(' ').nth(1).unwrap_or_default();
                        let (status_line, body) = match routes.get(path) {
                            Some(body) => ("HTTP/1.1 200 OK", body.clone()),
                            None => (
                                "HTTP/1.1 404 Not Found",
                                json!({"message": format!("unhandled path {path}")}).to_string(),
                            ),
                        };
                        let response = format!(
                            "{status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes());
                    }
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        Self {
            endpoint,
            requests,
            peak,
        }
    }
}

/// Files the first commit of [`wide_source`] writes into each of its four directories.
const WIDE_FILES_PER_DIR: usize = 5;

/// A repository of `commits` commits on `main`: the first writes [`WIDE_FILES_PER_DIR`] files
/// into each of four directories plus two at the root; each later one changes a file in two of
/// the directories and one at the root, so it adds three blobs, three trees and itself. Returns
/// the repository and its tip.
fn wide_source(commits: usize) -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    git(root, &["init", "-q"]);
    let commit = |message: &str| {
        git(root, &["add", "-A"]);
        git(
            root,
            &[
                "-c",
                "user.name=Wide",
                "-c",
                "user.email=wide@example.invalid",
                "commit",
                "-q",
                "-m",
                message,
            ],
        );
    };
    for dir in 0..4 {
        std::fs::create_dir(root.join(format!("d{dir}"))).unwrap();
        for file in 0..WIDE_FILES_PER_DIR {
            std::fs::write(
                root.join(format!("d{dir}/f{file}.txt")),
                format!("d{dir} f{file}\n"),
            )
            .unwrap();
        }
    }
    std::fs::write(root.join("r0.txt"), "r0\n").unwrap();
    std::fs::write(root.join("r1.txt"), "r1\n").unwrap();
    commit("c1");
    for n in 2..=commits {
        for path in [
            format!("d{}/f0.txt", n % 4),
            format!("d{}/f1.txt", (n + 1) % 4),
            format!("r{}.txt", n % 2),
        ] {
            let mut text = std::fs::read_to_string(root.join(&path)).unwrap();
            text.push_str(&format!("changed in c{n}\n"));
            std::fs::write(root.join(&path), text).unwrap();
        }
        commit(&format!("c{n}"));
    }
    let tip = git(root, &["rev-parse", "HEAD"]);
    (repo, tip)
}

/// Every object reachable from `tip` in `target` reads back with the bytes `source` holds.
/// Returns how many there are.
fn assert_fetched_byte_for_byte(target: &Path, source: &Path, tip: &str) -> usize {
    use tool_github::git::object::{parse_commit, parse_tree, ObjectKind};
    use tool_github::git::store::ObjectStore;

    let fetched = ObjectStore::open(target).unwrap();
    let source = ObjectStore::open(source).unwrap();
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![tip.to_string()];
    while let Some(sha) = stack.pop() {
        if !seen.insert(sha.clone()) {
            continue;
        }
        let object = fetched
            .read(&sha)
            .unwrap_or_else(|e| panic!("{sha} was not written: {e:?}"));
        assert_eq!(object.content, source.read(&sha).unwrap().content, "{sha}");
        match object.kind {
            ObjectKind::Commit => {
                let commit = parse_commit(&object.content).unwrap();
                stack.push(commit.tree);
                stack.extend(commit.parents);
            }
            ObjectKind::Tree => stack.extend(
                parse_tree(&object.content)
                    .unwrap()
                    .into_iter()
                    .map(|e| e.sha),
            ),
            _ => {}
        }
    }
    seen.len()
}

/// One fetch of `commits` commits of [`wide_source`] into an empty repository through `fake`
/// answering after `latency`: how long the guest's call took, how many objects it rebuilt, and
/// the fake's request count and peak concurrency.
struct SlowFetch {
    elapsed: Duration,
    objects: usize,
    requests: usize,
    peak: usize,
}

fn fetch_through_a_slow_fake(commits: usize, latency: Duration) -> SlowFetch {
    let (source, tip) = wide_source(commits);
    let source_git = source.path().join(".git");
    let fake = SlowGithub::start(read_routes(&source_git, &tip), latency);
    let target = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(target.path().join("objects")).unwrap();

    let (result, elapsed) = run_component_timed(
        target.path(),
        Some(&fake.endpoint),
        Some(CONFIG),
        r#"{"op":"fetch","branch":"main"}"#,
        &[],
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?} {:?}",
        result.summary,
        result.data
    );
    let objects = assert_fetched_byte_for_byte(target.path(), &source_git, &tip);
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    assert_eq!(data["objects_written"], json!(objects), "{data}");
    SlowFetch {
        elapsed,
        objects,
        requests: fake.requests.load(Ordering::SeqCst),
        peak: fake.peak.load(Ordering::SeqCst),
    }
}

/// Fetching through a GitHub that answers each request after 300 ms sends several requests at
/// once: one at a time, 35 objects would take over ten seconds.
#[test]
fn the_wasm_component_fetches_several_objects_at_once() {
    const LATENCY: Duration = Duration::from_millis(300);
    let run = fetch_through_a_slow_fake(2, LATENCY);
    assert!(
        run.objects >= 30,
        "the fixture needs 30 objects: {}",
        run.objects
    );
    assert!(
        run.peak > 1,
        "requests went one at a time: peak {} over {} requests",
        run.peak,
        run.requests
    );
    let one_at_a_time = LATENCY * run.objects as u32;
    assert!(
        run.elapsed < one_at_a_time / 3,
        "{} objects took {:?}; one request at a time would take {one_at_a_time:?}",
        run.objects,
        run.elapsed
    );
    eprintln!(
        "fetched {} objects in {:?} over {} requests, at most {} at once",
        run.objects, run.elapsed, run.requests, run.peak
    );
}

/// Where a fetch's time goes, printed rather than asserted: about 150 objects through the slow
/// fake at `TOOL_GITHUB_FAKE_LATENCY_MS` (default 300) and at no latency at all, so the
/// difference is the time spent waiting on GitHub. Set `TOOL_GITHUB_COMPONENT` to time another
/// build of the component.
#[test]
#[ignore = "a measurement: run by name and read its output"]
fn measure_a_fetch_through_a_slow_fake() {
    let latency_ms: u64 = std::env::var("TOOL_GITHUB_FAKE_LATENCY_MS")
        .ok()
        .map_or(300, |value| value.parse().unwrap());
    for latency in [Duration::ZERO, Duration::from_millis(latency_ms)] {
        let run = fetch_through_a_slow_fake(19, latency);
        eprintln!(
            "MEASURE latency={latency:?} objects={} requests={} peak_in_flight={} elapsed={:.2}s",
            run.objects,
            run.requests,
            run.peak,
            run.elapsed.as_secs_f64()
        );
    }
}

// ── fetch from GitHub itself ──────────────────────────────────────────────────────────────────

/// `git <args>` in `dir` with stdout and stderr, whether it succeeded or not.
fn git_output(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(args)
        .output()
        .expect("spawning git");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

/// Fetches `main` of `TOOL_GITHUB_LIVE_REPO` (default `murmur-nexus/murmur`) from GitHub into
/// the clone at `TOOL_GITHUB_LIVE_CLONE`, its token read from `TOOL_GITHUB_LIVE_TOKEN` and sent
/// on the direct route. The clone's `HEAD` is the commit it is behind at; afterwards the fetch
/// must have written exactly what `git rev-list --objects HEAD..origin/main` names there, the
/// clone must pass `git fsck --connectivity-only`, and the call must take under 20 seconds.
#[test]
#[ignore = "needs a GitHub token and network: run by name"]
fn a_live_fetch_from_github_writes_what_the_clone_lacks_quickly() {
    let token = std::env::var("TOOL_GITHUB_LIVE_TOKEN")
        .expect("TOOL_GITHUB_LIVE_TOKEN must hold a token that can read the repository");
    let clone = PathBuf::from(
        std::env::var("TOOL_GITHUB_LIVE_CLONE")
            .expect("TOOL_GITHUB_LIVE_CLONE must name the clone to fetch into"),
    );
    let repo =
        std::env::var("TOOL_GITHUB_LIVE_REPO").unwrap_or_else(|_| "murmur-nexus/murmur".into());
    let owner = repo.split('/').next().unwrap();
    let config = json!({"config_version": 1, "repo": repo, "owners": {owner: "LIVE_GITHUB_TOKEN"}})
        .to_string();
    let head = git(&clone, &["rev-parse", "HEAD"]);

    let (result, elapsed) = run_component_timed(
        &clone,
        Some("http://127.0.0.1:9"),
        Some(&config),
        r#"{"op":"fetch","branch":"main"}"#,
        &[("LIVE_GITHUB_TOKEN", &token)],
    );
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    eprintln!("LIVE elapsed={:.2}s data={data}", elapsed.as_secs_f64());
    assert!(
        matches!(result.status, Status::Passed),
        "{:?} {data}",
        result.summary
    );
    let range = format!("{head}..refs/remotes/origin/main");
    let listed = git(&clone, &["rev-list", "--objects", &range])
        .lines()
        .count();
    let (fsck_ok, fsck) = git_output(&clone, &["fsck", "--connectivity-only"]);
    eprintln!(
        "LIVE head={head} tip={} rev-list --objects {range}: {listed}; fsck --connectivity-only \
         exit ok={fsck_ok} output={fsck:?}",
        data["head_sha"]
    );
    assert_eq!(data["objects_written"], json!(listed), "{data}");
    assert!(
        fsck_ok && !fsck.contains("missing") && !fsck.contains("broken link"),
        "{fsck}"
    );
    assert!(elapsed < Duration::from_secs(20), "took {elapsed:?}");
}

// ── closing, deleting and queueing ───────────────────────────────────────────

const ALL_GATES: &str = r#"{"config_version":1,"repo":"acme/widgets","allow_close_pr":true,
    "allow_delete_branch":true,"allow_merge":true,"allow_push_default_branch":true,
    "allow_force_push":true}"#;

/// Each request `fake` saw, as `"METHOD path"` and the JSON body (`null` with none), after
/// checking that none carried an `authorization` header.
fn calls_without_a_token(fake: &ScriptedGithub) -> Vec<(String, Value)> {
    fake.requests()
        .into_iter()
        .map(|request| {
            assert_eq!(authorization(&request), None, "{}", request.request_line);
            let line = request
                .request_line
                .rsplit_once(' ')
                .map(|(line, _version)| line.to_string())
                .unwrap_or(request.request_line);
            (line, request.body)
        })
        .collect()
}

fn open_pr(state: &str) -> Value {
    json!({
        "number": 7, "node_id": "PR_kwDOtest", "state": state, "merged": false,
        "html_url": "https://github.com/acme/widgets/pull/7",
        "head": {"sha": "a".repeat(40), "ref": "feature-x"},
        "base": {"ref": "main", "repo": {"default_branch": "main"}},
    })
}

#[test]
fn the_wasm_component_deletes_a_branch_with_a_bodiless_delete() {
    let fake = ScriptedGithub::start_raw(vec![
        (
            "HTTP/1.1 200 OK",
            "content-type: application/json\r\n".to_string(),
            json!({"default_branch": "main"}).to_string().into_bytes(),
        ),
        (
            "HTTP/1.1 200 OK",
            "content-type: application/json\r\n".to_string(),
            json!({"ref": "refs/heads/probe/ae30", "object": {"sha": "b".repeat(40)}})
                .to_string()
                .into_bytes(),
        ),
        ("HTTP/1.1 204 No Content", String::new(), Vec::new()),
    ]);
    let input = json!({"op": "branch_delete", "branch": "probe/ae30"}).to_string();
    let result = run_component(Some(&fake.endpoint), Some(ALL_GATES), &input);
    assert!(
        matches!(result.status, Status::Passed),
        "{}",
        result_text(&result)
    );
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    assert_eq!(
        data,
        json!({"ok": true, "branch": "probe/ae30", "deleted": true, "head_sha": "b".repeat(40)})
    );
    assert_eq!(
        calls_without_a_token(&fake),
        vec![
            ("GET /repos/acme/widgets".to_string(), Value::Null),
            (
                "GET /repos/acme/widgets/git/refs/heads/probe/ae30".to_string(),
                Value::Null
            ),
            (
                "DELETE /repos/acme/widgets/git/refs/heads/probe/ae30".to_string(),
                Value::Null
            ),
        ]
    );
    let delete = &fake.requests()[2];
    assert!(
        delete
            .headers
            .iter()
            .all(|(name, value)| name != "content-type"
                && (name != "content-length" || value == "0")),
        "{:?}",
        delete.headers
    );
}

#[test]
fn the_wasm_component_comments_on_and_closes_a_pr() {
    let comment = "Reversing this card.\n\n  - the probe failed  \n";
    let fake = ScriptedGithub::start(vec![
        ("HTTP/1.1 200 OK", open_pr("open")),
        (
            "HTTP/1.1 201 Created",
            json!({"html_url": "https://github.com/acme/widgets/pull/7#issuecomment-1"}),
        ),
        ("HTTP/1.1 200 OK", open_pr("closed")),
    ]);
    let input = json!({"op": "pr_close", "number": 7, "comment": comment}).to_string();
    let result = run_component(Some(&fake.endpoint), Some(ALL_GATES), &input);
    assert!(
        matches!(result.status, Status::Passed),
        "{}",
        result_text(&result)
    );
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    assert_eq!(data["state"], json!("closed"));
    assert_eq!(
        data["comment_url"],
        json!("https://github.com/acme/widgets/pull/7#issuecomment-1")
    );
    assert_eq!(
        calls_without_a_token(&fake),
        vec![
            ("GET /repos/acme/widgets/pulls/7".to_string(), Value::Null),
            (
                "POST /repos/acme/widgets/issues/7/comments".to_string(),
                json!({"body": comment})
            ),
            (
                "PATCH /repos/acme/widgets/pulls/7".to_string(),
                json!({"state": "closed"})
            ),
        ]
    );
}

#[test]
fn the_wasm_component_queues_a_pr_pinned_to_its_head() {
    let sha = "a".repeat(40);
    let fake = ScriptedGithub::start(vec![
        ("HTTP/1.1 200 OK", open_pr("open")),
        (
            "HTTP/1.1 200 OK",
            json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": {
                "position": 2, "state": "QUEUED", "enqueuedAt": "2026-12-17T10:00:00Z",
                "headCommit": {"oid": sha}}}}}),
        ),
    ]);
    let input = json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": sha}).to_string();
    let result = run_component(Some(&fake.endpoint), Some(ALL_GATES), &input);
    assert!(
        matches!(result.status, Status::Passed),
        "{}",
        result_text(&result)
    );
    let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
    assert_eq!(data["queued"], json!(true));
    assert_eq!(data["position"], json!(2));
    let calls = calls_without_a_token(&fake);
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0],
        ("GET /repos/acme/widgets/pulls/7".to_string(), Value::Null)
    );
    assert_eq!(calls[1].0, "POST /graphql");
    assert!(calls[1].1["query"]
        .as_str()
        .unwrap()
        .contains("enqueuePullRequest"));
    assert_eq!(
        calls[1].1["variables"],
        json!({"pullRequestId": "PR_kwDOtest", "expectedHeadOid": sha})
    );
}

#[test]
fn the_wasm_component_sends_nothing_for_a_close_delete_or_enqueue_no_gate_allows() {
    let fake = ScriptedGithub::start(vec![]);
    for (input, key) in [
        (
            json!({"op": "pr_close", "number": 7, "comment": "x"}),
            "allow_close_pr",
        ),
        (
            json!({"op": "branch_delete", "branch": "probe"}),
            "allow_delete_branch",
        ),
        (
            json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": "a".repeat(40)}),
            "allow_merge",
        ),
    ] {
        let result = run_component(Some(&fake.endpoint), Some(CONFIG), &input.to_string());
        let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
        assert_eq!(
            data["error_kind"],
            json!("operation_not_allowed"),
            "{input}"
        );
        assert!(
            data["message"].as_str().unwrap().contains(key),
            "{input}: {data}"
        );
    }
    assert!(fake.requests().is_empty(), "{:?}", fake.requests());
}

// ── branch_view and a leased push ────────────────────────────────────────────────────────────

const LEASE_NODE_ID: &str = "R_kgDOwidgets";

/// [`EchoGithub`]'s Git Data endpoints, plus `GET` of the repo with its `node_id`, exact
/// branch reads from a ref table, and GraphQL `updateRefs` applying its compare-and-swap: a
/// `beforeOid` the branch no longer holds is refused with HTTP 200, `errors` and a null
/// `updateRefs`, and moves nothing. Every request is recorded.
struct LeaseGithub {
    endpoint: String,
    refs: Arc<Mutex<std::collections::HashMap<String, String>>>,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl LeaseGithub {
    fn start(refs: &[(&str, &str)]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let refs = Arc::new(Mutex::new(
            refs.iter()
                .map(|(b, s)| (b.to_string(), s.to_string()))
                .collect::<std::collections::HashMap<_, _>>(),
        ));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (refs_thread, recorded) = (Arc::clone(&refs), Arc::clone(&requests));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                recorded.lock().unwrap().push(request.clone());
                let (status_line, body) = lease_handle(&request, &refs_thread);
                let response = format!(
                    "{status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        Self {
            endpoint,
            refs,
            requests,
        }
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    fn ref_of(&self, branch: &str) -> Option<String> {
        self.refs.lock().unwrap().get(branch).cloned()
    }
}

fn lease_handle(
    request: &Recorded,
    refs: &Arc<Mutex<std::collections::HashMap<String, String>>>,
) -> (&'static str, String) {
    let mut parts = request.request_line.split(' ');
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    if path == "/repos/acme/widgets" {
        return (
            "HTTP/1.1 200 OK",
            json!({"default_branch": "main", "node_id": LEASE_NODE_ID}).to_string(),
        );
    }
    if let Some(branch) = path.strip_prefix("/repos/acme/widgets/git/refs/heads/") {
        if method == "GET" {
            return match refs.lock().unwrap().get(branch) {
                Some(sha) => (
                    "HTTP/1.1 200 OK",
                    json!({"ref": format!("refs/heads/{branch}"), "object": {"sha": sha}})
                        .to_string(),
                ),
                None => (
                    "HTTP/1.1 404 Not Found",
                    json!({"message": "Not Found"}).to_string(),
                ),
            };
        }
    }
    if path == "/graphql" {
        let input = &request.body["variables"]["input"];
        assert_eq!(input["repositoryId"], json!(LEASE_NODE_ID));
        let update = &input["refUpdates"][0];
        let branch = update["name"]
            .as_str()
            .unwrap()
            .strip_prefix("refs/heads/")
            .unwrap()
            .to_string();
        let before = update["beforeOid"].as_str();
        let after = update["afterOid"].as_str().unwrap().to_string();
        let mut refs = refs.lock().unwrap();
        let holds = match (before, refs.get(&branch)) {
            (None, _) => true,
            (Some(before), None) => before == "0".repeat(40),
            (Some(before), Some(current)) => before == current,
        };
        if !holds {
            return (
                "HTTP/1.1 200 OK",
                json!({"data": {"updateRefs": null},
                       "errors": [{"message": format!("A ref update for {branch} failed")}]})
                .to_string(),
            );
        }
        refs.insert(branch, after);
        return (
            "HTTP/1.1 200 OK",
            json!({"data": {"updateRefs": {"clientMutationId": null}}}).to_string(),
        );
    }
    handle(request, "main", refs)
}

/// The fixture's C3 and its parent C2.
fn packed_clone_c3_and_c2() -> (String, String) {
    let c3 = "f310270529aa5bd40cc65dfba01b276bc296e087".to_string();
    let dir = fixture_dir("packed_clone");
    let store = tool_github::git::store::ObjectStore::open(&dir).unwrap();
    let commit = tool_github::git::object::parse_commit(&store.read(&c3).unwrap().content).unwrap();
    (c3, commit.parents[0].clone())
}

#[test]
fn the_wasm_component_views_a_branch_and_a_missing_one() {
    let (c3, _) = packed_clone_c3_and_c2();
    let fake = LeaseGithub::start(&[("feature", &c3), ("feature-x", &c3)]);
    for (branch, exists, head) in [("feature", true, json!(c3)), ("nope", false, Value::Null)] {
        let result = run_component(
            Some(&fake.endpoint),
            Some(CONFIG),
            &json!({"op": "branch_view", "branch": branch}).to_string(),
        );
        assert!(
            matches!(result.status, Status::Passed),
            "{:?}",
            result.summary
        );
        let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
        assert_eq!(
            data,
            json!({"ok": true, "branch": branch, "exists": exists, "head_sha": head})
        );
    }
    assert_eq!(fake.requests().len(), 2, "one GET per view");
}

#[test]
fn the_wasm_component_pushes_under_a_lease_that_holds() {
    let (c3, c2) = packed_clone_c3_and_c2();
    let fake = LeaseGithub::start(&[("feature-x", &c2)]);
    let input = json!({"op": "push", "head_sha": c3, "remote_branch": "feature-x",
                       "expected_remote_sha": c2});
    let result = run_component_in_dir(
        &fixture_dir("packed_clone"),
        Some(&fake.endpoint),
        Some(CONFIG),
        &input.to_string(),
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?} {:?}",
        result.summary,
        result.data
    );
    let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
    assert_eq!(data["previous_sha"], json!(c2));
    assert_eq!(fake.ref_of("feature-x"), Some(c3.clone()));
    let graphql: Vec<Recorded> = fake
        .requests()
        .into_iter()
        .filter(|r| r.request_line.starts_with("POST /graphql "))
        .collect();
    assert_eq!(graphql.len(), 1);
    assert_eq!(
        graphql[0].body["variables"]["input"]["refUpdates"][0]["beforeOid"],
        json!(c2)
    );
    assert!(!fake
        .requests()
        .iter()
        .any(|r| r.request_line.starts_with("PATCH ")));
}

#[test]
fn the_wasm_component_refuses_a_stale_lease_sending_no_post() {
    let (c3, c2) = packed_clone_c3_and_c2();
    let fake = LeaseGithub::start(&[("feature-x", &c2)]);
    let stale = "b".repeat(40);
    let input = json!({"op": "push", "head_sha": c3, "remote_branch": "feature-x",
                       "expected_remote_sha": stale});
    let result = run_component_in_dir(
        &fixture_dir("packed_clone"),
        Some(&fake.endpoint),
        Some(CONFIG),
        &input.to_string(),
    );
    let data: Value = serde_json::from_str(&result.data.unwrap()).unwrap();
    assert_eq!(data["error_kind"], json!("remote_moved"), "{data}");
    assert_eq!(data["remote_sha"], json!(c2));
    assert_eq!(data["expected_remote_sha"], json!(stale));
    let requests = fake.requests();
    assert!(
        requests
            .iter()
            .all(|r| !r.request_line.starts_with("POST ")),
        "{:?}",
        requests.iter().map(|r| &r.request_line).collect::<Vec<_>>()
    );
    assert_eq!(fake.ref_of("feature-x"), Some(c2));
}

// ── pr_upstream: calls on the repo the pinned one was forked from ───────────────────────────

const FORK_CONFIG: &str =
    r#"{"config_version":1,"repo":"forker/widgets","pr_upstream":"acme/widgets"}"#;

fn upstream_pr(head_repo: &str) -> Value {
    let mut pr = created_pr();
    pr["head"]["repo"] = json!({"full_name": head_repo});
    pr
}

fn request_lines(requests: &[Recorded]) -> Vec<&str> {
    requests
        .iter()
        .map(|request| request.request_line.trim_end_matches(" HTTP/1.1"))
        .collect()
}

#[test]
fn the_wasm_component_keeps_the_upstream_to_the_allowed_ops() {
    let call = |github: &ScriptedGithub, input: Value| {
        run_component(
            Some(&github.endpoint),
            Some(FORK_CONFIG),
            &input.to_string(),
        )
    };
    let error_kind = |result: &ToolResult| {
        let data: Value = serde_json::from_str(result.data.as_deref().unwrap()).unwrap();
        data["error_kind"].clone()
    };

    let github = ScriptedGithub::start(vec![(
        "HTTP/1.1 201 Created",
        upstream_pr("forker/widgets"),
    )]);
    let created = call(
        &github,
        json!({"op": "pr_create", "repo": "acme/widgets", "title": "t", "head": "topic",
            "base": "main"}),
    );
    assert!(
        matches!(created.status, Status::Passed),
        "{}",
        result_text(&created)
    );
    let sent = github.requests();
    assert_eq!(request_lines(&sent), ["POST /repos/acme/widgets/pulls"]);
    assert_eq!(sent[0].body["head"], json!("forker:topic"));

    let github = ScriptedGithub::start(vec![("HTTP/1.1 200 OK", upstream_pr("stranger/widgets"))]);
    let edited = call(
        &github,
        json!({"op": "pr_edit", "repo": "acme/widgets", "number": 9, "title": "t"}),
    );
    assert_eq!(error_kind(&edited), json!("repo_not_allowed"));
    assert_eq!(
        request_lines(&github.requests()),
        ["GET /repos/acme/widgets/pulls/9"]
    );

    let github = ScriptedGithub::start(vec![]);
    let pushed = call(
        &github,
        json!({"op": "push", "repo": "acme/widgets", "head_sha": "a".repeat(40),
            "remote_branch": "topic"}),
    );
    assert_eq!(error_kind(&pushed), json!("operation_not_allowed"));
    assert!(github.requests().is_empty());

    let storage = ScriptedGithub::start_raw(vec![(
        "HTTP/1.1 200 OK",
        "content-type: text/plain\r\n".to_string(),
        b"one\ntwo\n".to_vec(),
    )]);
    let location = format!("{}/blob/job-logs.txt?sig=SIGNED", storage.endpoint);
    let json_reply = |body: Value| {
        (
            "HTTP/1.1 200 OK",
            "content-type: application/json\r\n".to_string(),
            body.to_string().into_bytes(),
        )
    };
    let github = ScriptedGithub::start_raw(vec![
        json_reply(json!({"id": 70, "run_id": 7})),
        json_reply(json!({"id": 7, "head_repository": {"full_name": "forker/widgets"}})),
        (
            "HTTP/1.1 302 Found",
            format!("location: {location}\r\n"),
            Vec::new(),
        ),
    ]);
    let logged = call(
        &github,
        json!({"op": "job_log", "repo": "acme/widgets", "job_id": 70}),
    );
    assert!(
        matches!(logged.status, Status::Passed),
        "{}",
        result_text(&logged)
    );
    assert_eq!(
        request_lines(&github.requests()),
        [
            "GET /repos/acme/widgets/actions/jobs/70",
            "GET /repos/acme/widgets/actions/runs/7",
            "GET /repos/acme/widgets/actions/jobs/70/logs",
        ]
    );
    let fetched = storage.requests();
    assert_eq!(fetched.len(), 1);
    assert_eq!(authorization(&fetched[0]), None);
}
