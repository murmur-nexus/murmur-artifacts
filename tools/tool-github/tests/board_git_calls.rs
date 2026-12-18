//! Host-target scenario tests for the git calls a board makes against GitHub, each made through
//! this tool instead: `branch_view` for `git ls-remote`, `fetch {number}` for
//! `git fetch origin refs/pull/N/head`, `push` with `expected_remote_sha` for
//! `git push --force-with-lease`, and `fetch` with `depth` into a `git init` folder for
//! `git clone --depth N`.
//!
//! The fake GitHub, [`Hub`], serves a source repository the system `git` builds at test time
//! (fixed identities and dates, so every SHA is the same on every run): the repo with its
//! `node_id`, branch refs from a mutable table (a 404, or GitHub's 200 array of prefix matches
//! when no ref matches exactly), pull requests, GraphQL commit history and `updateRefs` with its
//! compare-and-swap, trees, blobs, and the Git Data create endpoints, which recompute real git
//! ids. It records every request. A missing `git` is a failure, not a skip.
//!
//! The system `git` and the blob encoding come from `tests/common`. The fake recomputes git ids
//! for the create endpoints with its own SHA-1, base64 and date code rather than the crate's,
//! so a push is checked against an independent reckoning of each id.

pub mod common;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tempfile::TempDir;

use common::Git;

use tool_github::git::date::to_iso8601;
use tool_github::git::object::{parse_commit, parse_tree};
use tool_github::git::store::ObjectStore;
use tool_github::ops::{self, HttpReply, Response, Transport};

const C: &str = r#"{"config_version":1,"repo":"o/n"}"#;
const F: &str = r#"{"config_version":1,"repo":"o/n","allow_force_push":true}"#;
const ZEROS: &str = "0000000000000000000000000000000000000000";
const NODE_ID: &str = "R_kgDOtestrepo";

// ── the system git, isolated ─────────────────────────────────────────────────

/// What these scenarios need from [`Git`] beyond `tests/common`.
trait GitExt {
    /// Write `file` with `text`, stage everything, and commit as `message` at the `n`th fixed
    /// date; return the new commit's SHA.
    fn commit_file(&self, dir: &Path, file: &str, text: &str, message: &str, n: u32) -> String;
    /// `git <args>`'s stdout as non-empty lines.
    fn lines(&self, dir: &Path, args: &[&str]) -> Vec<String>;
    /// `git fsck --connectivity-only` passes and reports nothing missing or broken.
    fn assert_fsck_clean(&self, dir: &Path);
}

impl GitExt for Git {
    fn commit_file(&self, dir: &Path, file: &str, text: &str, message: &str, n: u32) -> String {
        let path = dir.join(file);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
        self.run(dir, &["add", "-A"]);
        self.commit(dir, message, &date(n))
    }

    fn lines(&self, dir: &Path, args: &[&str]) -> Vec<String> {
        let out = self.run(dir, args);
        out.lines()
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn assert_fsck_clean(&self, dir: &Path) {
        let (ok, out) = self.output(dir, &["fsck", "--connectivity-only"]);
        assert!(ok, "fsck failed in {}:\n{out}", dir.display());
        assert!(
            !out.contains("missing") && !out.contains("broken link"),
            "fsck in {}:\n{out}",
            dir.display()
        );
    }
}

fn date(n: u32) -> String {
    format!("{} +0000", 1_600_000_000 + u64::from(n) * 60)
}

/// The sorted lines of `<repo>/.git/shallow`, empty when it is absent.
fn shallow_lines(repo: &Path) -> Vec<String> {
    let mut lines: Vec<String> = fs::read_to_string(repo.join(".git/shallow"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    lines.sort();
    lines
}

// ── the source repositories ──────────────────────────────────────────────────

/// `main` at `c5` (`c1`…`c5`), `feature` at `f2` (`f1`, `f2` on `c5`), `feature-x` at `fx`, an
/// unrelated branch `moved` at `x1`, and a fork pull request's head `p8` reachable only from
/// `refs/pull/8/head`.
struct Board {
    dir: TempDir,
    c: Vec<String>,
    f1: String,
    f2: String,
    fx: String,
    x1: String,
    p8: String,
}

fn build_board(git: &Git) -> Board {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git.run(root, &["init", "-q"]);
    let mut c = Vec::new();
    for i in 1..=5u32 {
        c.push(git.commit_file(
            root,
            if i == 2 { "dir/b.txt" } else { "a.txt" },
            &format!("c{i}\n"),
            &format!("c{i}"),
            i,
        ));
    }
    git.run(root, &["checkout", "-q", "-b", "feature"]);
    let f1 = git.commit_file(root, "f.txt", "f1\n", "f1", 11);
    let f2 = git.commit_file(root, "dir/f.txt", "f2\n", "f2", 12);
    git.run(root, &["checkout", "-q", "-b", "feature-x", &c[4]]);
    let fx = git.commit_file(root, "x.txt", "fx\n", "fx", 13);
    git.run(root, &["checkout", "-q", "-b", "moved", &c[4]]);
    let x1 = git.commit_file(root, "moved.txt", "x1\n", "x1", 14);
    git.run(root, &["checkout", "-q", "-b", "fork", &f2]);
    let p8 = git.commit_file(root, "fork.txt", "p8\n", "p8 from a fork", 15);
    git.run(root, &["update-ref", "refs/pull/8/head", &p8]);
    git.run(root, &["checkout", "-q", "main"]);
    git.run(root, &["branch", "-q", "-D", "fork"]);
    Board {
        dir,
        c,
        f1,
        f2,
        fx,
        x1,
        p8,
    }
}

impl Board {
    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn c5(&self) -> &str {
        &self.c[4]
    }

    /// A fake GitHub holding this board: `main`, `feature`, `feature-x`, PR 7 (head `f2`) and
    /// PR 8 (head `p8`, from the fork `someone/n`).
    fn hub(&self) -> Hub {
        let mut hub = Hub::new(self.root());
        hub.set_ref("main", self.c5());
        hub.set_ref("feature", &self.f2);
        hub.set_ref("feature-x", &self.fx);
        hub.prs
            .insert(7, (self.f2.clone(), "feature".into(), "o/n".into()));
        hub.prs
            .insert(8, (self.p8.clone(), "patch".into(), "someone/n".into()));
        hub
    }

    /// A clone of `branch` only, in `<work>/clone`; returns the work folder and the clone. A
    /// `file://` URL, so the clone holds only that branch's objects rather than hard links to
    /// the whole source store.
    fn clone_branch(&self, git: &Git, branch: &str) -> (TempDir, PathBuf) {
        let work = tempfile::tempdir().unwrap();
        let clone = work.path().join("clone");
        let url = format!("file://{}", self.root().display());
        git.run(
            work.path(),
            &[
                "clone",
                "-q",
                "--single-branch",
                "--branch",
                branch,
                &url,
                "clone",
            ],
        );
        (work, clone)
    }
}

/// `main`: `c1`…`c7`, then `c8`, `c9` on it and a side branch `s1`, `s2` from `c7`, joined by
/// the `--no-ff` merge `M` (parents `c9`, `s2`) at the tip.
struct Merged {
    dir: TempDir,
    c: Vec<String>,
    s1: String,
    s2: String,
    m: String,
}

fn build_merged(git: &Git) -> Merged {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git.run(root, &["init", "-q"]);
    let mut c = Vec::new();
    for i in 1..=7u32 {
        c.push(git.commit_file(
            root,
            &format!("d{}/m.txt", i % 3),
            &format!("c{i}\n"),
            &format!("c{i}"),
            i,
        ));
    }
    git.run(root, &["checkout", "-q", "-b", "side"]);
    let s1 = git.commit_file(root, "side/s.txt", "s1\n", "s1", 8);
    let s2 = git.commit_file(root, "side/t.txt", "s2\n", "s2", 9);
    git.run(root, &["checkout", "-q", "main"]);
    c.push(git.commit_file(root, "main8.txt", "c8\n", "c8", 10));
    c.push(git.commit_file(root, "main9.txt", "c9\n", "c9", 11));
    git.run_with_date(
        root,
        &["merge", "-q", "--no-ff", "-m", "M", "side"],
        Some(&date(12)),
    );
    let m = git.run(root, &["rev-parse", "HEAD"]);
    git.run(root, &["branch", "-q", "at-c8", &c[7]]);
    Merged { dir, c, s1, s2, m }
}

// ── the fake GitHub ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    path: String,
    body: Option<Value>,
}

struct Hub {
    source: PathBuf,
    refs: RefCell<BTreeMap<String, String>>,
    /// Pull requests: number → (head sha, head ref, head repo).
    prs: HashMap<u64, (String, String, String)>,
    /// Commits created through the fake, with their parents.
    created: RefCell<HashMap<String, Vec<String>>>,
    /// Blob shas served with one byte appended.
    tampered: Vec<String>,
    /// After the first GET of this branch's ref, move it to this sha.
    move_after_read: RefCell<Option<(String, String)>>,
    /// Refuse every `updateRefs` with this message, moving nothing.
    refuse_update: Option<String>,
    requests: RefCell<Vec<Recorded>>,
}

impl Hub {
    fn new(repo: &Path) -> Self {
        Self {
            source: repo.join(".git"),
            refs: RefCell::new(BTreeMap::new()),
            prs: HashMap::new(),
            created: RefCell::new(HashMap::new()),
            tampered: Vec::new(),
            move_after_read: RefCell::new(None),
            refuse_update: None,
            requests: RefCell::new(Vec::new()),
        }
    }

    fn set_ref(&mut self, branch: &str, sha: &str) {
        self.refs
            .borrow_mut()
            .insert(branch.to_string(), sha.to_string());
    }

    fn ref_of(&self, branch: &str) -> Option<String> {
        self.refs.borrow().get(branch).cloned()
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.borrow().clone()
    }

    fn posts(&self) -> Vec<Recorded> {
        self.requests()
            .into_iter()
            .filter(|r| r.method == "POST")
            .collect()
    }

    fn graphql_mutations(&self) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| r.path == "/graphql")
            .filter_map(|r| r.body)
            .filter(|b| b["query"].as_str().unwrap().contains("updateRefs"))
            .collect()
    }

