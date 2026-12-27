//! What the agent may ask this tool to do: `{"op": "push"|"fetch"|"branch_view"|"pr_create"|
//! "pr_view"|"pr_list"|"pr_merge"|"pr_edit"|"run_list"|"run_jobs"|"job_log"|"run_rerun_failed"|
//! "pr_close"|"branch_delete"|"pr_enqueue", ...}`. Every op-specific field is validated here, and the
//! `repo` field every op takes is read here; which repos may be named and *whether an op is
//! even allowed* lives in `config:` (see [`crate::config`]) and is checked by [`crate::ops`].
//!
//! A field set to `""`, `0`, `false` or `null` counts as absent, so a model that fills every
//! schema property on every call (OpenAI's strict function calling does) sends the same request
//! as one that sends only the op's own fields. No field gives one of those values a meaning of
//! its own: every boolean defaults to `false`, and an absent string or number means unset.

use std::path::{Component, Path};

use serde_json::{Map, Value};

use crate::log::{DEFAULT_LOG_TAIL_LINES, MAX_LOG_TAIL_LINES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushInput {
    /// Where the local git repository is, relative to the tool's workdir.
    pub repo_path: String,
    /// The local commit this push must land on the remote ref, as a 40-character hex SHA.
    pub head_sha: String,
    pub remote_branch: String,
    pub force: bool,
    /// The lease: the commit `remote_branch` must hold for the push to land, lowercased;
    /// [`NO_BRANCH_SHA`] means the branch must not exist yet. `None` pushes without a lease.
    pub expected_remote_sha: Option<String>,
}

/// An `expected_remote_sha` of forty zeros: the branch must not exist yet. An empty string
/// would mean "absent", like every other empty field.
pub const NO_BRANCH_SHA: &str = "0000000000000000000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchInput {
    /// Where the local git repository is, relative to the tool's workdir.
    pub repo_path: String,
    /// The branch on the pinned repo to fetch; `None` (with no `number`) means its default
    /// branch. Never `Some` together with `number`.
    pub branch: Option<String>,
    /// A pull request whose head commit to fetch instead of a branch.
    pub number: Option<u64>,
    /// The remote name the remote-tracking ref is written under: `refs/remotes/<remote>/<branch>`,
    /// or `refs/remotes/<remote>/pull/<number>/head`.
    pub remote: String,
    /// Keep at most this many commits below and including the tip (git's `--depth`); `None`
    /// fetches every commit the repository lacks.
    pub depth: Option<u64>,
}

/// `branch_view`: whether a branch exists on the pinned repo, and its tip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchViewInput {
    /// The branch to read; `None` means the repo's default branch.
    pub branch: Option<String>,
}

/// Where a pull request body comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodySource {
    /// `body`: the text the caller passed.
    Inline(String),
    /// `body_file`: a relative path, already checked by [`check_body_file_path`], to a file in
    /// the tool's work folder whose bytes are the body.
    File(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCreateInput {
    pub title: String,
    pub body: Option<BodySource>,
    /// The branch carrying the change, `owner:branch` or a bare branch name (same-repo).
    pub head: String,
    pub base: String,
    /// Open the pull request as a draft. Defaults to `false`.
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrViewInput {
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrListInput {
    pub state: Option<String>,
    pub head: Option<String>,
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrMergeInput {
    pub number: u64,
    /// Absent means the first of `config.merge_methods`.
    pub method: Option<String>,
    /// The head the caller last saw; GitHub refuses the merge if the PR's head has moved.
    pub expected_head_sha: String,
    pub message: Option<String>,
}

/// `pr_edit`: at least one of `title` and `body` is `Some`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrEditInput {
    pub number: u64,
    pub title: Option<String>,
    pub body: Option<BodySource>,
}

/// `run_list`: the workflow runs for one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunListInput {
    /// The commit, as a 40-character hex SHA, lowercased.
    pub head_sha: String,
}

/// `run_jobs`: the jobs of one run's latest attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunJobsInput {
    pub run_id: u64,
}

/// `job_log`: one job's log, cut to its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLogInput {
    pub job_id: u64,
    /// Lines to keep from the end, 1 to [`MAX_LOG_TAIL_LINES`]; absent means
    /// [`DEFAULT_LOG_TAIL_LINES`].
    pub tail_lines: usize,
}

/// `run_rerun_failed`: rerun one run's failed jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRerunInput {
    pub run_id: u64,
}

/// `pr_close`: close one pull request, after posting `comment` on it when given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCloseInput {
    pub number: u64,
    /// Posted verbatim as a conversation comment before the close; `None` posts nothing.
    pub comment: Option<String>,
}

/// `branch_delete`: delete one branch of the pinned repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchDeleteInput {
    /// A valid git ref name ([`is_valid_ref_name`]), without `refs/heads/`.
    pub branch: String,
}

/// `pr_enqueue`: add one pull request to its base branch's merge queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrEnqueueInput {
    pub number: u64,
    /// The head the caller last saw, as a 40-character hex SHA, lowercased.
    pub expected_head_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Push(PushInput),
    Fetch(FetchInput),
    BranchView(BranchViewInput),
    PrCreate(PrCreateInput),
    PrView(PrViewInput),
    PrList(PrListInput),
    PrMerge(PrMergeInput),
    PrEdit(PrEditInput),
    RunList(RunListInput),
    RunJobs(RunJobsInput),
    JobLog(JobLogInput),
    RunRerunFailed(RunRerunInput),
    PrClose(PrCloseInput),
    BranchDelete(BranchDeleteInput),
    PrEnqueue(PrEnqueueInput),
}

impl Input {
    /// The op's name, as [`OPS`] lists it.
    pub fn op(&self) -> &'static str {
        match self {
            Input::Push(_) => "push",
            Input::Fetch(_) => "fetch",
            Input::BranchView(_) => "branch_view",
            Input::PrCreate(_) => "pr_create",
            Input::PrView(_) => "pr_view",
            Input::PrList(_) => "pr_list",
            Input::PrMerge(_) => "pr_merge",
            Input::PrEdit(_) => "pr_edit",
            Input::RunList(_) => "run_list",
            Input::RunJobs(_) => "run_jobs",
            Input::JobLog(_) => "job_log",
            Input::RunRerunFailed(_) => "run_rerun_failed",
            Input::PrClose(_) => "pr_close",
            Input::BranchDelete(_) => "branch_delete",
            Input::PrEnqueue(_) => "pr_enqueue",
        }
    }
}

