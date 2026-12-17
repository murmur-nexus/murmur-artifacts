//! Host-target scenario tests for `fetch` into a shallow clone a few commits behind: the fetch
//! must take exactly what the clone lacks — the commits, trees and blobs `git rev-list --objects
//! HEAD..origin/<branch>` names there afterwards — and leave the clone passing `git fsck
//! --connectivity-only`, never the history below the clone's shallow boundary.
//!
//! The source repository is built once by the system `git` with a fixed identity and date per
//! commit, so every sha is the same on every run; each test clones it with `git clone --depth`.
//! A missing `git` is a failure, not a skip. `Git` and the fake GitHub `Mirror` live in
//! `tests/common/mod.rs`.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{json, Value};
use tempfile::TempDir;

use tool_github::git::object::{parse_commit, parse_tree, ObjectKind};
use tool_github::git::store::ObjectStore;
use tool_github::ops::{self, Response};

pub mod common;
use common::{Git, Mirror};

const CONFIG: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;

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
/// - `mixed`: a merge commit with parents `c3` and `c60` and `c60`'s tree, as `git merge
///   --no-ff` run on a branch at `c3` makes it; no branch points at it.
struct Source {
    git: Git,
    dir: TempDir,
    /// `c[n]` is commit `cn`; `c[0]` is unused.
    c: Vec<String>,
    s3: (String, String, String),
    s4: (String, String, String),
    rewritten: (String, String),
    mixed: String,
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
        let mixed = git.run_with_date(
            root,
            &[
                "commit-tree",
                &format!("{}^{{tree}}", c[60]),
                "-p",
                &c[3],
                "-p",
                &c[60],
                "-m",
                "merge c60 into c3",
            ],
            Some(&date(400)),
        );
        Source {
            git,
            dir,
            c,
            s3,
            s4,
            rewritten: (r1, r2),
            mixed,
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
    let mut mirror = Mirror::new(source.git_dir(), &source.c[60]);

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
    let mut mirror = Mirror::new(source.git_dir(), merge);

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
fn side_branch_below_the_boundary(depth: u32, page: usize) -> Mirror {
    let source = source();
    let (s1, s2, merge) = &source.s4;
    let (_parent, clone) = source.clone(depth);
    let shallow_before = fs::read_to_string(clone.join(".git/shallow")).unwrap();
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source.git_dir(), merge);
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
    let mirror = side_branch_below_the_boundary(50, 100);
    assert_eq!(mirror.oids.borrow().len(), 1, "{:?}", mirror.oids.borrow());
}

/// S4 again with ten commits per history page, so the first page holds the side branch down to
/// `c1` but neither the clone's held commits nor its boundary: the boundary's own history is
/// asked for next, and excludes `c3` and below.
#[test]
fn a_fork_below_the_boundary_outside_the_first_page_is_excluded_by_the_boundary_history() {
    let source = source();
    let mirror = side_branch_below_the_boundary(50, 10);
    assert_eq!(
        *mirror.oids.borrow(),
        vec![source.s4.2.clone(), source.c[7].clone()],
        "the merge's history, then the boundary's"
    );
}

/// A depth-1 clone whose boundary is `c56`, four commits per history page: the fork point `c3`
/// lies thirteen pages below the boundary, and the boundary's history is paged back until it
/// reaches `c3` rather than `c3`'s history being fetched down to the root.
#[test]
fn a_fork_several_pages_below_the_boundary_is_excluded_by_paging_the_boundary_history() {
    let source = source();
    let mirror = side_branch_below_the_boundary(1, 4);
    let oids = mirror.oids.borrow();
    assert!(
        oids.len() > 10 && oids[1] == source.c[56],
        "the merge's history, then the boundary's page after page: {oids:?}"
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
    let mut mirror = Mirror::new(source.git_dir(), &source.c[60]);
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
    let mut mirror = Mirror::new(source.git_dir(), r2);
    mirror.refs.insert("rewritten".to_string(), r2.clone());

    let value = fetch(&mut mirror, &clone, "rewritten");
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(commits_written(&clone, &loose_before), set(&[r1, r2]));
    assert_eq!(mirror.oids.borrow().len(), 1);
    assert_eq!(shallow_bytes(&clone), shallow_before);
    assert_fsck_clean(&source.git, &clone);
}

/// A `shallow` line naming an object the clone holds that is not a commit is
/// `repo_unreadable`, with nothing written.
#[test]
fn a_shallow_commit_the_clone_cannot_read_is_repo_unreadable() {
    let source = source();
    let (_parent, clone) = source.clone(50);
    let unreadable = source.git.run(
        &clone,
        &["rev-parse", &format!("{}^{{tree}}", source.c[57])],
    );
    let unreadable = unreadable.as_str();
    fs::write(clone.join(".git/shallow"), format!("{unreadable}\n")).unwrap();
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source.git_dir(), &source.c[60]);

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["error_kind"], json!("repo_unreadable"), "{value}");
    assert!(
        value["message"].as_str().unwrap().contains(unreadable),
        "{value}"
    );
    assert_eq!(loose_objects(&clone), loose_before);
    assert!(!clone.join(".git/refs/remotes/origin/main").exists());
}

