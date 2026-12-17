//! Host-target scenario tests for `fetch`: a fake GitHub serves its read API — GraphQL commit
//! history, REST trees and blobs — from a real source repository, in the shapes GitHub uses
//! (messages without their trailing newline, directories as `040000`, newline-wrapped base64,
//! a signed commit split into signature and payload), and the fetch must rebuild every object
//! in a second repository byte for byte.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use tool_github::git::object::{parse_commit, parse_tree, ObjectKind};
use tool_github::git::store::ObjectStore;
use tool_github::git::test_fixture::Fixture;
use tool_github::ops::{self, Response};

pub mod common;
use common::Mirror;

const CONFIG: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;

/// See `tests/pack_reading.rs`: C1 and C2 packed, C3 loose on top; C2 adds `sub/b.txt`.
const PACKED_CLONE_C3: &str = "f310270529aa5bd40cc65dfba01b276bc296e087";

fn fixture_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn data(response: &Response) -> Value {
    serde_json::from_str(&response.data).unwrap()
}

/// An empty repository: just the `objects` directory a git dir needs to be recognised.
fn empty_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("objects")).unwrap();
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// Every object reachable from `tip`, by sha, as `(kind, content)`.
fn reachable(git_dir: &Path, tip: &str) -> BTreeMap<String, (&'static str, Vec<u8>)> {
    let store = ObjectStore::open(git_dir).unwrap();
    let mut objects = BTreeMap::new();
    let mut stack = vec![tip.to_string()];
    while let Some(sha) = stack.pop() {
        if objects.contains_key(&sha) {
            continue;
        }
        let raw = store
            .read(&sha)
            .unwrap_or_else(|e| panic!("{sha} unreadable in {}: {e:?}", git_dir.display()));
        match raw.kind {
            ObjectKind::Commit => {
                let commit = parse_commit(&raw.content).unwrap();
                stack.push(commit.tree);
                stack.extend(commit.parents);
            }
            ObjectKind::Tree => {
                stack.extend(parse_tree(&raw.content).unwrap().into_iter().map(|e| e.sha))
            }
            _ => {}
        }
        objects.insert(sha, (raw.kind.as_str(), raw.content));
    }
    objects
}

fn fetch(mirror: &mut Mirror, target: &Path, input: &str) -> Value {
    data(&ops::run(
        Some("http://gateway.invalid"),
        Some(CONFIG),
        input,
        mirror,
        target,
    ))
}

#[test]
fn fetching_into_an_empty_repository_rebuilds_the_whole_history_byte_for_byte() {
    let source = fixture_dir("packed_clone");
    let target = empty_repo();
    let mut mirror = Mirror::new(source.clone(), PACKED_CLONE_C3);

    let value = fetch(&mut mirror, target.path(), r#"{"op":"fetch"}"#);
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(
        value["branch"],
        json!("main"),
        "the default branch, looked up from the repo"
    );
    assert_eq!(value["remote_ref"], json!("refs/remotes/origin/main"));
    assert_eq!(value["head_sha"], json!(PACKED_CLONE_C3));
    assert_eq!(value["previous_sha"], Value::Null);

    let expected = reachable(&source, PACKED_CLONE_C3);
    assert_eq!(
        reachable(target.path(), PACKED_CLONE_C3),
        expected,
        "every object, packed ones included"
    );
    assert_eq!(value["objects_written"], json!(expected.len()));
    assert_eq!(
        fs::read_to_string(target.path().join("refs/remotes/origin/main")).unwrap(),
        format!("{PACKED_CLONE_C3}\n")
    );
}

#[test]
fn fetching_requests_and_writes_only_what_the_repository_lacks() {
    let source = fixture_dir("packed_clone");
    let target = empty_repo();
    // C1 and C2 are in the pack; C3, its tree and its a.txt are the loose objects on top.
    copy_dir(
        &source.join("objects/pack"),
        &target.path().join("objects/pack"),
    );
    let mut mirror = Mirror::new(source.clone(), PACKED_CLONE_C3);

    let value = fetch(
        &mut mirror,
        target.path(),
        r#"{"op":"fetch","branch":"main"}"#,
    );
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["objects_written"], json!(3), "{value}");
    assert_eq!(
        reachable(target.path(), PACKED_CLONE_C3),
        reachable(&source, PACKED_CLONE_C3)
    );

    let requests = mirror.requests.borrow();
    assert_eq!(
        requests[0].1, "/repos/acme/widgets/git/refs/heads/main",
        "a named branch needs no repo lookup"
    );
    let trees = requests
        .iter()
        .filter(|(_, path)| path.contains("/git/trees/"))
        .count();
    assert_eq!(
        trees, 1,
        "the unchanged sub/ tree is already local: {requests:?}"
    );
}