/// One call: the repo it names, if any, and the operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The `repo` field, as the caller wrote it; `None` when absent (or `""`/`null`). Which
    /// pinned repo it resolves to is decided by [`crate::ops`].
    pub repo: Option<String>,
    pub input: Input,
}

/// Parse the tool input, `repo` dropped. The `Err` string is the agent-facing `invalid_input`
/// message.
pub fn parse_input(data: &str) -> Result<Input, String> {
    parse_request(data).map(|request| request.input)
}

/// Every op name `parse_request` accepts, in the order the unknown-op refusal lists them. The
/// manifest's `op` enum and its description name exactly these (`tests/definition_budget.rs`).
pub const OPS: &[&str] = &[
    "push",
    "fetch",
    "branch_view",
    "pr_create",
    "pr_view",
    "pr_list",
    "pr_merge",
    "pr_edit",
    "run_list",
    "run_jobs",
    "job_log",
    "run_rerun_failed",
    "pr_close",
    "branch_delete",
    "pr_enqueue",
];

/// Parse the tool input with the `repo` field every op accepts. The `Err` string is the
/// agent-facing `invalid_input` message.
pub fn parse_request(data: &str) -> Result<Request, String> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return Err("no input; expected {\"op\": ...}".to_string());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|e| format!("input is not valid JSON: {e}"))?;
    let Value::Object(mut map) = value else {
        return Err("input must be a JSON object with an \"op\" field".to_string());
    };
    let op = match map.remove("op") {
        Some(Value::String(op)) => op,
        Some(other) => return Err(format!("\"op\" must be a string, got {other}")),
        None => return Err("\"op\" is required".to_string()),
    };
    map.retain(|_, value| !is_empty_value(value));
    let repo = take_string(&mut map, "repo")?;
    let input = match op.as_str() {
        "push" => parse_push(map).map(Input::Push),
        "fetch" => parse_fetch(map).map(Input::Fetch),
        "branch_view" => parse_branch_view(map).map(Input::BranchView),
        "pr_create" => parse_pr_create(map).map(Input::PrCreate),
        "pr_view" => parse_pr_view(map).map(Input::PrView),
        "pr_list" => parse_pr_list(map).map(Input::PrList),
        "pr_merge" => parse_pr_merge(map).map(Input::PrMerge),
        "pr_edit" => parse_pr_edit(map).map(Input::PrEdit),
        "run_list" => parse_run_list(map).map(Input::RunList),
        "run_jobs" => parse_run_jobs(map).map(Input::RunJobs),
        "job_log" => parse_job_log(map).map(Input::JobLog),
        "run_rerun_failed" => parse_run_rerun_failed(map).map(Input::RunRerunFailed),
        "pr_close" => parse_pr_close(map).map(Input::PrClose),
        "branch_delete" => parse_branch_delete(map).map(Input::BranchDelete),
        "pr_enqueue" => parse_pr_enqueue(map).map(Input::PrEnqueue),
        other => Err(format!(
            "\"op\" must be one of {}, got {other:?}",
            OPS.join(", ")
        )),
    }?;
    Ok(Request { repo, input })
}

/// `""`, `0`, `false` or `null`: what a strict-mode caller sends for a field it is not using.
fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(_) | Value::Object(_) => false,
    }
}

fn take_string(map: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match map.remove(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(other) => Err(format!("\"{key}\" must be a string, got {other}")),
    }
}

fn require_string(map: &mut Map<String, Value>, key: &str) -> Result<String, String> {
    take_string(map, key)?.ok_or_else(|| format!("\"{key}\" is required"))
}

fn require_sha(map: &mut Map<String, Value>, key: &str) -> Result<String, String> {
    take_sha(map, key)?.ok_or_else(|| format!("\"{key}\" is required"))
}

fn take_sha(map: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match take_string(map, key)? {
        None => Ok(None),
        Some(value) if value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(value.to_lowercase()))
        }
        Some(value) => Err(format!(
            "\"{key}\" must be a 40-character hex commit SHA, got {value:?}"
        )),
    }
}

fn take_bool(map: &mut Map<String, Value>, key: &str) -> Result<bool, String> {
    match map.remove(key) {
        None => Ok(false),
        Some(Value::Bool(value)) => Ok(value),
        Some(other) => Err(format!("\"{key}\" must be a boolean, got {other}")),
    }
}

fn require_number(map: &mut Map<String, Value>, key: &str) -> Result<u64, String> {
    take_number(map, key)?.ok_or_else(|| format!("\"{key}\" is required"))
}

fn take_number(map: &mut Map<String, Value>, key: &str) -> Result<Option<u64>, String> {
    match map.remove(key) {
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("\"{key}\" must be a positive integer, got {value}")),
        None => Ok(None),
    }
}

/// Refuse the first field of `map` outside `allowed`, naming it and `op` and listing the fields
/// `op` takes, `repo` last (it was taken before this check runs).
fn reject_unknown(map: &Map<String, Value>, op: &str, allowed: &[&str]) -> Result<(), String> {
    if let Some(key) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!(
            "'{key}' is not a field of {op}; {op} takes {}, repo",
            allowed.join(", ")
        ));
    }
    Ok(())
}

fn parse_push(mut map: Map<String, Value>) -> Result<PushInput, String> {
    reject_unknown(
        &map,
        "push",
        &[
            "repo_path",
            "head_sha",
            "remote_branch",
            "force",
            "expected_remote_sha",
        ],
    )?;
    Ok(PushInput {
        repo_path: take_string(&mut map, "repo_path")?.unwrap_or_else(|| ".".to_string()),
        head_sha: require_sha(&mut map, "head_sha")?,
        remote_branch: require_string(&mut map, "remote_branch")?,
        force: take_bool(&mut map, "force")?,
        expected_remote_sha: take_sha(&mut map, "expected_remote_sha")?,
    })
}