/// A `shallow` line naming a commit the clone does not hold — what a fetch interrupted after
/// recording its new edge leaves — is skipped: the fetch goes on as if the line were absent.
#[test]
fn a_shallow_line_naming_an_absent_commit_is_skipped() {
    let source = source();
    let (_parent, clone) = source.clone(50);
    let absent = "0123456789abcdef0123456789abcdef01234567";
    let mut shallow = fs::read_to_string(clone.join(".git/shallow")).unwrap();
    shallow.push_str(&format!("{absent}\n"));
    fs::write(clone.join(".git/shallow"), &shallow).unwrap();
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source.git_dir(), &source.c[60]);

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(
        commits_written(&clone, &loose_before),
        set(&[&source.c[58], &source.c[59], &source.c[60]])
    );
    assert_eq!(
        fs::read_to_string(clone.join(".git/shallow")).unwrap(),
        shallow
    );
    assert_fsck_clean(&source.git, &clone);
}

/// A remote branch whose tip the clone lacks but whose history lies at or below the clone's
/// shallow boundary — a stale or already merged branch — is fetched as a new shallow edge: the
/// tip is taken with the trees and blobs the clone lacks, listed in `shallow`, and the
/// remote-tracking ref then names a commit the clone holds.
///
/// The count is checked against the objects of the tip's tree the clone lacked, not against
/// `git rev-list --objects HEAD..origin/stale`: the tip is not connected to `HEAD` there, and
/// `rev-list` subtracts only the trees of the excluded commits it meets as parents, so it also
/// names objects `HEAD`'s tree holds.
fn a_tip_below_the_boundary(depth: u32, n: usize) {
    let source = source();
    let tip = &source.c[n];
    let (_parent, clone) = source.clone(depth);
    let shallow_before = fs::read_to_string(clone.join(".git/shallow")).unwrap();
    let loose_before = loose_objects(&clone);
    let lacked: BTreeSet<String> = {
        let git_dir = clone.join(".git");
        let store = ObjectStore::open(&git_dir).unwrap();
        let root = format!("{tip}^{{tree}}");
        std::iter::once(source.git.run(source.dir.path(), &["rev-parse", &root]))
            .chain(
                source
                    .git
                    .run(source.dir.path(), &["ls-tree", "-r", "-t", tip])
                    .lines()
                    .map(|line| line.split_whitespace().nth(2).unwrap().to_string()),
            )
            .filter(|sha| !store.contains(sha))
            .collect()
    };
    assert!(!lacked.is_empty());
    let mut mirror = Mirror::new(source.git_dir(), &source.c[60]);
    mirror.refs.insert("stale".to_string(), tip.clone());

    let value = fetch(&mut mirror, &clone, "stale");
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["head_sha"], json!(tip));
    assert!(value["objects_written"].as_u64().unwrap() > 0, "{value}");
    assert_eq!(commits_written(&clone, &loose_before), set(&[tip]));
    assert_eq!(
        fs::read_to_string(clone.join(".git/refs/remotes/origin/stale")).unwrap(),
        format!("{tip}\n")
    );
    assert_eq!(
        fs::read_to_string(clone.join(".git/shallow")).unwrap(),
        format!("{shallow_before}{tip}\n")
    );
    let written: BTreeSet<String> = loose_objects(&clone)
        .difference(&loose_before)
        .filter(|sha| *sha != tip)
        .cloned()
        .collect();
    assert_eq!(written, lacked);
    assert_eq!(value["objects_written"], json!(1 + lacked.len()), "{value}");
    assert_fsck_clean(&source.git, &clone);
}

#[test]
fn a_tip_on_a_depth_1_boundary_is_fetched_as_a_new_shallow_edge() {
    a_tip_below_the_boundary(1, 56);
}

#[test]
fn a_tip_below_a_depth_50_boundary_is_fetched_as_a_new_shallow_edge() {
    a_tip_below_the_boundary(50, 3);
}