    /// The tree and blob shas the tool asked for.
    fn content_requests(&self) -> Vec<String> {
        self.requests()
            .into_iter()
            .filter_map(|r| {
                r.path
                    .strip_prefix("/repos/o/n/git/trees/")
                    .or_else(|| r.path.strip_prefix("/repos/o/n/git/blobs/"))
                    .map(str::to_string)
            })
            .collect()
    }

    fn read(&self, sha: &str) -> Option<(String, Vec<u8>)> {
        let store = ObjectStore::open(&self.source).unwrap();
        store
            .read(sha)
            .ok()
            .map(|raw| (raw.kind.as_str().to_string(), raw.content))
    }

    fn parents(&self, sha: &str) -> Option<Vec<String>> {
        if let Some(parents) = self.created.borrow().get(sha) {
            return Some(parents.clone());
        }
        self.read(sha)
            .filter(|(kind, _)| kind == "commit")
            .map(|(_, content)| parse_commit(&content).unwrap().parents)
    }

    fn is_ancestor(&self, ancestor: &str, of: &str) -> bool {
        let mut stack = vec![of.to_string()];
        let mut seen = HashSet::new();
        while let Some(sha) = stack.pop() {
            if sha == ancestor {
                return true;
            }
            if seen.insert(sha.clone()) {
                stack.extend(self.parents(&sha).unwrap_or_default());
            }
        }
        false
    }

    fn commit_node(&self, sha: &str) -> Value {
        let (_, content) = self.read(sha).unwrap();
        let commit = parse_commit(&content).unwrap();
        let identity = |id: &tool_github::git::date::Identity| json!({"name": id.name, "email": id.email, "date": to_iso8601(id)});
        json!({
            "oid": sha,
            "message": commit.message.strip_suffix('\n').unwrap_or(&commit.message),
            "tree": {"oid": commit.tree},
            "parents": {"nodes": commit.parents.iter().map(|p| json!({"oid": p})).collect::<Vec<_>>()},
            "author": identity(&commit.author),
            "committer": identity(&commit.committer),
            "signature": null,
        })
    }

    fn history(&self, tip: &str) -> Vec<Value> {
        let mut nodes = Vec::new();
        let mut stack = vec![tip.to_string()];
        let mut seen = HashSet::new();
        while let Some(sha) = stack.pop() {
            if nodes.len() == 100 || !seen.insert(sha.clone()) {
                continue;
            }
            stack.extend(self.parents(&sha).unwrap());
            nodes.push(self.commit_node(&sha));
        }
        nodes
    }

    fn update_refs(&self, input: &Value) -> Value {
        let stale = |message: String| json!({"data": {"updateRefs": null}, "errors": [{"type": "UNPROCESSABLE", "message": message}]});
        assert_eq!(input["repositoryId"], json!(NODE_ID));
        if let Some(message) = &self.refuse_update {
            return stale(message.clone());
        }
        let update = &input["refUpdates"][0];
        let branch = update["name"]
            .as_str()
            .unwrap()
            .strip_prefix("refs/heads/")
            .unwrap()
            .to_string();
        // Like GitHub, `beforeOid` is optional: without it nothing is compared.
        let before = update["beforeOid"].as_str();
        let after = update["afterOid"].as_str().unwrap();
        let force = update["force"].as_bool().unwrap_or(false);
        let current = self.ref_of(&branch);
        let holds = match (before, &current) {
            (None, _) => true,
            (Some(before), None) => before == ZEROS,
            (Some(before), Some(sha)) => sha == before,
        };
        if !holds {
            return stale(format!(
                "A ref update for {branch} failed: expected {before:?}, found {current:?}"
            ));
        }
        if let Some(current) = &current {
            if !force && !self.is_ancestor(current, after) {
                return stale(format!("{branch} update is not a fast-forward"));
            }
        }
        self.refs.borrow_mut().insert(branch, after.to_string());
        json!({"data": {"updateRefs": {"clientMutationId": null}}})
    }
}