/// Whether `name` is safe as part of a ref path: git's `check-ref-format` rules, which also
/// keep it from climbing out of `refs/` (no `..`, no empty or dot-led component).
pub fn is_valid_ref_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains("@{")
        && !name.ends_with('.')
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
        && !name
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || b" ~^:?*[\\".contains(&b))
}

fn take_ref_name(map: &mut Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match take_string(map, key)? {
        Some(name) if !is_valid_ref_name(&name) => Err(format!(
            "\"{key}\" is not a valid git ref name, got {name:?}"
        )),
        other => Ok(other),
    }
}

fn parse_fetch(mut map: Map<String, Value>) -> Result<FetchInput, String> {
    reject_unknown(
        &map,
        "fetch",
        &["repo_path", "branch", "number", "remote", "depth"],
    )?;
    let input = FetchInput {
        repo_path: take_string(&mut map, "repo_path")?.unwrap_or_else(|| ".".to_string()),
        branch: take_ref_name(&mut map, "branch")?,
        number: take_number(&mut map, "number")?,
        remote: take_ref_name(&mut map, "remote")?.unwrap_or_else(|| "origin".to_string()),
        depth: take_number(&mut map, "depth")?,
    };
    if input.branch.is_some() && input.number.is_some() {
        return Err(
            "give \"branch\" or \"number\", not both: \"number\" fetches a pull request's head \
             commit, \"branch\" a branch's tip"
                .to_string(),
        );
    }
    Ok(input)
}

fn parse_branch_view(mut map: Map<String, Value>) -> Result<BranchViewInput, String> {
    reject_unknown(&map, "branch_view", &["branch"])?;
    Ok(BranchViewInput {
        branch: take_ref_name(&mut map, "branch")?,
    })
}

/// Whether `path` may name a body file: relative to the tool's work folder, with no `..`
/// component anywhere (even one that would stay inside). The `Err` is the `invalid_input`
/// message.
pub fn check_body_file_path(path: &str) -> Result<(), String> {
    let shape = Path::new(path);
    if shape.has_root() {
        return Err(format!(
            "\"body_file\" must be a path relative to the work folder, got {path:?}"
        ));
    }
    if shape.components().any(|part| part == Component::ParentDir) {
        return Err(format!(
            "\"body_file\" must not contain a \"..\" component, got {path:?}"
        ));
    }
    Ok(())
}

/// `body` or `body_file`, never both. A `body_file` is shape-checked here; it is read later,
/// by the op, before its first request.
fn take_body(map: &mut Map<String, Value>) -> Result<Option<BodySource>, String> {
    let inline = take_string(map, "body")?;
    let file = take_string(map, "body_file")?;
    match (inline, file) {
        (Some(_), Some(_)) => Err(
            "give either \"body\" or \"body_file\", not both: \"body_file\" sends a file's \
             bytes as the body"
                .to_string(),
        ),
        (Some(text), None) => Ok(Some(BodySource::Inline(text))),
        (None, Some(path)) => {
            check_body_file_path(&path)?;
            Ok(Some(BodySource::File(path)))
        }
        (None, None) => Ok(None),
    }
}

fn parse_pr_create(mut map: Map<String, Value>) -> Result<PrCreateInput, String> {
    reject_unknown(
        &map,
        "pr_create",
        &["title", "body", "body_file", "head", "base", "draft"],
    )?;
    Ok(PrCreateInput {
        title: require_string(&mut map, "title")?,
        body: take_body(&mut map)?,
        head: require_string(&mut map, "head")?,
        base: require_string(&mut map, "base")?,
        draft: take_bool(&mut map, "draft")?,
    })
}

fn parse_pr_view(mut map: Map<String, Value>) -> Result<PrViewInput, String> {
    reject_unknown(&map, "pr_view", &["number"])?;
    Ok(PrViewInput {
        number: require_number(&mut map, "number")?,
    })
}

fn parse_pr_list(mut map: Map<String, Value>) -> Result<PrListInput, String> {
    reject_unknown(&map, "pr_list", &["state", "head", "base"])?;
    Ok(PrListInput {
        state: take_string(&mut map, "state")?,
        head: take_string(&mut map, "head")?,
        base: take_string(&mut map, "base")?,
    })
}

fn parse_pr_merge(mut map: Map<String, Value>) -> Result<PrMergeInput, String> {
    reject_unknown(
        &map,
        "pr_merge",
        &["number", "method", "expected_head_sha", "message"],
    )?;
    Ok(PrMergeInput {
        number: require_number(&mut map, "number")?,
        method: take_string(&mut map, "method")?,
        expected_head_sha: require_sha(&mut map, "expected_head_sha")?,
        message: take_string(&mut map, "message")?,
    })
}

fn parse_pr_edit(mut map: Map<String, Value>) -> Result<PrEditInput, String> {
    reject_unknown(&map, "pr_edit", &["number", "title", "body", "body_file"])?;
    let number = require_number(&mut map, "number")?;
    let title = take_string(&mut map, "title")?;
    let body = take_body(&mut map)?;
    if title.is_none() && body.is_none() {
        return Err("pr_edit needs at least one of title, body, body_file".to_string());
    }
    Ok(PrEditInput {
        number,
        title,
        body,
    })
}

fn parse_run_list(mut map: Map<String, Value>) -> Result<RunListInput, String> {
    reject_unknown(&map, "run_list", &["head_sha"])?;
    Ok(RunListInput {
        head_sha: require_sha(&mut map, "head_sha")?,
    })
}

fn parse_run_jobs(mut map: Map<String, Value>) -> Result<RunJobsInput, String> {
    reject_unknown(&map, "run_jobs", &["run_id"])?;
    Ok(RunJobsInput {
        run_id: require_number(&mut map, "run_id")?,
    })
}

