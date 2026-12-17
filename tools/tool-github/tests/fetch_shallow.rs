//! Host-target scenario tests for `fetch` into a shallow clone a few commits behind: the fetch
//! must take exactly what the clone lacks — the commits, trees and blobs `git rev-list --objects
//! HEAD..origin/<branch>` names there afterwards — and leave the clone passing `git fsck
//! --connectivity-only`, never the history below the clone's shallow boundary.
//!
//! The source repository is built once by the system `git` with a fixed identity and date per
//! commit, so every sha is the same on every run; each test clones it with `git clone --depth`.
//! A missing `git` is a failure, not a skip. `Git` is a trimmed copy of
//! `tests/shallow_clone.rs`'s and `Mirror` an extended copy of `tests/fetch.rs`'s: each test file
//! is its own compilation unit against the compiled rlib.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use serde_json::{json, Value};
use tempfile::TempDir;

use tool_github::git::date::to_iso8601;
use tool_github::git::object::{parse_commit, parse_tree, ObjectKind};
use tool_github::git::store::ObjectStore;
use tool_github::ops::{self, HttpReply, Response, Transport};

const CONFIG: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;

// ── the system git, isolated ─────────────────────────────────────────────────

/// The system `git`, run with a scratch `HOME` and no system or global config.
struct Git {
    home: TempDir,
}

impl Git {
    fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
        }
    }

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
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_DATE", date);
        }
        command
    }

    /// `git <args>` in `dir`, whether it succeeded, and its stdout and stderr together.
    fn output(&self, dir: &Path, args: &[&str]) -> (bool, String) {
        let output = self
            .command(dir, args, None)
            .output()
            .unwrap_or_else(|err| {
                panic!(
                    "could not run the system `git` ({err}). These tests build their repositories \
                 with the git CLI, so a missing git is a failure, not a skip."
                )
            });
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), text)
    }

    /// Run `git <args>` in `dir` at `date` (none: no identity set); panic with its output unless
    /// it succeeds. Returns stdout, trimmed.
    fn run_with_date(&self, dir: &Path, args: &[&str], date: Option<&str>) -> String {
        let output = self
            .command(dir, args, date)
            .output()
            .unwrap_or_else(|err| {
                panic!(
                    "could not run the system `git` ({err}). These tests build their repositories \
                 with the git CLI, so a missing git is a failure, not a skip."
                )
            });
        assert!(
            output.status.success(),
            "git {args:?} in {} failed\n--- stdout ---\n{}\n--- stderr ---\n{}",
            dir.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn run(&self, dir: &Path, args: &[&str]) -> String {
        self.run_with_date(dir, args, None)
    }
}

// ── the source repository ────────────────────────────────────────────────────

/// The source repository, built once for every test:
///
/// - `main`: `c1`…`c60`, commit `n` writing `c<n>` into `top<k%2>/mid<k>/file.txt` for `k = n %
///   5`, so every commit changes one file in a two-level tree and every path is rewritten every
///   five commits; `old` at `c57`.
/// - `ahead`: `c61` on top of `c60`.
/// - `merged3`: `M3`, a `--no-ff` merge of `c61` with a side branch `s1_3`, `s2_3` forked from
///   `c58`.
/// - `merged4`: `M4`, the same with a side branch `s1_4`, `s2_4` forked from `c3`.
/// - `rewritten`: `r1`, `r2` on top of `c55`, not descending from `c57`.
struct Source {
    git: Git,
    dir: TempDir,
    /// `c[n]` is commit `cn`; `c[0]` is unused.
    c: Vec<String>,
    s3: (String, String, String),
    s4: (String, String, String),
    rewritten: (String, String),
}

fn date(n: usize) -> String {
    format!("{} +0000", 1_600_000_000 + n * 100)
}

fn main_path(n: usize) -> String {
    let k = n % 5;
    format!("top{}/mid{k}/file.txt", k % 2)
}

/// Write `text` into `path` under `root` and commit it as `message` at `date(n)`.
fn commit_file(git: &Git, root: &Path, path: &str, text: &str, message: &str, n: usize) -> String {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    git.run(root, &["add", path]);
    git.run_with_date(root, &["commit", "-q", "-m", message], Some(&date(n)));
    git.run(root, &["rev-parse", "HEAD"])
}

/// A side branch forked from `base`, two commits on it, merged `--no-ff` into `ahead` as
/// `merged`: returns `(s1, s2, M)`.
fn side_branch_merged(
    git: &Git,
    root: &Path,
    base: &str,
    name: &str,
    merged: &str,
    n: usize,
) -> (String, String, String) {
    git.run(root, &["checkout", "-q", "-b", name, base]);
    let s1 = commit_file(
        git,
        root,
        &format!("side/{name}.txt"),
        "s1\n",
        &format!("s1 of {name}"),
        n,
    );
    let s2 = commit_file(
        git,
        root,
        &format!("side/{name}.txt"),
        "s1\ns2\n",
        &format!("s2 of {name}"),
        n + 1,
    );
    git.run(root, &["checkout", "-q", "-b", merged, "ahead"]);
    git.run_with_date(
        root,
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            &format!("merge {name}"),
            name,
        ],
        Some(&date(n + 2)),
    );
    (s1, s2, git.run(root, &["rev-parse", "HEAD"]))
}