fn hex_sha1(store: &[u8]) -> String {
    use sha1::{Digest, Sha1};
    let mut hasher = Sha1::new();
    hasher.update(store);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn object_sha(kind: &str, content: &[u8]) -> String {
    let mut store = format!("{kind} {}\0", content.len()).into_bytes();
    store.extend_from_slice(content);
    hex_sha1(&store)
}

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
    let field = |range: std::ops::Range<usize>| -> i64 { date[range].parse().unwrap() };
    let (year, month, day) = (field(0..4), field(5..7), field(8..10));
    let (hour, minute, second) = (field(11..13), field(14..16), field(17..19));
    let sign = &date[19..20];
    let (oh, om) = (field(20..22), field(23..25));
    let offset_minutes = if sign == "-" {
        -(oh * 60 + om)
    } else {
        oh * 60 + om
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_minutes * 60;
    format!("{name} <{email}> {seconds} {sign}{oh:02}{om:02}")
}

impl Transport for Hub {
    fn request(
        &mut self,
        method: &str,
        path: &str,
        _headers: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        self.requests.borrow_mut().push(Recorded {
            method: method.to_string(),
            path: path.to_string(),
            body: body.cloned(),
        });
        let reply = |status: u16, body: Value| {
            Ok(HttpReply {
                status,
                location: None,
                body: body.to_string().into_bytes(),
            })
        };
        let not_found = || reply(404, json!({"message": "Not Found"}));

        if path == "/repos/o/n" && method == "GET" {
            return reply(200, json!({"default_branch": "main", "node_id": NODE_ID}));
        }
        if let Some(branch) = path.strip_prefix("/repos/o/n/git/refs/heads/") {
            if method == "GET" {
                let answer = match self.ref_of(branch) {
                    Some(sha) => reply(
                        200,
                        json!({"ref": format!("refs/heads/{branch}"), "object": {"sha": sha, "type": "commit"}}),
                    ),
                    None => {
                        let prefixed: Vec<Value> = self
                            .refs
                            .borrow()
                            .iter()
                            .filter(|(name, _)| name.starts_with(branch))
                            .map(|(name, sha)| json!({"ref": format!("refs/heads/{name}"), "object": {"sha": sha, "type": "commit"}}))
                            .collect();
                        if prefixed.is_empty() {
                            not_found()
                        } else {
                            reply(200, Value::Array(prefixed))
                        }
                    }
                };
                let mut moving = self.move_after_read.borrow_mut();
                if moving.as_ref().is_some_and(|(b, _)| b == branch) {
                    let (b, sha) = moving.take().unwrap();
                    self.refs.borrow_mut().insert(b, sha);
                }
                return answer;
            }
            if method == "PATCH" {
                let body = body.unwrap();
                let sha = body["sha"].as_str().unwrap().to_string();
                let Some(current) = self.ref_of(branch) else {
                    return reply(422, json!({"message": "Reference does not exist"}));
                };
                if !body["force"].as_bool().unwrap_or(false) && !self.is_ancestor(&current, &sha) {
                    return reply(422, json!({"message": "Update is not a fast forward"}));
                }
                self.refs
                    .borrow_mut()
                    .insert(branch.to_string(), sha.clone());
                return reply(
                    200,
                    json!({"ref": format!("refs/heads/{branch}"), "object": {"sha": sha}}),
                );
            }
        }
        if path == "/repos/o/n/git/refs" && method == "POST" {
            let body = body.unwrap();
            let name = body["ref"].as_str().unwrap();
            let branch = name.strip_prefix("refs/heads/").unwrap().to_string();
            if self.ref_of(&branch).is_some() {
                return reply(422, json!({"message": "Reference already exists"}));
            }
            let sha = body["sha"].as_str().unwrap().to_string();
            self.refs.borrow_mut().insert(branch, sha.clone());
            return reply(201, json!({"ref": name, "object": {"sha": sha}}));
        }
        if let Some(number) = path.strip_prefix("/repos/o/n/pulls/") {
            let Some((sha, head_ref, head_repo)) =
                number.parse::<u64>().ok().and_then(|n| self.prs.get(&n))
            else {
                return not_found();
            };
            return reply(
                200,
                json!({
                    "number": number.parse::<u64>().unwrap(),
                    "state": "open",
                    "html_url": format!("https://github.com/o/n/pull/{number}"),
                    "head": {"sha": sha, "ref": head_ref, "repo": {"full_name": head_repo}},
                    "base": {"ref": "main", "repo": {"full_name": "o/n", "default_branch": "main"}},
                }),
            );
        }
        if path == "/graphql" {
            let body = body.unwrap();
            if body["query"].as_str().unwrap().contains("updateRefs") {
                return reply(200, self.update_refs(&body["variables"]["input"]));
            }
            assert_eq!(body["variables"]["owner"], json!("o"));
            assert_eq!(body["variables"]["name"], json!("n"));
            let oid = body["variables"]["oid"].as_str().unwrap();
            if self.parents(oid).is_none() {
                return reply(
                    200,
                    json!({"data": {"repository": {"object": null}}, "errors": [{"message": format!("no commit {oid}")}]}),
                );
            }
            return reply(
                200,
                json!({"data": {"repository": {"object": {"history": {"nodes": self.history(oid)}}}}}),
            );
        }
        if let Some(sha) = path.strip_prefix("/repos/o/n/git/trees/") {
            let Some((_, content)) = self.read(sha) else {
                return not_found();
            };
            let entries: Vec<Value> = parse_tree(&content)
                .unwrap()
                .into_iter()
                .map(|e| json!({"path": e.name, "mode": e.api_mode(), "type": e.api_type(), "sha": e.sha}))
                .collect();
            return reply(
                200,
                json!({"sha": sha, "tree": entries, "truncated": false}),
            );
        }
        if let Some(sha) = path.strip_prefix("/repos/o/n/git/blobs/") {
            let Some((_, mut content)) = self.read(sha) else {
                return not_found();
            };
            if self.tampered.iter().any(|t| t == sha) {
                content.push(b'!');
            }
            return reply(
                200,
                json!({"sha": sha, "content": common::wrapped_base64(&content), "encoding": "base64"}),
            );
        }
        if let Some(sha) = path.strip_prefix("/repos/o/n/git/commits/") {
            return if method == "GET" && self.parents(sha).is_some() {
                reply(200, json!({"sha": sha}))
            } else {
                not_found()
            };
        }
        if path == "/repos/o/n/git/blobs" {
            let content = base64_decode(body.unwrap()["content"].as_str().unwrap());
            return reply(201, json!({"sha": object_sha("blob", &content)}));
        }
        if path == "/repos/o/n/git/trees" {
            let mut content = Vec::new();
            for entry in body.unwrap()["tree"].as_array().unwrap() {
                let mode = match entry["mode"].as_str().unwrap() {
                    "040000" => "40000",
                    mode => mode,
                };
                content.extend_from_slice(
                    format!("{mode} {}\0", entry["path"].as_str().unwrap()).as_bytes(),
                );
                content.extend_from_slice(&hex_decode(entry["sha"].as_str().unwrap()));
            }
            return reply(201, json!({"sha": object_sha("tree", &content)}));
        }
        if path == "/repos/o/n/git/commits" {
            let body = body.unwrap();
            let parents: Vec<String> = body["parents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap().to_string())
                .collect();
            let mut header = format!("tree {}\n", body["tree"].as_str().unwrap());
            for parent in &parents {
                header.push_str(&format!("parent {parent}\n"));
            }
            for role in ["author", "committer"] {
                let who = &body[role];
                header.push_str(&format!(
                    "{role} {}\n",
                    identity_tail(
                        who["name"].as_str().unwrap(),
                        who["email"].as_str().unwrap(),
                        who["date"].as_str().unwrap()
                    )
                ));
            }
            let content = format!("{header}\n{}", body["message"].as_str().unwrap());
            let sha = object_sha("commit", content.as_bytes());
            self.created.borrow_mut().insert(sha.clone(), parents);
            return reply(201, json!({"sha": sha}));
        }
        reply(
            404,
            json!({"message": format!("unhandled {method} {path}")}),
        )
    }
}

// ── running the tool ─────────────────────────────────────────────────────────

fn run(hub: &mut Hub, config: &str, input: Value, work: &Path) -> Response {
    ops::run(
        Some("http://gateway.invalid"),
        Some(config),
        &input.to_string(),
        hub,
        work,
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
        .unwrap_or_else(|| panic!("no {key} in {:?}", response.metadata))
}

fn paths(hub: &Hub) -> Vec<(String, String)> {
    hub.requests()
        .into_iter()
        .map(|r| (r.method, r.path))
        .collect()
}

fn no_repo() -> TempDir {
    tempfile::tempdir().unwrap()
}

// ── S1–S3: branch_view ───────────────────────────────────────────────────────

#[test]
fn s1_branch_view_reads_a_branch_with_one_get() {
    let git = Git::new();
    let board = build_board(&git);
    let mut hub = board.hub();
    let response = run(
        &mut hub,
        C,
        json!({"op": "branch_view", "branch": "feature"}),
        no_repo().path(),
    );
    assert_eq!(
        data(&response),
        json!({"ok": true, "branch": "feature", "exists": true, "head_sha": board.f2})
    );
    assert_eq!(response.status, ops::OpStatus::Passed);
    assert_eq!(
        paths(&hub),
        vec![(
            "GET".to_string(),
            "/repos/o/n/git/refs/heads/feature".to_string()
        )]
    );
    assert_eq!(metadata(&response, "state_effect"), "read");
    assert_eq!(
        metadata(&response, "resource_id"),
        "github:o/n:branch:feature"
    );
}

#[test]
fn s2_a_missing_branch_is_data_and_a_prefix_match_is_not_the_branch() {
    let git = Git::new();
    let board = build_board(&git);
    for branch in ["feat", "nope"] {
        let mut hub = board.hub();
        let response = run(
            &mut hub,
            C,
            json!({"op": "branch_view", "branch": branch}),
            no_repo().path(),
        );
        assert_eq!(response.status, ops::OpStatus::Passed, "{}", response.data);
        assert_eq!(
            data(&response),
            json!({"ok": true, "branch": branch, "exists": false, "head_sha": null})
        );
        assert_eq!(hub.requests().len(), 1);
    }
    // The fake really answers `feat` with GitHub's prefix array, and `nope` with a 404.
    let mut probe = board.hub();
    let prefix = probe
        .request("GET", "/repos/o/n/git/refs/heads/feat", &[], None)
        .unwrap();
    assert_eq!(prefix.status, 200);
    let listed: Value = serde_json::from_slice(&prefix.body).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 2, "{listed}");
    assert_eq!(
        probe
            .request("GET", "/repos/o/n/git/refs/heads/nope", &[], None)
            .unwrap()
            .status,
        404
    );

    // fetch reads the same exact branch: `feat` is not_found, not response_invalid.
    let (work, _clone) = board.clone_branch(&git, "main");
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "clone", "branch": "feat"}),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("not_found"), "{value}");
    assert_eq!(
        value["request"]["path"],
        json!("/repos/o/n/git/refs/heads/feat")
    );

    // push to `feat` creates it, as for any absent branch.
    let (work, clone) = board.clone_branch(&git, "main");
    let n1 = git.commit_file(&clone, "n.txt", "n1\n", "n1", 30);
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "push", "repo_path": "clone", "head_sha": n1, "remote_branch": "feat"}),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["created"], json!(true));
    assert_eq!(hub.ref_of("feat"), Some(n1));
}