fn parse_job_log(mut map: Map<String, Value>) -> Result<JobLogInput, String> {
    reject_unknown(&map, "job_log", &["job_id", "tail_lines"])?;
    let job_id = require_number(&mut map, "job_id")?;
    // `0` was dropped as absent with every other empty value, so it reads as the default.
    let tail_lines = match map.remove("tail_lines") {
        None => DEFAULT_LOG_TAIL_LINES,
        Some(value) => match value.as_u64() {
            Some(n) if (1..=MAX_LOG_TAIL_LINES as u64).contains(&n) => n as usize,
            _ => {
                return Err(format!(
                    "\"tail_lines\" must be an integer from 1 to {MAX_LOG_TAIL_LINES}, got {value}"
                ))
            }
        },
    };
    Ok(JobLogInput { job_id, tail_lines })
}

fn parse_run_rerun_failed(mut map: Map<String, Value>) -> Result<RunRerunInput, String> {
    reject_unknown(&map, "run_rerun_failed", &["run_id"])?;
    Ok(RunRerunInput {
        run_id: require_number(&mut map, "run_id")?,
    })
}

fn parse_pr_close(mut map: Map<String, Value>) -> Result<PrCloseInput, String> {
    reject_unknown(&map, "pr_close", &["number", "comment"])?;
    Ok(PrCloseInput {
        number: require_number(&mut map, "number")?,
        comment: take_string(&mut map, "comment")?,
    })
}

fn parse_branch_delete(mut map: Map<String, Value>) -> Result<BranchDeleteInput, String> {
    reject_unknown(&map, "branch_delete", &["branch"])?;
    Ok(BranchDeleteInput {
        branch: take_ref_name(&mut map, "branch")?
            .ok_or_else(|| "\"branch\" is required".to_string())?,
    })
}