fn source() -> &'static Source {
    static SOURCE: OnceLock<Source> = OnceLock::new();
    SOURCE.get_or_init(|| {
        let git = Git::new();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git.run(root, &["init", "-q"]);
        let mut c = vec![String::new()];
        for n in 1..=60 {
            c.push(commit_file(
                &git,
                root,
                &main_path(n),
                &format!("c{n}\n"),
                &format!("c{n}"),
                n,
            ));
        }
        git.run(root, &["branch", "old", &c[57]]);
        git.run(root, &["checkout", "-q", "-b", "ahead"]);
        c.push(commit_file(&git, root, &main_path(61), "c61\n", "c61", 61));
        let s3 = side_branch_merged(&git, root, &c[58], "side3", "merged3", 100);
        let s4 = side_branch_merged(&git, root, &c[3], "side4", "merged4", 200);
        git.run(root, &["checkout", "-q", "-b", "rewritten", &c[55]]);
        let r1 = commit_file(&git, root, "top0/mid0/file.txt", "r1\n", "r1", 300);
        let r2 = commit_file(&git, root, "top1/mid1/file.txt", "r2\n", "r2", 301);
        git.run(root, &["checkout", "-q", "main"]);
        Source {
            git,
            dir,
            c,
            s3,
            s4,
            rewritten: (r1, r2),
        }
    })
}

impl Source {
    fn git_dir(&self) -> PathBuf {
        self.dir.path().join(".git")
    }

    /// `git clone --depth <depth> --single-branch --branch old --no-tags`: a shallow clone at
    /// `c57`. The tempdir is returned so the clone outlives this call.
    fn clone(&self, depth: u32) -> (TempDir, PathBuf) {
        let parent = tempfile::tempdir().unwrap();
        let url = format!("file://{}", self.dir.path().display());
        let depth = depth.to_string();
        self.git.run(
            parent.path(),
            &[
                "clone",
                "-q",
                "--depth",
                &depth,
                "--single-branch",
                "--branch",
                "old",
                "--no-tags",
                &url,
                "clone",
            ],
        );
        let clone = parent.path().join("clone");
        assert_eq!(self.git.run(&clone, &["rev-parse", "HEAD"]), self.c[57]);
        (parent, clone)
    }
}

// ── a fake GitHub reading the source ─────────────────────────────────────────

/// A fake GitHub answering from the source's objects: GraphQL history depth first from the
/// asked oid, `page` commits at most (GitHub's is 100), and REST trees and blobs.
struct Mirror {
    source: PathBuf,
    refs: HashMap<String, String>,
    page: usize,
    /// Blob shas whose content is served altered, as a response that must not be written.
    tampered: Vec<String>,
    requests: RefCell<Vec<(String, String)>>,
    /// The `oid` of each GraphQL history query, in order.
    oids: RefCell<Vec<String>>,
}