#[test]
fn an_up_to_date_branch_writes_nothing() {
    let source = fixture_dir("packed_clone");
    let target = empty_repo();
    copy_dir(&source.join("objects"), &target.path().join("objects"));
    fs::create_dir_all(target.path().join("refs/remotes/origin")).unwrap();
    fs::write(
        target.path().join("refs/remotes/origin/main"),
        format!("{PACKED_CLONE_C3}\n"),
    )
    .unwrap();
    let mut mirror = Mirror::new(source, PACKED_CLONE_C3);

    let response = ops::run(
        Some("http://gateway.invalid"),
        Some(CONFIG),
        r#"{"op":"fetch","branch":"main"}"#,
        &mut mirror,
        target.path(),
    );
    let value = data(&response);
    assert_eq!(value["objects_written"], json!(0), "{value}");
    assert_eq!(value["previous_sha"], json!(PACKED_CLONE_C3));
    assert!(response.summary.contains("already"), "{}", response.summary);
    assert_eq!(mirror.requests.borrow().len(), 1, "only the ref lookup");
}

#[test]
fn a_signed_commit_is_rebuilt_with_its_signature() {
    let source = Fixture::new();
    source.write_file("a.txt", b"one");
    source.commit("first");
    source.write_file("a.txt", b"two");
    let tip = source.commit_signed("second, signed");
    let target = empty_repo();
    let mut mirror = Mirror::new(source.git_dir(), &tip);

    let value = fetch(
        &mut mirror,
        target.path(),
        r#"{"op":"fetch","remote":"upstream"}"#,
    );
    assert_eq!(value["ok"], json!(true), "{value}");
    assert_eq!(value["remote_ref"], json!("refs/remotes/upstream/main"));
    assert_eq!(
        reachable(target.path(), &tip),
        reachable(&source.git_dir(), &tip)
    );
}

#[test]
fn an_object_that_does_not_hash_to_its_sha_is_refused_and_nothing_is_written() {
    let source = fixture_dir("packed_clone");
    let target = empty_repo();
    let mut mirror = Mirror::new(source.clone(), PACKED_CLONE_C3);
    let (_, c3) = mirror.read(PACKED_CLONE_C3);
    let (_, root) = mirror.read(&parse_commit(&c3).unwrap().tree);
    let a_txt = parse_tree(&root)
        .unwrap()
        .into_iter()
        .find(|e| e.name == "a.txt")
        .unwrap();
    mirror.tampered.push(a_txt.sha.clone());

    let value = fetch(&mut mirror, target.path(), r#"{"op":"fetch"}"#);
    assert_eq!(value["error_kind"], json!("response_invalid"), "{value}");
    assert!(
        value["message"].as_str().unwrap().contains(&a_txt.sha),
        "{value}"
    );
    assert_eq!(
        fs::read_dir(target.path().join("objects")).unwrap().count(),
        0,
        "no object written"
    );
    assert!(!target.path().join("refs").exists(), "no ref written");
}

#[test]
fn a_branch_the_repo_does_not_have_is_not_found() {
    let target = empty_repo();
    let mut mirror = Mirror::new(fixture_dir("packed_clone"), PACKED_CLONE_C3);
    let value = fetch(
        &mut mirror,
        target.path(),
        r#"{"op":"fetch","branch":"nope"}"#,
    );
    assert_eq!(value["error_kind"], json!("not_found"), "{value}");
    assert!(
        value["message"].as_str().unwrap().contains("nope"),
        "{value}"
    );
}

#[test]
fn an_unsafe_remote_name_is_refused_before_any_request() {
    let target = empty_repo();
    let mut mirror = Mirror::new(fixture_dir("packed_clone"), PACKED_CLONE_C3);
    let value = fetch(
        &mut mirror,
        target.path(),
        r#"{"op":"fetch","remote":"../../hooks"}"#,
    );
    assert_eq!(value["error_kind"], json!("invalid_input"), "{value}");
    assert!(mirror.requests.borrow().is_empty());
}
