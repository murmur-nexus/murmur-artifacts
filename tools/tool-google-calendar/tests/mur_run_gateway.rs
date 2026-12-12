//! The tool, the runtime's credential gateway and the control surface, proved against each
//! other under a real `mur run`.
//!
//! `calendar_ops.rs` and `wasm_component.rs` prove the tool sends no token. Only a launch
//! proves the rest: that a token a controller pipes into `mur control secret` while the
//! session runs is what the runtime attaches to the tool's one request, that it reaches the
//! upstream exactly once, and that it appears nowhere the tool, the model or the session could
//! see it — the workdir, the records directory, any file under the scratch home or project, or
//! any `mur` invocation's own output; that a call made before the controller supplies it
//! reaches nothing; and that an expired token comes back as `upstream_unauthorized`.
//!
//! Every test drives the real `mur` binary as a subprocess with `HOME` pointed at a scratch
//! directory. The token is never stored with `mur config set` and is removed from every child
//! environment: a name under `control.secrets` is only ever supplied over the control surface.
//! The tool and the Anthropic driver are built out of this workspace on every run; `mur` comes
//! from `MUR_BIN` or `PATH`, and a run that finds neither fails rather than skipping.
//!
//! They are `#[ignore]`d: a launch needs a `mur` carrying the control surface's secrets, which
//! the default `cargo test --workspace` has no reason to have.
//! `MUR_BIN=… cargo test -p tool-google-calendar --test mur_run_gateway -- --ignored` runs them.

use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex, Once},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};
use tempfile::TempDir;

const TOOL_CRATE: &str = "tools/tool-google-calendar";
const DRIVER_CRATE: &str = "drivers/driver-anthropic";
const TOOL_NAME: &str = "tool-google-calendar";
const SECRET: &str = "GOOGLE_CALENDAR_TOKEN";
const FAKE_TITLE: &str = "Fake Google event for the gateway probe";
const TIME_MIN: &str = "2026-12-12T00:00:00Z";
const TIME_MAX: &str = "2026-12-19T00:00:00Z";

// ── the runtime under test ───────────────────────────────────────────────────

/// The `mur` binary these tests launch: `MUR_BIN` when set, otherwise the first executable
/// `mur` on `PATH`. Panics when neither resolves: a suite that reports success having
/// launched nothing proves nothing.
fn mur_binary() -> PathBuf {
    if let Some(explicit) = std::env::var_os("MUR_BIN") {
        let path = PathBuf::from(explicit);
        assert!(
            is_executable(&path),
            "MUR_BIN names {}, which is not executable",
            path.display()
        );
        return path;
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path_var)
        .map(|dir| dir.join("mur"))
        .find(|candidate| is_executable(candidate))
        .unwrap_or_else(|| {
            panic!(
                "no `mur` binary: set MUR_BIN to one, or put it on PATH. These tests launch the \
                 runtime as a subprocess, so a missing binary is a failure rather than a skip. \
                 Build one with `cargo build -p murmur-cli` in a murmur checkout."
            )
        })
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// A `mur` invocation with the scratch `HOME` in place. The token's name is removed from the
/// environment, so the only way a value reaches the session is the control surface.
fn mur(home: &Path) -> Command {
    let mut command = Command::new(mur_binary());
    command.env("HOME", home).env_remove(SECRET);
    command
}

fn run_to_success(mut command: Command, what: &str) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|err| panic!("spawning `mur` for {what}: {err}"));
    assert!(
        output.status.success(),
        "{what} failed ({})\n--- stdout ---\n{}\n--- stderr ---\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Every `mur` invocation's output, so the marker scan can cover all of them.
type OutputLog = Arc<Mutex<Vec<Output>>>;

/// `mur control secret GOOGLE_CALENDAR_TOKEN`, the value on standard input, as a controller
/// runs it.
fn supply_secret(home: &Path, value: &str, log: &OutputLog) -> Output {
    let mut child = mur(home)
        .args(["control", "secret", SECRET])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawning `mur control secret`");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{value}\n").as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    log.lock().unwrap().push(output.clone());
    output
}

// ── building and packing ─────────────────────────────────────────────────────

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root().join("target"))
}

fn build_components() {
    static BUILD: Once = Once::new();
    BUILD.call_once(|| {
        let status = Command::new(env!("CARGO"))
            .current_dir(workspace_root())
            .args([
                "build",
                "-p",
                "tool-google-calendar",
                "-p",
                "driver-anthropic",
                "--target",
                "wasm32-wasip2",
                "--release",
            ])
            .status()
            .expect("failed to spawn `cargo build` for the wasm components");
        assert!(
            status.success(),
            "cargo build of the wasm components failed"
        );
    });
}