#[test]
fn s3_branch_view_without_a_branch_reads_the_default_branch() {
    let git = Git::new();
    let board = build_board(&git);
    let mut hub = board.hub();
    let response = run(&mut hub, C, json!({"op": "branch_view"}), no_repo().path());
    assert_eq!(
        data(&response),
        json!({"ok": true, "branch": "main", "exists": true, "head_sha": board.c5()})
    );
    assert_eq!(
        paths(&hub),
        vec![
            ("GET".to_string(), "/repos/o/n".to_string()),
            (
                "GET".to_string(),
                "/repos/o/n/git/refs/heads/main".to_string()
            ),
        ]
    );
    assert_eq!(metadata(&response, "resource_id"), "github:o/n:branch:main");
}

// ── S4–S6: fetch a pull request's head ───────────────────────────────────────

#[test]
fn s4_fetch_by_number_writes_the_pull_request_head_under_pull_n_head() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, clone) = board.clone_branch(&git, "main");
    assert!(!git.output(&clone, &["cat-file", "-e", &board.f2]).0);
    let mut hub = board.hub();
    let response = run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "clone", "number": 7}),
        work.path(),
    );
    let value = data(&response);
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["number"], json!(7));
    assert!(value.get("branch").is_none(), "{value}");
    assert_eq!(
        value["remote_ref"],
        json!("refs/remotes/origin/pull/7/head")
    );
    assert_eq!(value["head_sha"], json!(board.f2));
    assert_eq!(value["previous_sha"], Value::Null);
    let range = format!("{}..{}", board.c5(), board.f2);
    let expected = git.lines(&clone, &["rev-list", "--objects", &range]).len();
    assert_eq!(value["objects_written"], json!(expected), "{value}");
    assert_eq!(
        hub.requests()[0].path,
        "/repos/o/n/pulls/7",
        "the pull request is read first"
    );
    assert!(
        git.output(
            &clone,
            &["cat-file", "-e", &format!("{}^{{commit}}", board.f2)]
        )
        .0
    );
    assert_eq!(
        git.run(&clone, &["rev-parse", "refs/remotes/origin/pull/7/head"]),
        board.f2
    );
    git.assert_fsck_clean(&clone);
    assert_eq!(metadata(&response, "resource_id"), "github:o/n:pull:7");
    assert_eq!(metadata(&response, "state_effect"), "read");

    // The remote name comes from `remote`, as for a branch; the objects are already here.
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "clone", "number": 7, "remote": "upstream"}),
        work.path(),
    ));
    assert_eq!(
        value["remote_ref"],
        json!("refs/remotes/upstream/pull/7/head")
    );
    assert_eq!(value["objects_written"], json!(0));
    assert_eq!(
        git.run(&clone, &["rev-parse", "refs/remotes/upstream/pull/7/head"]),
        board.f2
    );
}

#[test]
fn s5_a_fork_pull_request_is_fetched_through_the_base_repository() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, clone) = board.clone_branch(&git, "main");
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "clone", "number": 8}),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["head_sha"], json!(board.p8));
    assert!(
        git.output(
            &clone,
            &["cat-file", "-e", &format!("{}^{{commit}}", board.p8)]
        )
        .0
    );
    git.assert_fsck_clean(&clone);
    for request in hub.requests() {
        assert!(!request.path.contains("someone/"), "{}", request.path);
        if request.path == "/graphql" {
            let body = request.body.unwrap();
            assert_eq!(body["variables"]["owner"], json!("o"));
            assert_eq!(body["variables"]["name"], json!("n"));
        }
    }
}