impl Mirror {
    fn new(source: &Source, branches: &[(&str, &str)]) -> Self {
        Self {
            source: source.git_dir(),
            refs: branches
                .iter()
                .map(|(name, sha)| (name.to_string(), sha.to_string()))
                .collect(),
            page: 100,
            tampered: Vec::new(),
            requests: RefCell::new(Vec::new()),
            oids: RefCell::new(Vec::new()),
        }
    }

    fn read(&self, sha: &str) -> (ObjectKind, Vec<u8>) {
        let raw = ObjectStore::open(&self.source).unwrap().read(sha).unwrap();
        (raw.kind, raw.content)
    }

    fn commit_node(&self, sha: &str) -> Value {
        let (_, content) = self.read(sha);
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
    fn contents_requested(&self) -> BTreeSet<String> {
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
                json!({"sha": sha, "content": String::from_utf8(content).unwrap(), "encoding": "utf-8"}),
            ));
        }
        Ok(reply(
            404,
            json!({"message": format!("unhandled {method} {path}")}),
        ))
    }
}

// ── observing the clone ──────────────────────────────────────────────────────

fn fetch(mirror: &mut Mirror, clone: &Path, branch: &str) -> Value {
    let response: Response = ops::run(
        Some("http://gateway.invalid"),
        Some(CONFIG),
        &format!(r#"{{"op":"fetch","branch":"{branch}"}}"#),
        mirror,
        clone,
    );
    serde_json::from_str(&response.data).unwrap()
}

/// Every loose object file under `clone`'s `.git/objects`, by sha.
fn loose_objects(clone: &Path) -> BTreeSet<String> {
    let objects = clone.join(".git/objects");
    let mut found = BTreeSet::new();
    for shard in fs::read_dir(&objects).unwrap().flatten() {
        let name = shard.file_name().to_string_lossy().into_owned();
        if name.len() != 2 || !shard.path().is_dir() {
            continue;
        }
        for file in fs::read_dir(shard.path()).unwrap().flatten() {
            found.insert(format!("{name}{}", file.file_name().to_string_lossy()));
        }
    }
    found
}

/// The commits among the loose objects `after` has that `before` did not.
fn commits_written(clone: &Path, before: &BTreeSet<String>) -> BTreeSet<String> {
    let git_dir = clone.join(".git");
    let store = ObjectStore::open(&git_dir).unwrap();
    loose_objects(clone)
        .difference(before)
        .filter(|sha| store.read(sha).unwrap().kind == ObjectKind::Commit)
        .cloned()
        .collect()
}

/// What `git rev-list --objects HEAD..<remote_ref>` names in `clone`: `(commits, trees and
/// blobs)`.
fn rev_list(git: &Git, clone: &Path, remote_ref: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let range = format!("HEAD..{remote_ref}");
    let commits: BTreeSet<String> = git
        .run(clone, &["rev-list", &range])
        .lines()
        .map(str::to_string)
        .collect();
    let contents = git
        .run(clone, &["rev-list", "--objects", &range])
        .lines()
        .map(|line| line.split(' ').next().unwrap().to_string())
        .filter(|sha| !commits.contains(sha))
        .collect();
    (commits, contents)
}

fn assert_fsck_clean(git: &Git, clone: &Path) {
    let (ok, output) = git.output(clone, &["fsck", "--connectivity-only"]);
    assert!(
        ok && !output.contains("missing") && !output.contains("broken link"),
        "git fsck --connectivity-only in {}:\n{output}",
        clone.display()
    );
}

fn shallow_bytes(clone: &Path) -> Option<Vec<u8>> {
    fs::read(clone.join(".git/shallow")).ok()
}

fn set(shas: &[&String]) -> BTreeSet<String> {
    shas.iter().map(|sha| sha.to_string()).collect()
}

// ── scenarios ────────────────────────────────────────────────────────────────

/// S1 and S2: a shallow clone at `c57` fetching `main` at `c60` takes `c58`…`c60` and what they
/// add, and nothing below.
fn three_behind(depth: u32) {
    let source = source();
    let (_parent, clone) = source.clone(depth);
    let shallow_before = shallow_bytes(&clone);
    assert!(shallow_before.is_some(), "a --depth clone lists its edge");
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source, &[("main", &source.c[60])]);

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["head_sha"], json!(source.c[60]));

    let (commits, contents) = rev_list(&source.git, &clone, "refs/remotes/origin/main");
    assert_eq!(commits, set(&[&source.c[58], &source.c[59], &source.c[60]]));
    assert_eq!(
        value["objects_written"],
        json!(commits.len() + contents.len()),
        "{value}"
    );
    assert_eq!(commits_written(&clone, &loose_before), commits);
    assert_eq!(*mirror.oids.borrow(), vec![source.c[60].clone()]);
    assert_eq!(mirror.contents_requested(), contents);
    for sha in &source.c[1..=57] {
        assert!(
            !mirror
                .requests
                .borrow()
                .iter()
                .any(|(_, path)| path.contains(sha.as_str())),
            "a request named {sha}"
        );
    }
    for sha in &source.c[1..=7] {
        assert!(
            !clone
                .join(".git/objects")
                .join(&sha[..2])
                .join(&sha[2..])
                .exists(),
            "{sha} was written below the clone's history"
        );
    }
    assert_eq!(
        fs::read_to_string(clone.join(".git/refs/remotes/origin/main")).unwrap(),
        format!("{}\n", source.c[60])
    );
    assert_eq!(shallow_bytes(&clone), shallow_before);
    assert_fsck_clean(&source.git, &clone);
}