/// A top-level scalar in an artifact's `murmur.yaml`, by line scan.
fn manifest_field(manifest: &str, key: &str) -> String {
    let prefix = format!("{key}:");
    manifest
        .lines()
        .find(|line| line.starts_with(&prefix))
        .map(|line| line[prefix.len()..].trim().trim_matches('"').to_string())
        .unwrap_or_else(|| panic!("no top-level `{key}:` in murmur.yaml"))
}

struct Artifact {
    name: String,
    version: String,
    zip: PathBuf,
}

impl Artifact {
    /// How the capsule names it: an artifact installed from a `.mur.zip` file is `local/<name>`.
    fn reference(&self) -> String {
        format!("local/{}", self.name)
    }
}

/// Pack a crate's own `murmur.yaml` and component with `scripts/package-artifact.sh`, the
/// `mur build` packing the release runs, so the launch reads the real `upstream_auth:` block and
/// `input_schema`.
fn pack(out_dir: &Path, crate_dir: &str) -> Artifact {
    build_components();
    let crate_path = workspace_root().join(crate_dir);
    let manifest = fs::read_to_string(crate_path.join("murmur.yaml")).unwrap();
    let name = manifest_field(&manifest, "name");
    let version = manifest_field(&manifest, "version");
    let wasm = target_dir()
        .join("wasm32-wasip2/release")
        .join(format!("{}.wasm", name.replace('-', "_")));
    assert!(
        wasm.exists(),
        "{} not found after a successful build",
        wasm.display()
    );
    let zip = out_dir.join(format!("{name}-{version}.mur.zip"));
    let status = Command::new("bash")
        .arg(workspace_root().join("scripts/package-artifact.sh"))
        .arg(&crate_path)
        .arg(out_dir)
        .arg("--payload")
        .arg(&wasm)
        .env("MUR_BIN", mur_binary())
        .stdout(Stdio::null())
        .status()
        .expect("failed to spawn scripts/package-artifact.sh");
    assert!(
        status.success() && zip.is_file(),
        "packing {name}-{version}.mur.zip failed"
    );
    Artifact { name, version, zip }
}

// ── staging ──────────────────────────────────────────────────────────────────

struct Staging {
    home: Arc<TempDir>,
    project: TempDir,
    tool: Artifact,
    driver: Artifact,
    marker: String,
    log: OutputLog,
    _artifacts: TempDir,
}

impl Staging {
    fn manifest(&self) -> PathBuf {
        self.project.path().join("murmur.yaml")
    }

    /// Write the capsule manifest. The driver's entry carries its own gateway to the scripted
    /// LLM; the tool's carries one to the fake Google keyed by `${GOOGLE_CALENDAR_TOKEN}`, and
    /// its direct egress is `allow: []`, so the gateway is its only way out. `control:` is a
    /// top-level key naming the token, so the session launches without a value and only a
    /// controller supplies one.
    fn write_manifest(&self, llm: &str, google: &str) {
        let (tool, driver) = (&self.tool, &self.driver);
        fs::write(
            self.manifest(),
            format!(
                "name: google-calendar-gateway-proof\nversion: 0.1.0\nartifacts:\n\
                 \x20 - name: {}\n    version: {}\n    runtime: driver\n    gateway:\n      \
                 endpoint: {llm}\n      api_key: test-key\n\
                 \x20 - name: {}\n    version: {}\n    runtime: tool\n    gateway:\n      \
                 endpoint: {google}\n      api_key: ${{{SECRET}}}\n    capabilities:\n      \
                 network:\n        allow: []\n\
                 inference:\n  transport: http\n  model: test-model\n  max_tokens: 1024\n  \
                 driver:\n    artifact: {}\n\
                 control:\n  secrets: [{SECRET}]\n",
                driver.reference(),
                driver.version,
                tool.reference(),
                tool.version,
                driver.reference()
            ),
        )
        .unwrap();
    }
}

fn random_marker() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("gcal-probe-{:x}{:x}", nanos, std::process::id())
}