#[test]
fn s6_a_missing_pull_request_or_a_bad_number_is_refused() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, clone) = board.clone_branch(&git, "main");
    let objects_before = git.lines(&clone, &["count-objects", "-v"]);

    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "clone", "number": 99}),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("not_found"), "{value}");
    assert_eq!(value["request"]["path"], json!("/repos/o/n/pulls/99"));
    assert_eq!(value["request"]["status"], json!(404));
    assert_eq!(hub.requests().len(), 1);
    assert!(!clone.join(".git/refs/remotes/origin/pull").exists());
    assert_eq!(git.lines(&clone, &["count-objects", "-v"]), objects_before);

    for input in [
        json!({"op": "fetch", "repo_path": "clone", "number": 7, "branch": "main"}),
        json!({"op": "fetch", "repo_path": "clone", "number": -1}),
        json!({"op": "fetch", "repo_path": "clone", "number": "7"}),
    ] {
        let mut hub = board.hub();
        let value = data(&run(&mut hub, C, input.clone(), work.path()));
        assert_eq!(
            value["error_kind"],
            json!("invalid_input"),
            "{input}: {value}"
        );
        assert!(
            value["message"].as_str().unwrap().contains("number"),
            "{value}"
        );
        assert!(hub.requests().is_empty(), "{input}");
    }
    let value = data(&run(
        &mut board.hub(),
        C,
        json!({"op": "fetch", "repo_path": "clone", "number": 7, "branch": "main"}),
        work.path(),
    ));
    assert!(
        value["message"]
            .as_str()
            .unwrap()
            .contains("\"branch\" or \"number\", not both"),
        "{value}"
    );
}

// ── S7–S13: push with a lease ────────────────────────────────────────────────

/// A clone of `feature` with `f3` committed on top; returns the work folder, the clone and f3.
fn clone_with_f3(git: &Git, board: &Board) -> (TempDir, PathBuf, String) {
    let (work, clone) = board.clone_branch(git, "feature");
    let f3 = git.commit_file(&clone, "f3.txt", "f3\n", "f3", 20);
    (work, clone, f3)
}

fn push_input(head: &str, branch: &str, lease: Option<&str>, force: bool) -> Value {
    let mut input =
        json!({"op": "push", "repo_path": "clone", "head_sha": head, "remote_branch": branch});
    if let Some(lease) = lease {
        input["expected_remote_sha"] = json!(lease);
    }
    if force {
        input["force"] = json!(true);
    }
    input
}

fn assert_nothing_uploaded(hub: &Hub) {
    let posts = hub.posts();
    assert!(
        posts.is_empty(),
        "{:?}",
        posts.iter().map(|r| &r.path).collect::<Vec<_>>()
    );
    assert!(hub.requests().iter().all(|r| r.method != "PATCH"));
}

#[test]
fn s7_a_lease_that_holds_moves_the_branch_with_one_update_refs() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, _clone, f3) = clone_with_f3(&git, &board);
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&f3, "feature", Some(&board.f2), false),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["created"], json!(false));
    assert_eq!(value["previous_sha"], json!(board.f2));
    assert_eq!(value["head_sha"], json!(f3));
    assert_eq!(hub.ref_of("feature"), Some(f3.clone()));

    let mutations = hub.graphql_mutations();
    assert_eq!(mutations.len(), 1);
    assert_eq!(
        mutations[0]["variables"]["input"],
        json!({"repositoryId": NODE_ID, "refUpdates": [{"name": "refs/heads/feature",
            "beforeOid": board.f2, "afterOid": f3, "force": false}]})
    );
    let requests = hub.requests();
    assert!(requests.iter().all(|r| r.method != "PATCH"));
    assert!(!requests
        .iter()
        .any(|r| r.method == "POST" && r.path == "/repos/o/n/git/refs"));
    assert_eq!(
        requests.last().unwrap().path,
        "/graphql",
        "the ref update is the last request"
    );
}

#[test]
fn s8_a_lease_never_grants_force() {
    let git = Git::new();
    let board = build_board(&git);
    let rewritten = || {
        let (work, clone) = board.clone_branch(&git, "feature");
        git.run(&clone, &["reset", "-q", "--hard", board.c5()]);
        git.commit_file(&clone, "f.txt", "f1 rewritten\n", "f1'", 21);
        let f2b = git.commit_file(&clone, "dir/f.txt", "f2 rewritten\n", "f2'", 22);
        (work, f2b)
    };

    let (work, f2b) = rewritten();
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&f2b, "feature", Some(&board.f2), false),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("conflict"), "{value}");
    assert_nothing_uploaded(&hub);
    assert_eq!(hub.ref_of("feature"), Some(board.f2.clone()));

    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&f2b, "feature", Some(&board.f2), true),
        work.path(),
    ));
    assert_eq!(
        value["error_kind"],
        json!("operation_not_allowed"),
        "{value}"
    );
    assert!(value["message"]
        .as_str()
        .unwrap()
        .contains("allow_force_push"));
    assert_nothing_uploaded(&hub);
    assert_eq!(hub.ref_of("feature"), Some(board.f2.clone()));

    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        F,
        push_input(&f2b, "feature", Some(&board.f2), true),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["previous_sha"], json!(board.f2));
    assert_eq!(hub.ref_of("feature"), Some(f2b.clone()));
    let mutations = hub.graphql_mutations();
    assert_eq!(mutations.len(), 1);
    assert_eq!(
        mutations[0]["variables"]["input"]["refUpdates"][0]["force"],
        json!(true)
    );
    assert_eq!(
        mutations[0]["variables"]["input"]["refUpdates"][0]["beforeOid"],
        json!(board.f2)
    );
}

#[test]
fn s9_a_stale_lease_moves_nothing_and_uploads_nothing() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, _clone, f3) = clone_with_f3(&git, &board);
    let mut hub = board.hub();
    let response = run(
        &mut hub,
        F,
        push_input(&f3, "feature", Some(&board.f1), true),
        work.path(),
    );
    let value = data(&response);
    assert_eq!(value["ok"], json!(false));
    assert_eq!(value["error_kind"], json!("remote_moved"), "{value}");
    assert_eq!(value["remote_sha"], json!(board.f2));
    assert_eq!(value["expected_remote_sha"], json!(board.f1));
    let message = value["message"].as_str().unwrap();
    assert!(
        message.contains(&board.f2[..7]) && message.contains(&board.f1[..7]),
        "{message}"
    );
    assert!(message.contains("branch_view"), "{message}");
    assert_nothing_uploaded(&hub);
    assert!(hub.graphql_mutations().is_empty());
    assert_eq!(
        paths(&hub),
        vec![
            ("GET".to_string(), "/repos/o/n".to_string()),
            (
                "GET".to_string(),
                "/repos/o/n/git/refs/heads/feature".to_string()
            ),
        ],
        "the lease is checked against the read ref before the push is planned"
    );
    assert_eq!(hub.ref_of("feature"), Some(board.f2.clone()));
}