#[test]
fn a_tip_below_a_depth_1_boundary_is_fetched_as_a_new_shallow_edge() {
    a_tip_below_the_boundary(1, 3);
}

/// A merge whose first parent `c3` lies below the boundary and whose second parent `c60` is
/// fetched: `git` ignores every parent of a commit listed in `shallow`, so the merge must not be
/// listed. `c3` is fetched as well and becomes the new edge, and the clone's `HEAD` stays an
/// ancestor of the fetched tip.
fn a_merge_with_one_parent_below_the_boundary(depth: u32) {
    let source = source();
    let (_parent, clone) = source.clone(depth);
    let shallow_before = fs::read_to_string(clone.join(".git/shallow")).unwrap();
    let loose_before = loose_objects(&clone);
    let mut mirror = Mirror::new(source.git_dir(), &source.mixed);

    let value = fetch(&mut mirror, &clone, "main");
    assert_eq!(value["ok"], json!(true), "{value}");

    assert_eq!(
        commits_written(&clone, &loose_before),
        set(&[
            &source.mixed,
            &source.c[60],
            &source.c[59],
            &source.c[58],
            &source.c[3]
        ])
    );
    assert_eq!(
        fs::read_to_string(clone.join(".git/shallow")).unwrap(),
        format!("{shallow_before}{}\n", source.c[3])
    );
    let git_dir = clone.join(".git");
    let store = ObjectStore::open(&git_dir).unwrap();
    for line in fs::read_to_string(clone.join(".git/shallow"))
        .unwrap()
        .lines()
    {
        let commit = parse_commit(&store.read(line).unwrap().content).unwrap();
        for parent in &commit.parents {
            assert!(
                !store.contains(parent),
                "shallow lists {line}, whose parent {parent} the clone holds"
            );
        }
    }
    let (commits, contents) = rev_list(&source.git, &clone, "refs/remotes/origin/main");
    assert_eq!(
        value["objects_written"],
        json!(commits.len() + contents.len()),
        "{value}"
    );
    assert_eq!(
        source
            .git
            .run(&clone, &["merge-base", "HEAD", "origin/main"]),
        source.c[57]
    );
    let (merged, output) = source
        .git
        .output(&clone, &["merge", "--ff-only", "origin/main"]);
    assert!(merged, "git merge --ff-only origin/main:\n{output}");
    assert_fsck_clean(&source.git, &clone);
}

#[test]
fn a_merge_with_one_parent_below_the_boundary_takes_that_parent_as_the_new_edge() {
    a_merge_with_one_parent_below_the_boundary(50);
}

#[test]
fn a_merge_with_one_parent_below_a_depth_1_boundary_takes_that_parent_as_the_new_edge() {
    a_merge_with_one_parent_below_the_boundary(1);
}

/// A source of three commits where the blob `shared` is first written under the subtree `d` by
/// `c2` and then, by `c3`, directly under the root tree: a breadth-first walk meets it beside
/// `d`, one level above where `d` names it. Returns the source and its objects by name: `c2`,
/// `c3`, `root2`, `root3`, `d`, `shared`.
fn shared_blob_source(git: &Git) -> (TempDir, HashMap<&'static str, String>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git.run(root, &["init", "-q"]);
    commit_file(git, root, "base.txt", "base\n", "c1", 1);
    git.run(root, &["branch", "old"]);
    let c2 = commit_file(git, root, "d/y.txt", "shared\n", "c2", 2);
    git.run(root, &["rm", "-q", "d/y.txt"]);
    let c3 = commit_file(git, root, "x.txt", "shared\n", "c3", 3);
    let name = |spec: &str| git.run(root, &["rev-parse", spec]);
    let objects = HashMap::from([
        ("root2", name(&format!("{c2}^{{tree}}"))),
        ("root3", name(&format!("{c3}^{{tree}}"))),
        ("d", name(&format!("{c2}:d"))),
        ("shared", name(&format!("{c3}:x.txt"))),
        ("c2", c2),
        ("c3", c3),
    ]);
    (dir, objects)
}

