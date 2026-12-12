//! Host-target integration test for the compiled `tool-google-calendar` **wasm32-wasip2
//! component**, run through Wasmtime with `wasi:http` linked.
//!
//! Three things can only be proved here and not by the host unit tests:
//!
//! * The component's `wasi:http` transport sends one real, bodiless `GET` to the address in
//!   `MURMUR_GATEWAY_ENDPOINT`, carrying no credential header of its own making.
//! * The gateway address is read out of the guest environment, and its absence — the
//!   variable unset, or set empty — fails closed with nothing sent.
//! * The guest's own clock supplies `timeMin` when the agent names none, and the workdir
//!   preopen at `.` is never written.
//!
//! The fake Google is a loopback `TcpListener` standing where the runtime's gateway would:
//! it records every request, headers and body included, and answers each with the scripted
//! status and body.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::Duration;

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

const FAKE_TITLE: &str = "Fake Google event for the component probe";

struct HostState {
    table: ResourceTable,
    wasi: WasiCtx,
    http: WasiHttpCtx,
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
            hooks: Default::default(),
        }
    }
}

static BUILD: Once = Once::new();

/// Path to the compiled component, building it if absent. `cargo test --workspace` (CI)
/// runs before the separate wasm build step, so the test cannot assume the artifact
/// already exists.
fn component_path() -> PathBuf {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../target"));
    let wasm = target.join("wasm32-wasip2/release/tool_google_calendar.wasm");

    BUILD.call_once(|| {
        let status = Command::new(env!("CARGO"))
            .args([
                "build",
                "-p",
                "tool-google-calendar",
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

/// Instantiate the component once and call `run`. `gateway` is the value of
/// `MURMUR_GATEWAY_ENDPOINT`, `None` leaving it unset; the workdir is preopened at `.`, and
/// must still be empty afterwards.
fn run_component(workdir: &Path, gateway: Option<&str>, data: &str) -> ToolResult {
    let mut engine_config = Config::new();
    engine_config.wasm_component_model(true);
    let engine = Engine::new(&engine_config).expect("engine");
    let component = Component::from_file(&engine, component_path()).expect("load component");

    let mut linker: Linker<HostState> = Linker::new(&engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker).expect("add wasi to linker");
    wasmtime_wasi_http::p2::add_only_http_to_linker_sync(&mut linker).expect("add wasi:http");

    let mut builder = WasiCtxBuilder::new();
    builder
        .preopened_dir(workdir, ".", DirPerms::all(), FilePerms::all())
        .expect("preopen");
    if let Some(gateway) = gateway {
        builder.env(tool_google_calendar::GATEWAY_ENDPOINT_ENV, gateway);
    }
    let mut store = Store::new(
        &engine,
        HostState {
            table: ResourceTable::new(),
            wasi: builder.build(),
            http: WasiHttpCtx::new(),
        },
    );
    let tool = Tool::instantiate(&mut store, &component, &linker).expect("instantiate");
    let input = ToolInput {
        data: Some(data.to_string()),
        log_path: None,
    };
    let result = tool
        .murmur_tool_run()
        .call_run(&mut store, &input)
        .expect("call run");
    assert!(
        result.attachments.is_empty(),
        "this tool attaches no image, so ToolResult.attachments is empty"
    );
    assert_eq!(result.data_path, None, "nothing is ever spilled");
    assert_eq!(
        std::fs::read_dir(workdir).unwrap().count(),
        0,
        "the tool writes nothing to the workdir"
    );
    result
}

/// One request as the fake saw it.
#[derive(Debug, Clone)]
struct Recorded {
    request_line: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// A loopback fake Google answering every request with `status` and `body`.
struct FakeGoogle {
    endpoint: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeGoogle {
    fn start(status: u16, body: String) -> Self {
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
                    "HTTP/1.1 {status} Scripted\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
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
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Recorded {
        request_line,
        headers,
        body,
    })
}

fn events_body() -> String {
    json!({"items": [{
        "id": "probe1",
        "summary": FAKE_TITLE,
        "start": {"dateTime": "2026-12-13T09:00:00Z"},
        "end": {"dateTime": "2026-12-13T10:00:00Z"}
    }]})
    .to_string()
}

fn data_of(result: &ToolResult) -> Value {
    serde_json::from_str(result.data.as_deref().unwrap()).unwrap()
}

#[test]
fn list_events_is_one_bodiless_get_to_the_gateway_carrying_no_credential() {
    let fake = FakeGoogle::start(200, events_body());
    let workdir = tempfile::tempdir().unwrap();
    let result = run_component(
        workdir.path(),
        Some(&fake.endpoint),
        r#"{"op":"list_events","time_min":"2026-12-12T00:00:00Z","time_max":"2026-12-19T00:00:00Z"}"#,
    );

    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    let data = result.data.unwrap();
    assert!(data.contains(&format!("[1] {FAKE_TITLE}\n")), "{data}");
    assert!(!result.truncated);

    let requests = fake.requests();
    assert_eq!(requests.len(), 1, "exactly one request");
    let request = &requests[0];
    assert_eq!(
        request.request_line,
        "GET /calendar/v3/calendars/primary/events?singleEvents=true&orderBy=startTime\
         &maxResults=10&timeMin=2026-12-12T00%3A00%3A00Z&timeMax=2026-12-19T00%3A00%3A00Z HTTP/1.1"
    );
    for forbidden in ["authorization", "x-api-key"] {
        assert!(
            !request.headers.iter().any(|(name, _)| name == forbidden),
            "the tool must send no {forbidden} header: {:?}",
            request.headers
        );
    }
    assert!(
        request
            .headers
            .iter()
            .any(|(name, value)| name == "accept" && value == "application/json"),
        "{:?}",
        request.headers
    );
    assert!(request.body.is_empty(), "a GET carries no body");
}

#[test]
fn get_event_encodes_the_calendar_and_event_in_the_path() {
    let fake = FakeGoogle::start(200, json!({"id": "e 1", "summary": FAKE_TITLE}).to_string());
    let workdir = tempfile::tempdir().unwrap();
    let result = run_component(
        workdir.path(),
        Some(&fake.endpoint),
        r#"{"op":"get_event","calendar_id":"team#x@group.calendar.google.com","event_id":"e 1"}"#,
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].request_line,
        "GET /calendar/v3/calendars/team%23x%40group.calendar.google.com/events/e%201 HTTP/1.1"
    );
}

#[test]
fn list_events_without_time_min_sends_the_guests_now() {
    let fake = FakeGoogle::start(200, events_body());
    let workdir = tempfile::tempdir().unwrap();
    let result = run_component(
        workdir.path(),
        Some(&fake.endpoint),
        r#"{"op":"list_events"}"#,
    );
    assert!(
        matches!(result.status, Status::Passed),
        "{:?}",
        result.summary
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    let line = &requests[0].request_line;
    let time_min = line
        .split("&timeMin=")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_else(|| panic!("no timeMin in {line}"));
    assert!(time_min.ends_with('Z'), "{time_min}");
    assert!(time_min.starts_with("20"), "{time_min}");
    assert!(result.data.unwrap().contains(" (now) to open end"));
}

#[test]
fn an_unset_or_empty_gateway_is_refused_with_nothing_sent() {
    let fake = FakeGoogle::start(200, events_body());
    for gateway in [None, Some("")] {
        let workdir = tempfile::tempdir().unwrap();
        let result = run_component(workdir.path(), gateway, r#"{"op":"list_calendars"}"#);
        assert!(matches!(result.status, Status::Error));
        assert_eq!(
            data_of(&result)["error_kind"],
            json!("gateway_missing"),
            "{gateway:?}"
        );
    }
    assert!(fake.requests().is_empty(), "nothing may reach the upstream");
}

#[test]
fn a_401_is_upstream_unauthorized() {
    let fake = FakeGoogle::start(
        401,
        json!({"error": {"code": 401, "message": "Request had invalid authentication credentials.",
            "errors": [{"reason": "authError"}], "status": "UNAUTHENTICATED"}})
        .to_string(),
    );
    let workdir = tempfile::tempdir().unwrap();
    let result = run_component(
        workdir.path(),
        Some(&fake.endpoint),
        r#"{"op":"list_calendars"}"#,
    );
    assert!(matches!(result.status, Status::Error));
    let data = data_of(&result);
    assert_eq!(data["error_kind"], json!("upstream_unauthorized"));
    assert!(data["message"]
        .as_str()
        .unwrap()
        .contains("probably expired"));
    assert_eq!(fake.requests().len(), 1);
}