#[test]
fn s10_the_compare_and_swap_catches_a_branch_that_moves_during_the_push() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, _clone, f3) = clone_with_f3(&git, &board);
    let mut hub = board.hub();
    *hub.move_after_read.borrow_mut() = Some(("feature".to_string(), board.x1.clone()));
    let response = run(
        &mut hub,
        C,
        push_input(&f3, "feature", Some(&board.f2), false),
        work.path(),
    );
    let value = data(&response);
    assert_eq!(value["error_kind"], json!("remote_moved"), "{value}");
    assert_eq!(value["remote_sha"], json!(board.x1));
    assert_eq!(value["expected_remote_sha"], json!(board.f2));
    assert_eq!(hub.ref_of("feature"), Some(board.x1.clone()));
    assert_eq!(
        hub.graphql_mutations().len(),
        1,
        "GitHub refused the one mutation"
    );
    assert_eq!(
        hub.requests().last().unwrap().path,
        "/repos/o/n/git/refs/heads/feature",
        "the branch is read again to report where it went"
    );
    assert!(!response.summary.contains("pushed"), "{}", response.summary);

    // Forced, the branch moving away is still caught: only the compare-and-swap stops it.
    let mut hub = board.hub();
    *hub.move_after_read.borrow_mut() = Some(("feature".to_string(), board.x1.clone()));
    let value = data(&run(
        &mut hub,
        F,
        push_input(&f3, "feature", Some(&board.f2), true),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("remote_moved"), "{value}");
    assert_eq!(value["remote_sha"], json!(board.x1));
    assert_eq!(hub.ref_of("feature"), Some(board.x1.clone()));
    let mutations = hub.graphql_mutations();
    assert_eq!(
        mutations[0]["variables"]["input"]["refUpdates"][0]["beforeOid"],
        json!(board.f2)
    );

    // A refused mutation while the branch still holds the lease's commit is GitHub's error.
    let mut hub = board.hub();
    hub.refuse_update = Some("Something went wrong while executing your query".to_string());
    let value = data(&run(
        &mut hub,
        C,
        push_input(&f3, "feature", Some(&board.f2), false),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("upstream_error"), "{value}");
    assert!(
        value["message"]
            .as_str()
            .unwrap()
            .contains("Something went wrong while executing your query"),
        "{value}"
    );
    assert_eq!(value["request"]["path"], json!("/graphql"));
    assert_eq!(hub.ref_of("feature"), Some(board.f2.clone()));
}

#[test]
fn s11_forty_zeros_mean_the_branch_must_not_exist() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, clone) = board.clone_branch(&git, "main");
    let n1 = git.commit_file(&clone, "n.txt", "n1\n", "n1", 30);
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&n1, "newbranch", Some(ZEROS), false),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["created"], json!(true));
    assert_eq!(value["previous_sha"], Value::Null);
    assert_eq!(hub.ref_of("newbranch"), Some(n1.clone()));
    let mutations = hub.graphql_mutations();
    assert_eq!(mutations.len(), 1);
    assert_eq!(
        mutations[0]["variables"]["input"]["refUpdates"][0]["beforeOid"],
        json!(ZEROS)
    );
    assert!(!hub
        .requests()
        .iter()
        .any(|r| r.method == "POST" && r.path == "/repos/o/n/git/refs"));

    hub.requests.borrow_mut().clear();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&n1, "newbranch", Some(ZEROS), false),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("remote_moved"), "{value}");
    assert_eq!(value["remote_sha"], json!(n1));
    assert_eq!(value["expected_remote_sha"], json!(ZEROS));
    assert_nothing_uploaded(&hub);
}

#[test]
fn s12_the_default_branch_guard_holds_with_a_lease() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, clone) = board.clone_branch(&git, "main");
    let c6 = git.commit_file(&clone, "c6.txt", "c6\n", "c6", 31);
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        F,
        push_input(&c6, "main", Some(board.c5()), false),
        work.path(),
    ));
    assert_eq!(
        value["error_kind"],
        json!("operation_not_allowed"),
        "{value}"
    );
    assert!(value["message"]
        .as_str()
        .unwrap()
        .contains("allow_push_default_branch"));
    assert_eq!(
        paths(&hub),
        vec![("GET".to_string(), "/repos/o/n".to_string())]
    );
}

#[test]
fn s13_a_push_without_a_lease_keeps_the_rest_ref_update() {
    let git = Git::new();
    let board = build_board(&git);
    let (work, _clone, f3) = clone_with_f3(&git, &board);
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&f3, "feature", None, false),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["previous_sha"], json!(board.f2));
    let requests = hub.requests();
    assert!(!requests.iter().any(|r| r.path == "/graphql"));
    let patch = requests.last().unwrap();
    assert_eq!(
        (patch.method.as_str(), patch.path.as_str()),
        ("PATCH", "/repos/o/n/git/refs/heads/feature")
    );
    assert_eq!(patch.body, Some(json!({"sha": f3, "force": false})));

    let (work, clone) = board.clone_branch(&git, "main");
    let n1 = git.commit_file(&clone, "n.txt", "n1\n", "n1", 30);
    let mut hub = board.hub();
    let value = data(&run(
        &mut hub,
        C,
        push_input(&n1, "newbranch", None, false),
        work.path(),
    ));
    assert_eq!(value["created"], json!(true), "{value}");
    assert_eq!(value["previous_sha"], Value::Null);
    let create = hub.requests().last().unwrap().clone();
    assert_eq!(
        (create.method.as_str(), create.path.as_str()),
        ("POST", "/repos/o/n/git/refs")
    );
    assert!(!hub.requests().iter().any(|r| r.path == "/graphql"));
}

// ── S14–S17: depth, and the clone recipe ─────────────────────────────────────

fn merged_hub(merged: &Merged) -> Hub {
    let mut hub = Hub::new(merged.dir.path());
    hub.set_ref("main", &merged.m);
    hub.prs
        .insert(7, (merged.m.clone(), "main".into(), "o/n".into()));
    hub
}

/// A fresh `git init -q -b main` folder `<work>/<name>`.
fn fresh(git: &Git, work: &Path, name: &str) -> PathBuf {
    git.run(work, &["init", "-q", "-b", "main", name]);
    work.join(name)
}

fn loose_object_dirs(repo: &Path) -> usize {
    fs::read_dir(repo.join(".git/objects"))
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            let name = name.to_string_lossy();
            name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .count()
}

#[test]
fn s14_depth_into_a_fresh_repository_matches_git_clone_depth() {
    let git = Git::new();
    let merged = build_merged(&git);
    let source_url = format!("file://{}", merged.dir.path().display());
    let expected_sets: [(u64, Vec<&String>, Vec<&String>); 3] = [
        (1, vec![&merged.m], vec![&merged.m]),
        (
            3,
            vec![
                &merged.m,
                &merged.c[8],
                &merged.s2,
                &merged.c[7],
                &merged.s1,
            ],
            vec![&merged.c[7], &merged.s1],
        ),
        (50, Vec::new(), Vec::new()),
    ];
    for (depth, commits, shallow) in expected_sets {
        let work = tempfile::tempdir().unwrap();
        let target = fresh(&git, work.path(), "target");
        let mut hub = merged_hub(&merged);
        let value = data(&run(
            &mut hub,
            C,
            json!({"op": "fetch", "repo_path": "target", "branch": "main", "depth": depth}),
            work.path(),
        ));
        assert_eq!(value["ok"], json!(true), "depth {depth}: {value}");
        git.run(
            &target,
            &["checkout", "-q", "-B", "main", "refs/remotes/origin/main"],
        );

        let reference = work.path().join("reference");
        git.run(
            work.path(),
            &[
                "clone",
                "-q",
                "--depth",
                &depth.to_string(),
                &source_url,
                "reference",
            ],
        );
        let ours = git.lines(&target, &["rev-list", "HEAD"]);
        assert_eq!(
            ours,
            git.lines(&reference, &["rev-list", "HEAD"]),
            "depth {depth}"
        );
        assert_eq!(
            shallow_lines(&target),
            shallow_lines(&reference),
            "depth {depth}"
        );
        if depth == 50 {
            assert_eq!(ours.len(), 12, "every commit");
            assert!(!target.join(".git/shallow").exists());
        } else {
            let mut want: Vec<String> = commits.into_iter().cloned().collect();
            want.sort();
            let mut got = ours.clone();
            got.sort();
            assert_eq!(got, want, "depth {depth}");
            let mut want: Vec<String> = shallow.into_iter().cloned().collect();
            want.sort();
            assert_eq!(shallow_lines(&target), want, "depth {depth}");
        }

        let all_objects = git.lines(&target, &["rev-list", "--objects", "HEAD"]);
        assert_eq!(
            value["objects_written"],
            json!(all_objects.len()),
            "depth {depth}"
        );
        assert_eq!(
            git.run(&target, &["status", "--porcelain"]),
            "",
            "depth {depth}"
        );
        git.assert_fsck_clean(&target);
        let reachable: HashSet<String> = all_objects
            .iter()
            .map(|line| line.split(' ').next().unwrap().to_string())
            .collect();
        for sha in hub.content_requests() {
            assert!(
                reachable.contains(&sha),
                "depth {depth}: a tree or blob outside the depth was requested: {sha}"
            );
        }
    }
}

