//! Helpers shared by the host-target test files: the system `git` run in isolation, and a fake
//! GitHub serving its read API from a real repository. Each `tests/*.rs` file is its own crate
//! and declares this module `pub mod common;`, so a helper one file does not use is still
//! exported rather than dead.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use tempfile::TempDir;

use tool_github::git::date::{to_iso8601, Identity};
use tool_github::git::object::{parse_commit, parse_tree, ObjectKind};
use tool_github::git::store::ObjectStore;
use tool_github::ops::{HttpReply, Transport};

// ── the system git, isolated ─────────────────────────────────────────────────

/// The identity every commit is made with, so its SHA is the same on every run and in every
/// clone.
pub const IDENTITY_NAME: &str = "Test";
pub const IDENTITY_EMAIL: &str = "test@example.com";

const MISSING_GIT: &str = "These tests build their repositories, shallow clones included, with \
                           the git CLI at test time, so a missing git is a failure, not a skip.";

/// The system `git`, run with a scratch `HOME`, no system or global config, signing off and
/// `file://` clones allowed.
pub struct Git {
    home: TempDir,
}

impl Default for Git {
    fn default() -> Self {
        Self::new()
    }
}

impl Git {
    pub fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
        }
    }

    /// `git <args>` in `dir`; with a `date`, committed and authored as [`IDENTITY_NAME`] at it.
    fn command(&self, dir: &Path, args: &[&str], date: Option<&str>) -> Command {
        let mut command = Command::new("git");
        command
            .current_dir(dir)
            .env("HOME", self.home.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args);
        if let Some(date) = date {
            command
                .env("GIT_AUTHOR_NAME", IDENTITY_NAME)
                .env("GIT_AUTHOR_EMAIL", IDENTITY_EMAIL)
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_NAME", IDENTITY_NAME)
                .env("GIT_COMMITTER_EMAIL", IDENTITY_EMAIL)
                .env("GIT_COMMITTER_DATE", date);
        }
        command
    }

    fn spawn(&self, dir: &Path, args: &[&str], date: Option<&str>) -> std::process::Output {
        self.command(dir, args, date)
            .output()
            .unwrap_or_else(|err| panic!("could not run the system `git` ({err}). {MISSING_GIT}"))
    }

    /// Run `git <args>` in `dir`; panic with its output unless it succeeds. Returns stdout,
    /// trimmed.
    pub fn run(&self, dir: &Path, args: &[&str]) -> String {
        self.run_with_date(dir, args, None)
    }

    /// [`Git::run`] with the fixed identity at `date` when one is given.
    pub fn run_with_date(&self, dir: &Path, args: &[&str], date: Option<&str>) -> String {
        let output = self.spawn(dir, args, date);
        assert!(
            output.status.success(),
            "git {args:?} in {} failed ({})\n--- stdout ---\n{}\n--- stderr ---\n{}",
            dir.display(),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// `git <args>` in `dir`: whether it succeeded, and its stdout and stderr together.
    pub fn output(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        let output = self.spawn(dir, args, None);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), text)
    }

    /// Whether `git <args>` in `dir` exits zero.
    pub fn succeeds(&self, dir: &Path, args: &[&str]) -> bool {
        self.spawn(dir, args, None).status.success()
    }

    /// Commit everything staged in `dir` as `message` at `date`; return the new commit's SHA.
    pub fn commit(&self, dir: &Path, message: &str, date: &str) -> String {
        self.run_with_date(dir, &["commit", "-q", "-m", message], Some(date));
        self.run(dir, &["rev-parse", "HEAD"])
    }
}

// ── a fake GitHub reading a source repository ────────────────────────────────

/// A fake GitHub for `acme/widgets` answering from the objects of the git dir `source`, in the
/// shapes GitHub uses: GraphQL history depth first from the asked oid, `page` commits at most
/// (GitHub's is 100), messages without their trailing newline, a signed commit split into
/// signature and payload; REST trees with directories as `040000`; blobs as newline-wrapped
/// base64.
pub struct Mirror {
    pub source: PathBuf,
    /// Branch name to tip sha; `main` is GitHub's default branch.
    pub refs: HashMap<String, String>,
    pub page: usize,
    /// Blob shas whose content is served altered, as a response that must not be written.
    pub tampered: Vec<String>,
    /// `(method, path)` of every request, in order.
    pub requests: RefCell<Vec<(String, String)>>,
    /// The `oid` of each GraphQL history query, in order.
    pub oids: RefCell<Vec<String>>,
}

impl Mirror {
    /// A mirror of `source` whose `main` is at `main`.
    pub fn new(source: PathBuf, main: &str) -> Self {
        Self {
            source,
            refs: HashMap::from([("main".to_string(), main.to_string())]),
            page: 100,
            tampered: Vec::new(),
            requests: RefCell::new(Vec::new()),
            oids: RefCell::new(Vec::new()),
        }
    }