fn stage() -> Staging {
    let artifacts = tempfile::tempdir().unwrap();
    let tool = pack(artifacts.path(), TOOL_CRATE);
    let driver = pack(artifacts.path(), DRIVER_CRATE);
    let staging = Staging {
        home: Arc::new(tempfile::tempdir().unwrap()),
        project: tempfile::tempdir().unwrap(),
        tool,
        driver,
        marker: random_marker(),
        log: OutputLog::default(),
        _artifacts: artifacts,
    };
    staging.write_manifest("http://127.0.0.1:1", "http://127.0.0.1:1");

    for artifact in [&staging.driver, &staging.tool] {
        let mut publish = mur(staging.home.path());
        publish.arg("publish").arg(&artifact.zip);
        let output = run_to_success(publish, &format!("publishing {}", artifact.name));
        staging.log.lock().unwrap().push(output);

        let mut install = mur(staging.home.path());
        install
            .current_dir(staging.project.path())
            .arg("install")
            .arg(&artifact.zip);
        let output = run_to_success(install, &format!("installing {}", artifact.name));
        staging.log.lock().unwrap().push(output);
    }
    staging
}

/// One finished `mur run`, and the directories its `--verbose` startup lines named.
struct Session {
    output: Output,
    workdir: PathBuf,
    /// The session's records directory, holding its `trace.jsonl`.
    records: PathBuf,
}

/// The path a `--verbose` startup line `<label><path>` names, if stdout has that line.
fn startup_path(stdout: &str, label: &str) -> Option<PathBuf> {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(label))
        .map(|path| PathBuf::from(path.trim()))
}

/// Run one task to completion; return its output and the session workdir and records
/// directory it reported.
fn run_session(staging: &Staging) -> Session {
    let mut command = mur(staging.home.path());
    command.current_dir(staging.project.path()).args([
        "run",
        "--manifest",
        staging.manifest().to_str().unwrap(),
        "--task",
        "list my events for the coming week",
        "--verbose",
    ]);
    let output = run_to_success(command, "the session");
    staging.log.lock().unwrap().push(output.clone());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let workdir = startup_path(&stdout, "workdir: ")
        .unwrap_or_else(|| panic!("no 'workdir: ' line in stdout:\n{stdout}"));
    let records = startup_path(&stdout, "records: ")
        .unwrap_or_else(|| panic!("no 'records: ' line in stdout:\n{stdout}"));
    Session {
        output,
        workdir,
        records,
    }
}

// ── the scripted LLM and the fake Google ─────────────────────────────────────