#[test]
fn s15_depth_composes_with_an_existing_shallow_clone_and_a_pull_request() {
    let git = Git::new();
    let merged = build_merged(&git);
    let source_url = format!("file://{}", merged.dir.path().display());

    // A `git clone --depth 2` at c8 holds c8 and c7, with c7 its shallow edge.
    let work = tempfile::tempdir().unwrap();
    git.run(
        work.path(),
        &[
            "clone",
            "-q",
            "--depth",
            "2",
            "--branch",
            "at-c8",
            &source_url,
            "clone",
        ],
    );
    let clone = work.path().join("clone");
    assert_eq!(shallow_lines(&clone), vec![merged.c[6].clone()]);
    let mut hub = merged_hub(&merged);
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "clone", "branch": "main", "depth": 1}),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    let mut want = vec![merged.c[6].clone(), merged.m.clone()];
    want.sort();
    assert_eq!(
        shallow_lines(&clone),
        want,
        "the old edge is kept and M is added"
    );
    assert!(git.output(&clone, &["cat-file", "-e", &merged.m]).0);
    assert!(
        !git.output(&clone, &["cat-file", "-e", &merged.c[8]]).0,
        "c9 is below the depth"
    );
    let graphql = hub
        .requests()
        .iter()
        .filter(|r| r.path == "/graphql")
        .count();
    assert_eq!(graphql, 1);
    git.run(
        &clone,
        &["checkout", "-q", "-B", "main", "refs/remotes/origin/main"],
    );
    git.assert_fsck_clean(&clone);
    assert_eq!(git.run(&clone, &["status", "--porcelain"]), "");

    // A pull request's head at depth 1 into a fresh repository: the head and its tree.
    let work = tempfile::tempdir().unwrap();
    let target = fresh(&git, work.path(), "pr");
    let mut hub = merged_hub(&merged);
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "pr", "number": 7, "depth": 1}),
        work.path(),
    ));
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(shallow_lines(&target), vec![merged.m.clone()]);
    let tree_objects = git
        .lines(&target, &["ls-tree", "-r", "-t", &merged.m])
        .len();
    assert_eq!(
        value["objects_written"],
        json!(1 + 1 + tree_objects),
        "{value}"
    );
    git.run(
        &target,
        &[
            "checkout",
            "-q",
            "-B",
            "main",
            "refs/remotes/origin/pull/7/head",
        ],
    );
    git.assert_fsck_clean(&target);
}

/// Fetch `main` at depth 1 from `merged` into a fresh `target` after `sabotage` has prepared
/// it; the fetch must fail with `repo_unwritable`. Returns the work folder and `target`.
fn failed_depth_fetch(git: &Git, merged: &Merged, sabotage: impl Fn(&Path)) -> (TempDir, PathBuf) {
    let work = tempfile::tempdir().unwrap();
    let target = fresh(git, work.path(), "target");
    sabotage(&target);
    let mut hub = merged_hub(merged);
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "target", "branch": "main", "depth": 1}),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("repo_unwritable"), "{value}");
    (work, target)
}

#[test]
fn s15_the_shallow_file_is_written_after_the_trees_and_blobs_and_before_the_commits_and_ref() {
    let git = Git::new();
    let merged = build_merged(&git);
    let tree = git.run(
        merged.dir.path(),
        &["rev-parse", &format!("{}^{{tree}}", merged.m)],
    );
    let contents: Vec<String> = git
        .lines(merged.dir.path(), &["ls-tree", "-r", "-t", &merged.m])
        .iter()
        .map(|line| line.split_whitespace().nth(2).unwrap().to_string())
        .chain([tree.clone()])
        .collect();
    let fan_out = &merged.m[..2];
    assert!(
        contents.iter().all(|sha| &sha[..2] != fan_out),
        "the fixture's commit M shares its object directory with a tree or blob"
    );

    // A file where M's object directory goes makes the commit write fail: the trees, blobs and
    // shallow line are already there, the commit and the ref are not.
    let (_work, target) = failed_depth_fetch(&git, &merged, |target| {
        fs::write(target.join(".git/objects").join(fan_out), b"").unwrap();
    });
    for sha in &contents {
        assert!(
            git.output(&target, &["cat-file", "-e", sha]).0,
            "trees and blobs first: {sha}"
        );
    }
    assert_eq!(
        shallow_lines(&target),
        vec![merged.m.clone()],
        "then the shallow file"
    );
    assert!(!target.join(".git/shallow.lock").exists());
    assert!(
        !git.output(&target, &["cat-file", "-e", &merged.m]).0,
        "then the commits"
    );
    assert!(!target.join(".git/refs/remotes/origin/main").exists());

    // A directory where the ref's lock file goes makes the ref write, the last step, fail.
    let (_work, target) = failed_depth_fetch(&git, &merged, |target| {
        fs::create_dir_all(target.join(".git/refs/remotes/origin/main.lock")).unwrap();
    });
    assert!(git.output(&target, &["cat-file", "-e", &merged.m]).0);
    assert_eq!(shallow_lines(&target), vec![merged.m.clone()]);
    assert!(
        !target.join(".git/refs/remotes/origin/main").exists(),
        "the ref last"
    );
}

#[test]
fn s15_a_larger_depth_never_deepens_a_repository_that_holds_the_tip() {
    let git = Git::new();
    let merged = build_merged(&git);
    let work = tempfile::tempdir().unwrap();
    let target = fresh(&git, work.path(), "target");
    let fetch = |depth: u64| {
        let mut hub = merged_hub(&merged);
        let value = data(&run(
            &mut hub,
            C,
            json!({"op": "fetch", "repo_path": "target", "branch": "main", "depth": depth}),
            work.path(),
        ));
        assert_eq!(value["ok"], json!(true), "{value}");
        (value, hub.requests().len())
    };
    fetch(1);
    let (value, requests) = fetch(3);
    assert_eq!(value["objects_written"], json!(0), "{value}");
    assert_eq!(value["previous_sha"], json!(merged.m), "{value}");
    assert_eq!(requests, 1, "only the ref read: the tip is held");
    assert_eq!(shallow_lines(&target), vec![merged.m.clone()]);
    assert!(!git.output(&target, &["cat-file", "-e", &merged.c[8]]).0);
}