#[test]
fn s1_a_depth_50_clone_three_behind_fetches_only_the_three_commits_and_what_they_add() {
    three_behind(50);
}

#[test]
fn s2_a_depth_1_clone_three_behind_fetches_only_the_three_commits_and_what_they_add() {
    three_behind(1);
}

/// S3: a merge whose side branch forks from history the clone holds.
#[test]
fn s3_a_merge_from_held_history_fetches_both_sides_down_to_the_held_commit() {
    let source = source();
    let (s1, s2, merge) = &source.s3;
    let (_parent, clone) = source.clone(50);
    let shallow_before = shallow_bytes(&clone);
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source, &[("main", merge)]);

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["ok"], json!(true), "{value}");

    let expected = set(&[
        &source.c[58],
        &source.c[59],
        &source.c[60],
        &source.c[61],
        s1,
        s2,
        merge,
    ]);
    let in_source: BTreeSet<String> = source
        .git
        .run(
            source.dir.path(),
            &["rev-list", &format!("{}..{merge}", source.c[57])],
        )
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(in_source, expected);
    assert_eq!(commits_written(&clone, &loose_before), expected);
    let (commits, contents) = rev_list(&source.git, &clone, "refs/remotes/origin/main");
    assert_eq!(commits, expected);
    assert_eq!(
        value["objects_written"],
        json!(commits.len() + contents.len()),
        "{value}"
    );
    assert_eq!(mirror.oids.borrow().len(), 1, "{:?}", mirror.oids.borrow());
    assert_eq!(shallow_bytes(&clone), shallow_before);
    assert_fsck_clean(&source.git, &clone);
}

/// S4: a merge whose side branch forks from `c3`, below the clone's boundary: the side branch's
/// first commit becomes a new shallow edge rather than pulling in `c3` and its history.
fn side_branch_below_the_boundary(page: usize) -> Mirror {
    let source = source();
    let (s1, s2, merge) = &source.s4;
    let (_parent, clone) = source.clone(50);
    let shallow_before = fs::read_to_string(clone.join(".git/shallow")).unwrap();
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source, &[("main", merge)]);
    mirror.page = page;

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["ok"], json!(true), "{value}");

    let expected = set(&[
        &source.c[58],
        &source.c[59],
        &source.c[60],
        &source.c[61],
        s1,
        s2,
        merge,
    ]);
    let in_source: BTreeSet<String> = source
        .git
        .run(
            source.dir.path(),
            &["rev-list", &format!("{}..{merge}", source.c[57])],
        )
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(in_source, expected);
    assert_eq!(commits_written(&clone, &loose_before), expected);
    for sha in mirror.oids.borrow().iter().skip(1) {
        assert!(
            !source.c[1..=3].contains(sha),
            "a later GraphQL query named {sha}, c3 or below: {:?}",
            mirror.oids.borrow()
        );
    }
    assert_eq!(
        fs::read_to_string(clone.join(".git/shallow")).unwrap(),
        format!("{shallow_before}{s1}\n")
    );
    let (commits, contents) = rev_list(&source.git, &clone, "refs/remotes/origin/main");
    assert_eq!(commits, expected);
    assert_eq!(
        value["objects_written"],
        json!(commits.len() + contents.len()),
        "{value}"
    );
    assert_fsck_clean(&source.git, &clone);
    mirror
}