/// Whatever object a fetch fails to write, every object it did write names only objects the
/// clone holds, so a later fetch can treat each of them as complete: a retry of the same fetch
/// then succeeds and leaves the clone connected.
#[test]
fn a_write_that_fails_part_way_leaves_no_object_naming_a_missing_one() {
    let git = Git::new();
    let (source, objects) = shared_blob_source(&git);
    let tip = &objects["c3"];
    for blocked in ["shared", "d", "root2", "root3", "c2", "c3"] {
        let parent = tempfile::tempdir().unwrap();
        let url = format!("file://{}", source.path().display());
        git.run(
            parent.path(),
            &[
                "clone", "-q", "--depth", "1", "--branch", "old", &url, "clone",
            ],
        );
        let clone = parent.path().join("clone");
        let loose_before = loose_objects(&clone);
        // A plain file where the object's fan-out directory belongs makes its write fail.
        let shard = clone.join(".git/objects").join(&objects[blocked][..2]);
        assert!(
            !shard.exists(),
            "{blocked}'s fan-out directory already exists"
        );
        fs::write(&shard, b"").unwrap();
        let mut mirror = Mirror::new(source.path().join(".git"), tip);

        let value = fetch(&mut mirror, &clone, "main");
        assert_eq!(
            value["error_kind"],
            json!("repo_unwritable"),
            "{blocked}: {value}"
        );
        assert!(!clone.join(".git/refs/remotes/origin/main").exists());
        let git_dir = clone.join(".git");
        let store = ObjectStore::open(&git_dir).unwrap();
        for sha in loose_objects(&clone).difference(&loose_before) {
            let raw = store.read(sha).unwrap();
            let names: Vec<String> = match raw.kind {
                ObjectKind::Tree => parse_tree(&raw.content)
                    .unwrap()
                    .into_iter()
                    .map(|entry| entry.sha)
                    .collect(),
                ObjectKind::Commit => {
                    let commit = parse_commit(&raw.content).unwrap();
                    std::iter::once(commit.tree).chain(commit.parents).collect()
                }
                _ => Vec::new(),
            };
            for name in names {
                assert!(
                    store.contains(&name),
                    "with {blocked} unwritable, {sha} was written but {name}, which it names, \
                     was not"
                );
            }
        }

        fs::remove_file(&shard).unwrap();
        let value = fetch(&mut mirror, &clone, "main");
        assert_eq!(value["ok"], json!(true), "{blocked}: {value}");
        assert_fsck_clean(&git, &clone);
    }
}

/// S4's fetch, with its new shallow edge `s1`, interrupted by an unwritable `shallow.lock` and
/// by each fetched commit's unwritable fan-out directory in turn: the clone stays connected, and
/// a retry records the edge and succeeds.
#[test]
fn an_interrupted_fetch_with_a_new_shallow_edge_is_completed_by_a_retry() {
    let source = source();
    let (s1, s2, merge) = &source.s4;
    let commits = [
        &source.c[58],
        &source.c[59],
        &source.c[60],
        &source.c[61],
        s1,
        s2,
        merge,
    ];
    let blocks = std::iter::once(None).chain(commits.iter().map(|sha| Some(*sha)));
    for blocked in blocks {
        let (_parent, clone) = source.clone(50);
        let shallow_before = fs::read_to_string(clone.join(".git/shallow")).unwrap();
        let block = match blocked {
            // A directory where the lock file belongs makes the `shallow` write fail.
            None => {
                let lock = clone.join(".git/shallow.lock");
                fs::create_dir(&lock).unwrap();
                lock
            }
            // A plain file where the commit's fan-out directory belongs makes its write fail.
            Some(sha) => {
                let shard = clone.join(".git/objects").join(&sha[..2]);
                assert!(!shard.exists(), "{sha}'s fan-out directory already exists");
                fs::write(&shard, b"").unwrap();
                shard
            }
        };
        let label = blocked.map_or("shallow.lock", String::as_str);
        let mut mirror = Mirror::new(source.git_dir(), merge);

        let value = fetch(&mut mirror, &clone, "main");
        assert_eq!(
            value["error_kind"],
            json!("repo_unwritable"),
            "{label}: {value}"
        );
        assert!(!clone.join(".git/refs/remotes/origin/main").exists());
        if block.is_dir() {
            fs::remove_dir(&block).unwrap();
        } else {
            fs::remove_file(&block).unwrap();
        }
        assert_fsck_clean(&source.git, &clone);

        let value = fetch(&mut mirror, &clone, "main");
        assert_eq!(value["ok"], json!(true), "{label}: {value}");
        assert_eq!(
            fs::read_to_string(clone.join(".git/shallow")).unwrap(),
            format!("{shallow_before}{s1}\n"),
            "{label}"
        );
        assert_eq!(
            fs::read_to_string(clone.join(".git/refs/remotes/origin/main")).unwrap(),
            format!("{merge}\n")
        );
        assert_fsck_clean(&source.git, &clone);
    }
}