#[test]
fn s14_a_merge_at_the_depth_edge_is_cut_as_git_clone_depth_cuts_it() {
    // T has parents P and Q; P has parents Q and R; Q and R have the root B. At depth 2, P keeps
    // Q (distance 1) but its parent R (distance 2) is cut, so P is listed as shallow although Q
    // is fetched, as git lists it. At depth 3 every commit is fetched. git then still lists the
    // last generation, R and the root B, as shallow; the tool lists only a commit with a parent
    // it did not fetch, so none. The commits fetched are the same.
    let git = Git::new();
    let source = tempfile::tempdir().unwrap();
    let root = source.path();
    git.run(root, &["init", "-q"]);
    let base = git.commit_file(root, "base.txt", "b\n", "base", 1);
    let q = git.commit_file(root, "q.txt", "q\n", "q", 2);
    git.run(root, &["checkout", "-q", "-b", "r", &base]);
    let r = git.commit_file(root, "r.txt", "r\n", "r", 3);
    git.run(root, &["checkout", "-q", "main"]);
    git.run_with_date(
        root,
        &["merge", "-q", "--no-ff", "-m", "P", "r"],
        Some(&date(4)),
    );
    let p = git.run(root, &["rev-parse", "HEAD"]);
    let tree = git.run(root, &["rev-parse", "HEAD^{tree}"]);
    let t = git.run_with_date(
        root,
        &["commit-tree", &tree, "-p", &p, "-p", &q, "-m", "T"],
        Some(&date(5)),
    );
    git.run(root, &["update-ref", "refs/heads/main", &t]);
    assert_eq!(
        git.lines(root, &["rev-list", "--parents", "-n", "1", &p]),
        vec![format!("{p} {q} {r}")]
    );
    let source_url = format!("file://{}", root.display());

    for depth in [2u64, 3] {
        let work = tempfile::tempdir().unwrap();
        let target = fresh(&git, work.path(), "target");
        let mut hub = Hub::new(root);
        hub.set_ref("main", &t);
        let value = data(&run(
            &mut hub,
            C,
            json!({"op": "fetch", "repo_path": "target", "branch": "main", "depth": depth}),
            work.path(),
        ));
        assert_eq!(value["ok"], json!(true), "depth {depth}: {value}");
        git.run(
            &target,
            &["checkout", "-q", "-B", "main", "refs/remotes/origin/main"],
        );
        git.run(
            work.path(),
            &[
                "clone",
                "-q",
                "--depth",
                &depth.to_string(),
                &source_url,
                "reference",
            ],
        );
        let reference = work.path().join("reference");
        let sorted = |mut lines: Vec<String>| {
            lines.sort();
            lines
        };
        assert_eq!(
            sorted(git.lines(&target, &["rev-list", "HEAD"])),
            sorted(git.lines(&reference, &["rev-list", "HEAD"])),
            "depth {depth}"
        );
        if depth == 2 {
            assert_eq!(shallow_lines(&target), shallow_lines(&reference));
            assert_eq!(shallow_lines(&target), sorted(vec![p.clone(), q.clone()]));
        } else {
            assert_eq!(
                shallow_lines(&reference),
                sorted(vec![base.clone(), r.clone()])
            );
            assert!(!target.join(".git/shallow").exists());
        }
        let all_objects = git.lines(&target, &["rev-list", "--objects", "HEAD"]);
        assert_eq!(
            value["objects_written"],
            json!(all_objects.len()),
            "depth {depth}"
        );
        git.assert_fsck_clean(&target);
    }
}

#[test]
fn s16_a_tampered_object_in_a_depth_fetch_writes_nothing() {
    let git = Git::new();
    let merged = build_merged(&git);
    let work = tempfile::tempdir().unwrap();
    let target = fresh(&git, work.path(), "target");
    let blob = git.run(
        merged.dir.path(),
        &["rev-parse", &format!("{}:main9.txt", merged.m)],
    );
    let mut hub = merged_hub(&merged);
    hub.tampered.push(blob.clone());
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "target", "branch": "main", "depth": 1}),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("response_invalid"), "{value}");
    assert!(
        value["message"].as_str().unwrap().contains(&blob),
        "{value}"
    );
    assert_eq!(loose_object_dirs(&target), 0, "no object written");
    assert!(!target.join(".git/shallow").exists());
    assert!(!target.join(".git/refs/remotes").exists());
}

#[test]
fn s17_a_folder_without_a_repository_gets_the_clone_recipe() {
    let work = tempfile::tempdir().unwrap();
    fs::create_dir(work.path().join("empty")).unwrap();
    let git = Git::new();
    let merged = build_merged(&git);
    let mut hub = merged_hub(&merged);
    let value = data(&run(
        &mut hub,
        C,
        json!({"op": "fetch", "repo_path": "empty", "branch": "main", "depth": 1}),
        work.path(),
    ));
    assert_eq!(value["error_kind"], json!("repo_unreadable"), "{value}");
    let message = value["message"].as_str().unwrap();
    for part in [
        "no clone op",
        "git init -q -b main empty",
        "repo_path",
        "depth",
        "git -C empty checkout -q -B main refs/remotes/origin/main",
    ] {
        assert!(message.contains(part), "{part:?} not in {message}");
    }
    assert!(hub.requests().is_empty());
    assert_eq!(fs::read_dir(work.path().join("empty")).unwrap().count(), 0);
}

// ── S18: input refused before anything is sent ───────────────────────────────

#[test]
fn s18_bad_input_is_refused_naming_the_field_before_any_request() {
    let sha = "a".repeat(40);
    for (input, field) in [
        (json!({"op": "fetch", "depth": -1}), "depth"),
        (json!({"op": "fetch", "depth": 1.5}), "depth"),
        (json!({"op": "fetch", "depth": "3"}), "depth"),
        (
            json!({"op": "push", "head_sha": sha, "remote_branch": "b", "expected_remote_sha": "abc"}),
            "expected_remote_sha",
        ),
        (
            json!({"op": "fetch", "expected_remote_sha": sha}),
            "expected_remote_sha",
        ),
        (
            json!({"op": "push", "head_sha": sha, "remote_branch": "b", "depth": 2}),
            "depth",
        ),
        (json!({"op": "branch_view", "number": 3}), "number"),
        (json!({"op": "branch_view", "branch": "a..b"}), "branch"),
    ] {
        let mut hub = Hub::new(Path::new("/nonexistent"));
        let value = data(&run(&mut hub, C, input.clone(), no_repo().path()));
        assert_eq!(
            value["error_kind"],
            json!("invalid_input"),
            "{input}: {value}"
        );
        assert!(
            value["message"].as_str().unwrap().contains(field),
            "{input}: {value}"
        );
        assert!(hub.requests().is_empty(), "{input}");
    }
    let value = data(&run(
        &mut Hub::new(Path::new("/nonexistent")),
        C,
        json!({"op": "nope"}),
        no_repo().path(),
    ));
    assert!(
        value["message"].as_str().unwrap().contains("branch_view"),
        "{value}"
    );
}