fn parse_pr_enqueue(mut map: Map<String, Value>) -> Result<PrEnqueueInput, String> {
    reject_unknown(&map, "pr_enqueue", &["number", "expected_head_sha"])?;
    Ok(PrEnqueueInput {
        number: require_number(&mut map, "number")?,
        expected_head_sha: require_sha(&mut map, "expected_head_sha")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_op_takes_an_optional_repo() {
        let sha = "a".repeat(40);
        for sparse in [
            serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "feature-x"}),
            serde_json::json!({"op": "fetch"}),
            serde_json::json!({"op": "pr_create", "title": "t", "head": "h", "base": "main"}),
            serde_json::json!({"op": "pr_edit", "number": 3, "title": "t"}),
            serde_json::json!({"op": "pr_view", "number": 3}),
            serde_json::json!({"op": "pr_list"}),
            serde_json::json!({"op": "pr_merge", "number": 3, "expected_head_sha": sha}),
        ] {
            let bare = parse_request(&sparse.to_string()).unwrap();
            assert_eq!(bare.repo, None, "{sparse}");
            let mut named = sparse.clone();
            named["repo"] = serde_json::json!("globex/gadgets");
            let named = parse_request(&named.to_string()).unwrap();
            assert_eq!(named.repo.as_deref(), Some("globex/gadgets"), "{sparse}");
            assert_eq!(named.input, bare.input, "{sparse}");
            let mut empty = sparse.clone();
            empty["repo"] = serde_json::json!("");
            assert_eq!(parse_request(&empty.to_string()).unwrap(), bare, "{sparse}");
        }
    }

    #[test]
    fn a_non_string_repo_is_refused() {
        let err = parse_input(r#"{"op":"pr_list","repo":7}"#).unwrap_err();
        assert_eq!(err, "\"repo\" must be a string, got 7");
    }

    #[test]
    fn parses_a_push() {
        let sha = "a".repeat(40);
        let input = parse_input(&format!(
            r#"{{"op":"push","head_sha":"{sha}","remote_branch":"feature-x"}}"#
        ))
        .unwrap();
        assert_eq!(
            input,
            Input::Push(PushInput {
                repo_path: ".".to_string(),
                head_sha: sha,
                remote_branch: "feature-x".to_string(),
                force: false,
                expected_remote_sha: None,
            })
        );
    }

    #[test]
    fn parses_a_fetch_with_its_defaults() {
        assert_eq!(
            parse_input(r#"{"op":"fetch"}"#).unwrap(),
            Input::Fetch(FetchInput {
                repo_path: ".".to_string(),
                branch: None,
                number: None,
                remote: "origin".to_string(),
                depth: None,
            })
        );
        assert_eq!(
            parse_input(r#"{"op":"fetch","branch":"feature/x","remote":"upstream"}"#).unwrap(),
            Input::Fetch(FetchInput {
                repo_path: ".".to_string(),
                branch: Some("feature/x".to_string()),
                number: None,
                remote: "upstream".to_string(),
                depth: None,
            })
        );
    }

    #[test]
    fn rejects_a_fetch_ref_name_that_could_leave_refs() {
        for bad in [
            "../../HEAD",
            "a/../b",
            "/main",
            "main/",
            ".hidden",
            "main.lock",
            "has space",
            "a//b",
            " ",
        ] {
            let err = parse_input(&format!(r#"{{"op":"fetch","branch":{bad:?}}}"#)).unwrap_err();
            assert!(err.contains("branch"), "{bad}: {err}");
        }
        let err = parse_input(r#"{"op":"fetch","remote":"../x"}"#).unwrap_err();
        assert!(err.contains("remote"), "{err}");
        // An empty name is an absent one: the default branch and the `origin` remote.
        assert_eq!(
            parse_input(r#"{"op":"fetch","branch":"","remote":""}"#).unwrap(),
            parse_input(r#"{"op":"fetch"}"#).unwrap()
        );
    }

    #[test]
    fn rejects_a_short_sha() {
        let err = parse_input(r#"{"op":"push","head_sha":"abc","remote_branch":"x"}"#).unwrap_err();
        assert!(err.contains("head_sha"), "{err}");
    }

    #[test]
    fn rejects_an_unknown_op() {
        let err = parse_input(r#"{"op":"delete_repo"}"#).unwrap_err();
        assert!(err.contains("delete_repo"), "{err}");
    }

    #[test]
    fn the_unknown_op_message_lists_every_op_fetch_included() {
        let err = parse_input(r#"{"op":"delete_repo"}"#).unwrap_err();
        assert_eq!(
            err,
            "\"op\" must be one of push, fetch, branch_view, pr_create, pr_view, pr_list, \
             pr_merge, pr_edit, run_list, run_jobs, job_log, run_rerun_failed, pr_close, \
             branch_delete, pr_enqueue, got \"delete_repo\""
        );
    }

    #[test]
    fn every_name_in_ops_parses_as_a_known_op() {
        for op in OPS {
            // A known op with no fields either parses or names a missing field; only an unknown
            // one gets the op-list refusal.
            if let Err(err) = parse_input(&format!(r#"{{"op":"{op}"}}"#)) {
                assert!(!err.starts_with("\"op\" must be one of"), "{op}: {err}");
            }
        }
    }

    #[test]
    fn a_name_outside_ops_is_refused_listing_every_op() {
        let err = parse_input(r#"{"op":"pr_veiw","number":1}"#).unwrap_err();
        assert_eq!(
            err,
            format!("\"op\" must be one of {}, got \"pr_veiw\"", OPS.join(", "))
        );
        for op in OPS {
            assert!(err.contains(&format!(" {op},")), "{op} missing from {err}");
        }
    }

    /// The fields each op takes, as its unknown-field refusal lists them (`repo` last).
    fn takes(op: &str) -> &'static str {
        match op {
            "push" => "repo_path, head_sha, remote_branch, force, expected_remote_sha, repo",
            "fetch" => "repo_path, branch, number, remote, depth, repo",
            "branch_view" => "branch, repo",
            "pr_create" => "title, body, body_file, head, base, draft, repo",
            "pr_view" => "number, repo",
            "pr_list" => "state, head, base, repo",
            "pr_merge" => "number, method, expected_head_sha, message, repo",
            "pr_edit" => "number, title, body, body_file, repo",
            "run_list" => "head_sha, repo",
            "run_jobs" | "run_rerun_failed" => "run_id, repo",
            "job_log" => "job_id, tail_lines, repo",
            "pr_close" => "number, comment, repo",
            "branch_delete" => "branch, repo",
            "pr_enqueue" => "number, expected_head_sha, repo",
            other => panic!("no field list for {other}"),
        }
    }

    fn unknown_field(field: &str, op: &str) -> String {
        format!("'{field}' is not a field of {op}; {op} takes {}", takes(op))
    }

    #[test]
    fn rejects_an_unknown_field() {
        let err = parse_input(r#"{"op":"pr_view","number":1,"extra":true}"#).unwrap_err();
        assert_eq!(
            err,
            "'extra' is not a field of pr_view; pr_view takes number, repo"
        );
        let err = parse_input(r#"{"op":"pr_view","number":1,"title":"x"}"#).unwrap_err();
        assert_eq!(
            err,
            "'title' is not a field of pr_view; pr_view takes number, repo"
        );
        let err = parse_input(r#"{"op":"fetch","force":true}"#).unwrap_err();
        assert_eq!(
            err,
            "'force' is not a field of fetch; fetch takes repo_path, branch, number, remote, depth, repo"
        );
    }

    /// Every `input_schema` property, as a strict-mode model sends it on every call.
    fn strict_form(fields: Value) -> String {
        let mut full = serde_json::json!({
            "base": "", "body": "", "body_file": "", "branch": "", "comment": "", "depth": 0,
            "draft": false, "expected_head_sha": "", "expected_remote_sha": "", "force": false,
            "head": "", "head_sha": "", "message": "", "method": "", "job_id": 0, "number": 0,
            "op": "", "remote": "", "remote_branch": "", "repo_path": "", "run_id": 0,
            "state": "", "tail_lines": 0, "title": ""
        });
        assert_eq!(full.as_object().unwrap().len(), 24);
        for (key, value) in fields.as_object().unwrap() {
            full[key] = value.clone();
        }
        full.to_string()
    }

    #[test]
    fn empty_values_count_as_absent_for_every_op() {
        let sha = "a".repeat(40);
        for sparse in [
            serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "feature-x"}),
            serde_json::json!({"op": "fetch"}),
            serde_json::json!({"op": "pr_create", "title": "t", "head": "h", "base": "main"}),
            serde_json::json!({"op": "pr_view", "number": 3}),
            serde_json::json!({"op": "pr_list", "state": "open"}),
            serde_json::json!({"op": "pr_merge", "number": 3, "expected_head_sha": sha}),
            serde_json::json!({"op": "pr_create", "title": "t", "head": "h", "base": "main",
                               "body_file": "pr-body.md"}),
            serde_json::json!({"op": "pr_edit", "number": 3, "body_file": "pr-body.md"}),
            serde_json::json!({"op": "pr_edit", "number": 3, "title": "t", "body": "b"}),
            serde_json::json!({"op": "run_list", "head_sha": sha}),
            serde_json::json!({"op": "run_jobs", "run_id": 77}),
            serde_json::json!({"op": "job_log", "job_id": 555}),
            serde_json::json!({"op": "job_log", "job_id": 555, "tail_lines": 50}),
            serde_json::json!({"op": "run_rerun_failed", "run_id": 77}),
            serde_json::json!({"op": "pr_close", "number": 7}),
            serde_json::json!({"op": "pr_close", "number": 7, "comment": "closing\nfor now"}),
            serde_json::json!({"op": "branch_delete", "branch": "probe/ae30"}),
            serde_json::json!({"op": "pr_enqueue", "number": 7, "expected_head_sha": sha}),
            serde_json::json!({"op": "branch_view"}),
            serde_json::json!({"op": "branch_view", "branch": "feature"}),
            serde_json::json!({"op": "fetch", "number": 7, "depth": 1}),
            serde_json::json!({"op": "fetch", "branch": "main", "depth": 3, "repo_path": "w"}),
            serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "feature-x",
                               "expected_remote_sha": sha, "force": true}),
            serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "feature-x",
                               "expected_remote_sha": NO_BRANCH_SHA}),
        ] {
            assert_eq!(
                parse_input(&strict_form(sparse.clone())).unwrap(),
                parse_input(&sparse.to_string()).unwrap(),
                "{sparse}"
            );
        }
    }

    #[test]
    fn null_counts_as_absent() {
        assert_eq!(
            parse_input(r#"{"op":"fetch","branch":null,"remote":null,"title":null}"#).unwrap(),
            parse_input(r#"{"op":"fetch"}"#).unwrap()
        );
    }

    #[test]
    fn number_zero_is_the_missing_number_refusal() {
        for op in ["pr_view", "pr_merge", "pr_edit", "pr_close", "pr_enqueue"] {
            let zero = parse_input(&format!(r#"{{"op":"{op}","number":0}}"#)).unwrap_err();
            let missing = parse_input(&format!(r#"{{"op":"{op}"}}"#)).unwrap_err();
            assert_eq!(zero, missing);
            assert_eq!(zero, "\"number\" is required");
        }
    }

    #[test]
    fn a_non_empty_foreign_field_is_still_refused() {
        for (field, value) in [
            ("title", serde_json::json!("x")),
            ("force", serde_json::json!(true)),
            ("run_id", serde_json::json!(4)),
            ("body_file", serde_json::json!("x")),
        ] {
            let mut input = serde_json::json!({"op": "fetch"});
            input[field] = value;
            let err = parse_input(&strict_form(input)).unwrap_err();
            assert_eq!(err, unknown_field(field, "fetch"));
        }
    }

    #[test]
    fn parses_pr_merge() {
        let sha = "A".repeat(40);
        let input = parse_input(&format!(
            r#"{{"op":"pr_merge","number":7,"method":"squash","expected_head_sha":"{sha}"}}"#
        ))
        .unwrap();
        assert_eq!(
            input,
            Input::PrMerge(PrMergeInput {
                number: 7,
                method: Some("squash".to_string()),
                expected_head_sha: "a".repeat(40),
                message: None,
            })
        );
    }

    #[test]
    fn pr_merge_requires_the_expected_head_sha() {
        let err = parse_input(r#"{"op":"pr_merge","number":7}"#).unwrap_err();
        assert!(err.contains("expected_head_sha"), "{err}");
    }

    #[test]
    fn parses_pr_edit_with_each_body_source() {
        assert_eq!(
            parse_input(r#"{"op":"pr_edit","number":12,"body_file":"docs/pr-body.md"}"#).unwrap(),
            Input::PrEdit(PrEditInput {
                number: 12,
                title: None,
                body: Some(BodySource::File("docs/pr-body.md".to_string())),
            })
        );
        assert_eq!(
            parse_input(r#"{"op":"pr_edit","number":12,"title":"New","body":"text"}"#).unwrap(),
            Input::PrEdit(PrEditInput {
                number: 12,
                title: Some("New".to_string()),
                body: Some(BodySource::Inline("text".to_string())),
            })
        );
    }

    #[test]
    fn pr_edit_needs_something_to_change() {
        for input in [
            r#"{"op":"pr_edit","number":12}"#,
            r#"{"op":"pr_edit","number":12,"title":"","body":null,"body_file":""}"#,
        ] {
            assert_eq!(
                parse_input(input).unwrap_err(),
                "pr_edit needs at least one of title, body, body_file",
                "{input}"
            );
        }
    }

    #[test]
    fn body_and_body_file_together_are_refused_naming_both() {
        for op in [
            r#""op":"pr_create","title":"t","head":"h","base":"main""#,
            r#""op":"pr_edit","number":1"#,
        ] {
            let err =
                parse_input(&format!(r#"{{{op},"body":"x","body_file":"y.md"}}"#)).unwrap_err();
            assert!(
                err.contains("\"body\"") && err.contains("\"body_file\""),
                "{err}"
            );
        }
    }

    #[test]
    fn a_body_file_must_stay_relative_with_no_parent_component() {
        for bad in [
            "/etc/passwd",
            "../outside.md",
            "a/../../b.md",
            "a/../b.md",
            "/sub/x.md",
        ] {
            let err = check_body_file_path(bad).unwrap_err();
            assert!(err.starts_with("\"body_file\""), "{bad}: {err}");
            assert!(err.contains(&format!("{bad:?}")), "{bad}: {err}");
        }
        for good in [
            "pr-body.md",
            "docs/pr-body.md",
            "./pr-body.md",
            "a/./b.md",
            "..md",
        ] {
            assert_eq!(check_body_file_path(good), Ok(()), "{good}");
        }
    }

    #[test]
    fn body_file_is_refused_on_every_other_op() {
        let sha = "a".repeat(40);
        for input in [
            serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "x"}),
            serde_json::json!({"op": "fetch"}),
            serde_json::json!({"op": "pr_view", "number": 1}),
            serde_json::json!({"op": "pr_list"}),
            serde_json::json!({"op": "pr_merge", "number": 1, "expected_head_sha": sha}),
        ] {
            let mut input = input;
            input["body_file"] = serde_json::json!("x");
            let op = input["op"].as_str().unwrap();
            assert_eq!(
                parse_input(&input.to_string()).unwrap_err(),
                unknown_field("body_file", op),
                "{input}"
            );
        }
    }

    #[test]
    fn parses_the_actions_ops() {
        let sha = "AB".repeat(20);
        assert_eq!(
            parse_input(&format!(r#"{{"op":"run_list","head_sha":"{sha}"}}"#)).unwrap(),
            Input::RunList(RunListInput {
                head_sha: "ab".repeat(20)
            })
        );
        assert_eq!(
            parse_input(r#"{"op":"run_jobs","run_id":77}"#).unwrap(),
            Input::RunJobs(RunJobsInput { run_id: 77 })
        );
        assert_eq!(
            parse_input(r#"{"op":"job_log","job_id":555}"#).unwrap(),
            Input::JobLog(JobLogInput {
                job_id: 555,
                tail_lines: DEFAULT_LOG_TAIL_LINES
            })
        );
        assert_eq!(DEFAULT_LOG_TAIL_LINES, 500);
        for tail_lines in [1, 50, 5000] {
            assert_eq!(
                parse_input(&format!(
                    r#"{{"op":"job_log","job_id":555,"tail_lines":{tail_lines}}}"#
                ))
                .unwrap(),
                Input::JobLog(JobLogInput {
                    job_id: 555,
                    tail_lines
                })
            );
        }
        assert_eq!(
            parse_input(r#"{"op":"run_rerun_failed","run_id":77}"#).unwrap(),
            Input::RunRerunFailed(RunRerunInput { run_id: 77 })
        );
    }

    #[test]
    fn run_list_needs_a_full_hex_head_sha() {
        for bad in [
            r#"{"op":"run_list"}"#.to_string(),
            r#"{"op":"run_list","head_sha":"abc123"}"#.to_string(),
            format!(r#"{{"op":"run_list","head_sha":"{}"}}"#, "g".repeat(40)),
            r#"{"op":"run_list","head_sha":7}"#.to_string(),
        ] {
            let err = parse_input(&bad).unwrap_err();
            assert!(err.contains("\"head_sha\""), "{bad}: {err}");
        }
    }

    #[test]
    fn run_and_job_ids_must_be_positive_integers() {
        for (op, key) in [
            ("run_jobs", "run_id"),
            ("run_rerun_failed", "run_id"),
            ("job_log", "job_id"),
        ] {
            let missing = parse_input(&format!(r#"{{"op":"{op}"}}"#)).unwrap_err();
            assert_eq!(missing, format!("\"{key}\" is required"));
            let zero = parse_input(&format!(r#"{{"op":"{op}","{key}":0}}"#)).unwrap_err();
            assert_eq!(zero, missing);
            for bad in ["-1", "\"77\"", "1.5"] {
                let err = parse_input(&format!(r#"{{"op":"{op}","{key}":{bad}}}"#)).unwrap_err();
                assert_eq!(
                    err,
                    format!("\"{key}\" must be a positive integer, got {bad}"),
                    "{op} {bad}"
                );
            }
        }
    }

    #[test]
    fn tail_lines_outside_its_range_is_refused_naming_the_range() {
        for bad in ["5001", "-1", "2.5", "\"50\"", "true"] {
            let err = parse_input(&format!(
                r#"{{"op":"job_log","job_id":1,"tail_lines":{bad}}}"#
            ))
            .unwrap_err();
            assert_eq!(
                err,
                format!("\"tail_lines\" must be an integer from 1 to 5000, got {bad}")
            );
        }
        // 0 is an empty value, so it reads as absent.
        assert_eq!(
            parse_input(r#"{"op":"job_log","job_id":1,"tail_lines":0}"#).unwrap(),
            parse_input(r#"{"op":"job_log","job_id":1}"#).unwrap()
        );
    }

    #[test]
    fn each_actions_op_refuses_the_fields_of_the_others() {
        let sha = "a".repeat(40);
        for (input, foreign) in [
            (
                serde_json::json!({"op": "run_list", "head_sha": sha}),
                "run_id",
            ),
            (serde_json::json!({"op": "run_jobs", "run_id": 1}), "job_id"),
            (
                serde_json::json!({"op": "run_jobs", "run_id": 1}),
                "head_sha",
            ),
            (serde_json::json!({"op": "job_log", "job_id": 1}), "run_id"),
            (
                serde_json::json!({"op": "run_rerun_failed", "run_id": 1}),
                "tail_lines",
            ),
            (
                serde_json::json!({"op": "run_rerun_failed", "run_id": 1}),
                "number",
            ),
            (serde_json::json!({"op": "pr_view", "number": 1}), "run_id"),
            (
                serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "x"}),
                "tail_lines",
            ),
        ] {
            let mut input = input;
            input[foreign] = serde_json::json!(if foreign == "head_sha" {
                serde_json::json!(sha)
            } else {
                serde_json::json!(5)
            });
            let op = input["op"].as_str().unwrap();
            assert_eq!(
                parse_input(&input.to_string()).unwrap_err(),
                unknown_field(foreign, op),
                "{input}"
            );
        }
    }

    #[test]
    fn parses_the_close_delete_and_enqueue_ops() {
        assert_eq!(
            parse_input(r#"{"op":"pr_close","number":7}"#).unwrap(),
            Input::PrClose(PrCloseInput {
                number: 7,
                comment: None
            })
        );
        assert_eq!(
            parse_input(r#"{"op":"pr_close","number":7,"comment":"  why\n\nbecause  "}"#).unwrap(),
            Input::PrClose(PrCloseInput {
                number: 7,
                comment: Some("  why\n\nbecause  ".to_string())
            })
        );
        assert_eq!(
            parse_input(r#"{"op":"branch_delete","branch":"probe/ae30"}"#).unwrap(),
            Input::BranchDelete(BranchDeleteInput {
                branch: "probe/ae30".to_string()
            })
        );
        assert_eq!(
            parse_input(&format!(
                r#"{{"op":"pr_enqueue","number":7,"expected_head_sha":"{}"}}"#,
                "AB".repeat(20)
            ))
            .unwrap(),
            Input::PrEnqueue(PrEnqueueInput {
                number: 7,
                expected_head_sha: "ab".repeat(20)
            })
        );
    }

    #[test]
    fn branch_delete_needs_a_valid_branch_name() {
        for bad in [
            r#"{"op":"branch_delete"}"#,
            r#"{"op":"branch_delete","branch":""}"#,
            r#"{"op":"branch_delete","branch":"../x"}"#,
            r#"{"op":"branch_delete","branch":"a b"}"#,
            r#"{"op":"branch_delete","branch":"main.lock"}"#,
        ] {
            let err = parse_input(bad).unwrap_err();
            assert!(err.starts_with("\"branch\""), "{bad}: {err}");
        }
    }

    #[test]
    fn comment_belongs_to_pr_close_and_expected_head_sha_not_to_it() {
        let sha = "a".repeat(40);
        for input in [
            serde_json::json!({"op": "push", "head_sha": sha, "remote_branch": "x"}),
            serde_json::json!({"op": "fetch"}),
            serde_json::json!({"op": "pr_create", "title": "t", "head": "h", "base": "main"}),
            serde_json::json!({"op": "pr_edit", "number": 1, "title": "t"}),
            serde_json::json!({"op": "pr_view", "number": 1}),
            serde_json::json!({"op": "pr_list"}),
            serde_json::json!({"op": "pr_merge", "number": 1, "expected_head_sha": sha}),
            serde_json::json!({"op": "run_list", "head_sha": sha}),
            serde_json::json!({"op": "run_jobs", "run_id": 1}),
            serde_json::json!({"op": "job_log", "job_id": 1}),
            serde_json::json!({"op": "run_rerun_failed", "run_id": 1}),
            serde_json::json!({"op": "branch_delete", "branch": "x"}),
            serde_json::json!({"op": "pr_enqueue", "number": 1, "expected_head_sha": sha}),
            serde_json::json!({"op": "branch_view", "branch": "x"}),
        ] {
            let mut input = input;
            input["comment"] = serde_json::json!("x");
            let op = input["op"].as_str().unwrap();
            assert_eq!(
                parse_input(&input.to_string()).unwrap_err(),
                unknown_field("comment", op),
                "{input}"
            );
        }
        let err = parse_input(&format!(
            r#"{{"op":"pr_close","number":1,"expected_head_sha":"{sha}"}}"#
        ))
        .unwrap_err();
        assert_eq!(
            err,
            "'expected_head_sha' is not a field of pr_close; pr_close takes number, comment, repo"
        );
    }

    #[test]
    fn pr_enqueue_needs_a_full_expected_head_sha() {
        for bad in [
            r#"{"op":"pr_enqueue","number":7}"#,
            r#"{"op":"pr_enqueue","number":7,"expected_head_sha":"abc"}"#,
        ] {
            let err = parse_input(bad).unwrap_err();
            assert!(err.contains("\"expected_head_sha\""), "{bad}: {err}");
        }
    }

    #[test]
    fn parses_branch_view_fetch_by_number_depth_and_a_lease() {
        assert_eq!(
            parse_input(r#"{"op":"branch_view"}"#).unwrap(),
            Input::BranchView(BranchViewInput { branch: None })
        );
        assert_eq!(
            parse_input(r#"{"op":"branch_view","branch":"transit/x"}"#).unwrap(),
            Input::BranchView(BranchViewInput {
                branch: Some("transit/x".to_string())
            })
        );
        assert_eq!(
            parse_input(r#"{"op":"fetch","number":7,"depth":2,"remote":"up"}"#).unwrap(),
            Input::Fetch(FetchInput {
                repo_path: ".".to_string(),
                branch: None,
                number: Some(7),
                remote: "up".to_string(),
                depth: Some(2),
            })
        );
        let sha = "A".repeat(40);
        let Input::Push(push) = parse_input(&format!(
            r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b","expected_remote_sha":"{sha}"}}"#
        ))
        .unwrap() else {
            panic!("not a push")
        };
        assert_eq!(push.expected_remote_sha, Some("a".repeat(40)));
        let Input::Push(push) = parse_input(&format!(
            r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b","expected_remote_sha":"{NO_BRANCH_SHA}"}}"#
        ))
        .unwrap() else {
            panic!("not a push")
        };
        assert_eq!(push.expected_remote_sha.as_deref(), Some(NO_BRANCH_SHA));
    }

    #[test]
    fn a_bad_depth_number_or_lease_is_refused_naming_the_field() {
        let sha = "a".repeat(40);
        for (input, field) in [
            (r#"{"op":"fetch","depth":-1}"#.to_string(), "depth"),
            (r#"{"op":"fetch","depth":1.5}"#.to_string(), "depth"),
            (r#"{"op":"fetch","depth":"3"}"#.to_string(), "depth"),
            (r#"{"op":"fetch","number":-1}"#.to_string(), "number"),
            (r#"{"op":"fetch","number":"7"}"#.to_string(), "number"),
            (
                format!(
                    r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b","expected_remote_sha":"abc"}}"#
                ),
                "expected_remote_sha",
            ),
            (
                format!(
                    r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b","expected_remote_sha":"{}"}}"#,
                    "g".repeat(40)
                ),
                "expected_remote_sha",
            ),
            (
                format!(r#"{{"op":"fetch","expected_remote_sha":"{sha}"}}"#),
                "expected_remote_sha",
            ),
            (
                format!(r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b","depth":2}}"#),
                "depth",
            ),
            (r#"{"op":"branch_view","number":3}"#.to_string(), "number"),
            (
                r#"{"op":"branch_view","branch":"a..b"}"#.to_string(),
                "branch",
            ),
            (
                r#"{"op":"branch_view","branch":"x.lock"}"#.to_string(),
                "branch",
            ),
        ] {
            let err = parse_input(&input).unwrap_err();
            assert!(err.contains(field), "{input}: {err}");
        }
    }

    #[test]
    fn a_fetch_names_a_branch_or_a_pull_request_not_both() {
        let err = parse_input(r#"{"op":"fetch","branch":"main","number":7}"#).unwrap_err();
        assert!(err.contains("\"branch\" or \"number\", not both"), "{err}");
    }

    #[test]
    fn zero_depth_and_an_empty_lease_are_absent() {
        let sha = "a".repeat(40);
        assert_eq!(
            parse_input(r#"{"op":"fetch","depth":0,"number":0}"#).unwrap(),
            parse_input(r#"{"op":"fetch"}"#).unwrap()
        );
        assert_eq!(
            parse_input(&format!(
                r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b","expected_remote_sha":""}}"#
            ))
            .unwrap(),
            parse_input(&format!(
                r#"{{"op":"push","head_sha":"{sha}","remote_branch":"b"}}"#
            ))
            .unwrap()
        );
    }
}