#[test]
fn s4_a_side_branch_forking_below_the_boundary_is_cut_at_a_new_shallow_edge() {
    let mirror = side_branch_below_the_boundary(100);
    assert_eq!(mirror.oids.borrow().len(), 1, "{:?}", mirror.oids.borrow());
}

/// S4 again with ten commits per history page, so the first page holds the side branch down to
/// `c1` but neither the clone's held commits nor its boundary: the boundary's own history is
/// asked for next, and excludes `c3` and below.
#[test]
fn a_fork_below_the_boundary_outside_the_first_page_is_excluded_by_the_boundary_history() {
    let source = source();
    let mirror = side_branch_below_the_boundary(10);
    assert_eq!(
        *mirror.oids.borrow(),
        vec![source.s4.2.clone(), source.c[7].clone()],
        "the merge's history, then the boundary's"
    );
}

/// S5: a blob that does not hash to its sha refuses the whole fetch before anything is written.
#[test]
fn s5_a_tampered_blob_refuses_the_fetch_and_nothing_is_written() {
    let source = source();
    let (_parent, clone) = source.clone(50);
    let shallow_before = shallow_bytes(&clone);
    let loose_before = loose_objects(&clone);
    let blob = source.git.run(
        source.dir.path(),
        &["rev-parse", &format!("{}:{}", source.c[60], main_path(60))],
    );
    let mut mirror = Mirror::new(source, &[("main", &source.c[60])]);
    mirror.tampered.push(blob.clone());

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["error_kind"], json!("response_invalid"), "{value}");
    assert!(
        value["message"].as_str().unwrap().contains(&blob),
        "{value}"
    );
    assert_eq!(loose_objects(&clone), loose_before, "no object written");
    assert!(!clone.join(".git/refs/remotes/origin/main").exists());
    assert_eq!(shallow_bytes(&clone), shallow_before);
}

/// A remote branch rewritten from `c55`, so its tip does not descend from the clone's `c57`:
/// the walk still stops at the held `c55`.
#[test]
fn a_rewritten_branch_stops_at_the_held_commit_it_reaches() {
    let source = source();
    let (r1, r2) = &source.rewritten;
    let (_parent, clone) = source.clone(50);
    let shallow_before = shallow_bytes(&clone);
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source, &[("rewritten", r2)]);

    let value = fetch(&mut mirror, &clone, "rewritten");
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(commits_written(&clone, &loose_before), set(&[r1, r2]));
    assert_eq!(mirror.oids.borrow().len(), 1);
    assert_eq!(shallow_bytes(&clone), shallow_before);
    assert_fsck_clean(&source.git, &clone);
}

/// A `shallow` line naming a commit the clone cannot read is `repo_unreadable`, with nothing
/// written.
#[test]
fn a_shallow_commit_the_clone_cannot_read_is_repo_unreadable() {
    let source = source();
    let (_parent, clone) = source.clone(50);
    let unreadable = "0123456789abcdef0123456789abcdef01234567";
    fs::write(clone.join(".git/shallow"), format!("{unreadable}\n")).unwrap();
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source, &[("main", &source.c[60])]);

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["error_kind"], json!("repo_unreadable"), "{value}");
    assert!(
        value["message"].as_str().unwrap().contains(unreadable),
        "{value}"
    );
    assert_eq!(loose_objects(&clone), loose_before);
    assert!(!clone.join(".git/refs/remotes/origin/main").exists());
}