    /// The source's object `sha`.
    pub fn read(&self, sha: &str) -> (ObjectKind, Vec<u8>) {
        let raw = ObjectStore::open(&self.source).unwrap().read(sha).unwrap();
        (raw.kind, raw.content)
    }

    fn commit_node(&self, sha: &str) -> Value {
        let (_, content) = self.read(sha);
        let commit = parse_commit(&content).unwrap();
        let text = String::from_utf8(content).unwrap();
        let signature = text.find("\ngpgsig ").map(|start| {
            let (headers, message) = text.split_once("\n\n").unwrap();
            let armor: Vec<&str> = headers[start + 1..]
                .split('\n')
                .enumerate()
                .map(|(i, line)| {
                    if i == 0 {
                        line.strip_prefix("gpgsig ").unwrap()
                    } else {
                        line.strip_prefix(' ').unwrap()
                    }
                })
                .collect();
            json!({
                "signature": format!("{}\n", armor.join("\n")),
                "payload": format!("{}\n\n{message}", &headers[..start]),
            })
        });
        let identity =
            |id: &Identity| json!({"name": id.name, "email": id.email, "date": to_iso8601(id)});
        json!({
            "oid": sha,
            "message": commit.message.strip_suffix('\n').unwrap_or(&commit.message),
            "tree": {"oid": commit.tree},
            "parents": {"nodes": commit.parents.iter().map(|p| json!({"oid": p})).collect::<Vec<_>>()},
            "author": identity(&commit.author),
            "committer": identity(&commit.committer),
            "signature": signature,
        })
    }

    fn history(&self, tip: &str) -> Vec<Value> {
        let mut nodes = Vec::new();
        let mut stack = vec![tip.to_string()];
        let mut seen = HashSet::new();
        while let Some(sha) = stack.pop() {
            if nodes.len() == self.page || !seen.insert(sha.clone()) {
                continue;
            }
            let (_, content) = self.read(&sha);
            stack.extend(parse_commit(&content).unwrap().parents);
            nodes.push(self.commit_node(&sha));
        }
        nodes
    }

    /// The tree and blob shas requested, in no particular order.
    pub fn contents_requested(&self) -> BTreeSet<String> {
        self.requests
            .borrow()
            .iter()
            .filter_map(|(_, path)| {
                path.strip_prefix("/repos/acme/widgets/git/trees/")
                    .or_else(|| path.strip_prefix("/repos/acme/widgets/git/blobs/"))
                    .map(str::to_string)
            })
            .collect()
    }
}

impl Transport for Mirror {
    fn request(
        &mut self,
        method: &str,
        path: &str,
        _headers: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        self.requests
            .borrow_mut()
            .push((method.to_string(), path.to_string()));
        let reply = |status: u16, body: Value| HttpReply {
            status,
            location: None,
            body: body.to_string().into_bytes(),
        };

        if path == "/repos/acme/widgets" {
            return Ok(reply(200, json!({"default_branch": "main"})));
        }
        if let Some(branch) = path.strip_prefix("/repos/acme/widgets/git/refs/heads/") {
            return Ok(match self.refs.get(branch) {
                Some(sha) => reply(200, json!({"object": {"sha": sha}})),
                None => reply(404, json!({"message": "Not Found"})),
            });
        }
        if path == "/graphql" {
            let oid = body.unwrap()["variables"]["oid"]
                .as_str()
                .unwrap()
                .to_string();
            self.oids.borrow_mut().push(oid.clone());
            let nodes = self.history(&oid);
            return Ok(reply(
                200,
                json!({"data": {"repository": {"object": {"history": {"nodes": nodes}}}}}),
            ));
        }
        if let Some(sha) = path.strip_prefix("/repos/acme/widgets/git/trees/") {
            let (_, content) = self.read(sha);
            let entries: Vec<Value> = parse_tree(&content)
                .unwrap()
                .into_iter()
                .map(|e| json!({"path": e.name, "mode": e.api_mode(), "type": e.api_type(), "sha": e.sha}))
                .collect();
            return Ok(reply(
                200,
                json!({"sha": sha, "tree": entries, "truncated": false}),
            ));
        }
        if let Some(sha) = path.strip_prefix("/repos/acme/widgets/git/blobs/") {
            let (_, mut content) = self.read(sha);
            if self.tampered.iter().any(|t| t == sha) {
                content.push(b'!');
            }
            return Ok(reply(
                200,
                json!({"sha": sha, "content": wrapped_base64(&content), "encoding": "base64"}),
            ));
        }
        Ok(reply(
            404,
            json!({"message": format!("unhandled {method} {path}")}),
        ))
    }
}

/// `bytes` as base64 in lines of 60 characters, each ending in a newline, as GitHub sends a
/// blob.
pub fn wrapped_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                TABLE[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out.as_bytes()
        .chunks(60)
        .map(|line| format!("{}\n", std::str::from_utf8(line).unwrap()))
        .collect()
}