fn tool_use_response(tool_id: &str, input: Value) -> String {
    json!({
        "id": "msg_1", "type": "message", "role": "assistant", "model": "test-model",
        "content": [{"type": "tool_use", "id": tool_id, "name": TOOL_NAME, "input": input}],
        "stop_reason": "tool_use", "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    })
    .to_string()
}

fn end_turn_response() -> String {
    json!({
        "id": "msg_2", "type": "message", "role": "assistant", "model": "test-model",
        "content": [{"type": "text", "text": "done"}],
        "stop_reason": "end_turn", "stop_sequence": null,
        "usage": {"input_tokens": 1, "output_tokens": 1}
    })
    .to_string()
}

fn list_events_input() -> Value {
    json!({"op": "list_events", "time_min": TIME_MIN, "time_max": TIME_MAX})
}

/// One request a fake upstream received, headers lowercased.
#[derive(Debug, Clone)]
struct Recorded {
    request_line: String,
    headers: Vec<(String, String)>,
    body: String,
}

type Handler = Box<dyn Fn(usize, &Recorded) -> (u16, String) + Send + 'static>;

/// A loopback HTTP server answering request `n` with `handler(n, request)` and recording
/// every request it was sent.
struct Upstream {
    endpoint: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Upstream {
    fn with_handler(handler: Handler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            let mut index = 0;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                recorded.lock().unwrap().push(request.clone());
                let (status, body) = handler(index, &request);
                index += 1;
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

    /// Answers every request with `status` and `body`.
    fn answering(status: u16, body: String) -> Self {
        Self::with_handler(Box::new(move |_, _| (status, body.clone())))
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    fn bodies(&self) -> Vec<Value> {
        self.requests()
            .iter()
            .map(|r| serde_json::from_str(&r.body).unwrap_or(Value::Null))
            .collect()
    }
}

/// The scripted LLM: request 0 optionally supplies the token over the control surface, then
/// asks for `list_events`; every later request ends the turn.
fn scripted_llm(staging: &Staging, tool_id: &'static str, inject: bool) -> Upstream {
    let home = Arc::clone(&staging.home);
    let log = Arc::clone(&staging.log);
    let marker = staging.marker.clone();
    Upstream::with_handler(Box::new(move |index, _| {
        if index > 0 {
            return (200, end_turn_response());
        }
        if inject {
            let output = supply_secret(home.path(), &marker, &log);
            assert!(
                output.status.success(),
                "mur control secret failed ({})\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout),
                format!("secret: {SECRET}\nset:    yes (new)\n")
            );
        }
        (200, tool_use_response(tool_id, list_events_input()))
    }))
}

fn read_request(stream: &mut TcpStream) -> Option<Recorded> {
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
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
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn fake_events() -> String {
    json!({"kind": "calendar#events", "items": [{
        "id": "probe1",
        "summary": FAKE_TITLE,
        "start": {"dateTime": "2026-12-13T09:00:00Z"},
        "end": {"dateTime": "2026-12-13T10:00:00Z"}
    }]})
    .to_string()
}

// ── reading the tool result back ─────────────────────────────────────────────

const FENCE_CLOSE: &str = "</untrusted-content>";

/// What the untrusted fence wrapped, requiring that there was one naming `source`. Only the
/// final closer is stripped: the runtime neutralises any inner one.
fn unfence(text: &str, source: &str) -> String {
    let expected_open = format!("<untrusted-content source={source}>");
    let (open, body) = text
        .split_once('\n')
        .unwrap_or_else(|| panic!("a tool result must arrive fenced; got:\n{text}"));
    assert_eq!(
        open, expected_open,
        "the fence must name this tool; got:\n{text}"
    );
    body.strip_suffix(&format!("\n{FENCE_CLOSE}"))
        .unwrap_or_else(|| panic!("a fenced result must end at `{FENCE_CLOSE}`; got:\n{text}"))
        .to_string()
}

fn find_tool_result(requests: &[Value], tool_id: &str) -> Option<Value> {
    requests.iter().find_map(|request| {
        request
            .get("messages")?
            .as_array()?
            .iter()
            .find_map(|message| {
                (message.get("role")?.as_str()? == "user").then_some(())?;
                message
                    .get("content")?
                    .as_array()?
                    .iter()
                    .find_map(|block| {
                        (block.get("type")?.as_str()? == "tool_result"
                            && block.get("tool_use_id")?.as_str()? == tool_id)
                            .then(|| block.clone())
                    })
            })
    })
}

fn extract_result_text(tool_result: &Value) -> String {
    if let Some(text) = tool_result.get("content").and_then(Value::as_str) {
        return text.to_string();
    }
    tool_result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| {
            blocks.iter().find_map(|block| {
                (block.get("type").and_then(Value::as_str) == Some("text"))
                    .then(|| block.get("text").and_then(Value::as_str))
                    .flatten()
                    .map(str::to_string)
            })
        })
        .unwrap_or_default()
}

fn tool_result_text(llm: &Upstream, tool_id: &str) -> String {
    let block = find_tool_result(&llm.bodies(), tool_id)
        .unwrap_or_else(|| panic!("no tool_result posted for {tool_id}"));
    unfence(&extract_result_text(&block), &format!("tool:{TOOL_NAME}"))
}

fn tool_result_json(llm: &Upstream, tool_id: &str) -> Value {
    let text = tool_result_text(llm, tool_id);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// Every regular file under `root`, recursively.
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                files.push(entry.path());
            }
        }
    }
    files
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn trace_events(records: &Path) -> Vec<Value> {
    fs::read_to_string(records.join("trace.jsonl"))
        .unwrap_or_else(|err| panic!("no trace in {}: {err}", records.display()))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

// ── scenarios ────────────────────────────────────────────────────────────────

/// A token the controller pipes into `mur control secret` reaches Google exactly once,
/// attached by the runtime, and nowhere else.
#[test]
#[ignore = "launches the real mur binary; run with --ignored"]
fn the_controller_supplied_token_reaches_google_once_and_nowhere_else() {
    let staging = stage();
    let google = Upstream::answering(200, fake_events());
    let llm = scripted_llm(&staging, "toolu_gcal", true);
    staging.write_manifest(&llm.endpoint, &google.endpoint);

    let Session {
        output,
        workdir,
        records,
    } = run_session(&staging);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("status:  ok"), "{stdout}");

    let calls = google.requests();
    assert_eq!(
        calls.len(),
        1,
        "exactly one request reached Google: {calls:?}"
    );
    assert!(
        calls[0].request_line.starts_with(
            "GET /calendar/v3/calendars/primary/events?singleEvents=true&orderBy=startTime\
             &maxResults=10&timeMin="
        ),
        "{}",
        calls[0].request_line
    );
    let authorization: Vec<&str> = calls[0]
        .headers
        .iter()
        .filter(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(
        authorization,
        [format!("Bearer {}", staging.marker)],
        "exactly one, the runtime's"
    );
    println!(
        "authorization headers at the fake Google: {}",
        authorization.len()
    );

    let text = tool_result_text(&llm, "toolu_gcal");
    assert!(text.contains(&format!("[1] {FAKE_TITLE}\n")), "{text}");

    let events = trace_events(&records);
    let start = events
        .iter()
        .find(|event| event["event_type"] == "session_start")
        .expect("a session_start event");
    let gateway = start["gateways"]
        .as_array()
        .and_then(|gateways| {
            gateways
                .iter()
                .find(|gateway| gateway["artifact"] == json!(staging.tool.reference()))
        })
        .unwrap_or_else(|| panic!("no gateway for the tool in {}", start["gateways"]));
    assert_eq!(gateway["credential_source"], json!("injected"), "{gateway}");
    println!("session_start.gateways[tool]: {gateway}");

    // The marker must be in no `mur` invocation's output — the controller's included — in
    // nothing the model was sent, and in no file under the scratch home, the project, the
    // workdir or the records directory. There are no exemptions: the value is never on disk.
    let marker = staging.marker.as_bytes();
    let outputs = staging.log.lock().unwrap().clone();
    assert!(
        outputs.len() >= 6,
        "publish, install, control and run outputs"
    );
    for ran in &outputs {
        assert!(!contains(&ran.stdout, marker), "the token reached a stdout");
        assert!(!contains(&ran.stderr, marker), "the token reached a stderr");
    }
    for request in llm.requests() {
        assert!(
            !contains(request.body.as_bytes(), marker),
            "the token reached the model"
        );
    }
    assert!(
        workdir.is_dir(),
        "{} must be the workdir",
        workdir.display()
    );
    let trace = records.join("trace.jsonl");
    let files: BTreeSet<PathBuf> = [
        staging.project.path(),
        staging.home.path(),
        workdir.as_path(),
        records.as_path(),
    ]
    .into_iter()
    .flat_map(files_under)
    .collect();
    for file in &files {
        let bytes = fs::read(file).unwrap_or_default();
        assert!(
            !contains(&bytes, marker),
            "the token leaked into {}",
            file.display()
        );
    }
    assert!(
        files.contains(&trace),
        "the scan must include the session's own {} ({} files scanned)",
        trace.display(),
        files.len()
    );
    println!(
        "marker grep: 0 hits in {} files, including {}, and in {} mur outputs",
        files.len(),
        trace.display(),
        outputs.len()
    );
}

/// Before the controller supplies the token, the runtime refuses the tool's request inside the
/// gateway, nothing reaches Google, and the tool passes the runtime's reason on.
#[test]
#[ignore = "launches the real mur binary; run with --ignored"]
fn a_call_before_the_controller_supplies_the_token_sends_nothing() {
    let staging = stage();
    let google = Upstream::answering(200, fake_events());
    let llm = scripted_llm(&staging, "toolu_early", false);
    staging.write_manifest(&llm.endpoint, &google.endpoint);

    run_session(&staging);

    assert!(
        google.requests().is_empty(),
        "nothing may reach Google before the token is supplied"
    );
    let data = tool_result_json(&llm, "toolu_early");
    assert_eq!(data["error_kind"], json!("transport_error"), "{data}");
    let message = data["message"].as_str().unwrap();
    assert!(
        message.contains(SECRET) && message.contains("has not been injected"),
        "{message}"
    );
    println!("tool result before injection: {message}");
}

/// An expired token: Google answers `401`, the runtime does not resend an unchanged value, and
/// the tool says the token has probably expired.
#[test]
#[ignore = "launches the real mur binary; run with --ignored"]
fn an_expired_token_is_reported_as_upstream_unauthorized() {
    let staging = stage();
    let google = Upstream::answering(
        401,
        json!({"error": {"code": 401, "message": "Request had invalid authentication credentials.",
            "errors": [{"reason": "authError", "domain": "global"}], "status": "UNAUTHENTICATED"}})
        .to_string(),
    );
    let llm = scripted_llm(&staging, "toolu_expired", true);
    staging.write_manifest(&llm.endpoint, &google.endpoint);

    run_session(&staging);

    assert_eq!(
        google.requests().len(),
        1,
        "exactly one request reached Google"
    );
    let data = tool_result_json(&llm, "toolu_expired");
    assert_eq!(data["error_kind"], json!("upstream_unauthorized"), "{data}");
    assert_eq!(data["http_status"], json!(401));
    let message = data["message"].as_str().unwrap();
    assert!(message.contains("probably expired"), "{message}");
    println!("tool result on 401: {message}");
}
