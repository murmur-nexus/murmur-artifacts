//! GitHub REST/Git-Data-API request shapes and response parsing, addressed only as a path
//! relative to the credential gateway — never the real GitHub host directly — and carrying no
//! credential header of this tool's own making.
//!
//! Every function here is a pure translation between this crate's types and GitHub's JSON; the
//! actual HTTP call is [`crate::ops::Transport::request`], driven by [`crate::ops::run`].

use serde_json::{json, Value};

use crate::config::CommitIdentity;
use crate::git::date::{to_iso8601, Identity};
use crate::git::object::{Commit, TreeEntry};
use crate::git::rebuild::{RemoteCommit, RemoteIdentity, RemoteSignature};

/// `/repos/{owner}/{repo}`.
pub fn repo_base(repo: &str) -> String {
    format!("/repos/{repo}")
}

// ── reads used to plan a push ────────────────────────────────────────────────

pub fn get_repo_path(repo: &str) -> String {
    repo_base(repo)
}

/// `value["default_branch"]` from a `GET /repos/{owner}/{repo}` response.
pub fn default_branch(body: &Value) -> Result<String, String> {
    body.get("default_branch")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "GitHub's repo response has no default_branch".to_string())
}

/// `value["node_id"]` from a `GET /repos/{owner}/{repo}` response: the repository's GraphQL ID,
/// which `updateRefs` names it by.
pub fn repo_node_id(body: &Value) -> Result<String, String> {
    body.get("node_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "GitHub's repo response has no node_id".to_string())
}

pub fn get_ref_path(repo: &str, branch: &str) -> String {
    format!("{}/git/refs/heads/{branch}", repo_base(repo))
}

/// `value["object"]["sha"]` from a `GET .../git/refs/heads/{branch}` response.
pub fn ref_sha(body: &Value) -> Result<String, String> {
    body.get("object")
        .and_then(|object| object.get("sha"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "GitHub's ref response has no object.sha".to_string())
}

/// The tip of exactly `refs/heads/{branch}` in a 200 answer to `GET .../git/refs/heads/{branch}`,
/// or `None` when the answer names only other branches. GitHub answers that path with the one
/// ref when it exists, and otherwise with an array of every ref the name is a prefix of
/// (`feat` lists `feature` and `feature-x`), so an array is searched for the exact name and an
/// object whose `ref` is another name counts as absent too.
pub fn exact_branch_sha(body: &Value, branch: &str) -> Result<Option<String>, String> {
    let full = format!("refs/heads/{branch}");
    let names_other = |entry: &Value| {
        entry
            .get("ref")
            .and_then(Value::as_str)
            .is_some_and(|name| name != full)
    };
    match body {
        Value::Array(entries) => entries
            .iter()
            .find(|entry| entry.get("ref").and_then(Value::as_str) == Some(full.as_str()))
            .map(ref_sha)
            .transpose(),
        Value::Object(_) if names_other(body) => Ok(None),
        Value::Object(_) => ref_sha(body).map(Some),
        _ => Err("GitHub's ref response is neither a ref nor a list of refs".to_string()),
    }
}

// ── writes that reproduce a commit range ─────────────────────────────────────

pub fn create_blob_path(repo: &str) -> String {
    format!("{}/git/blobs", repo_base(repo))
}

pub fn create_blob_body(content: &[u8]) -> Value {
    json!({ "content": base64_encode(content), "encoding": "base64" })
}

pub fn create_tree_path(repo: &str) -> String {
    format!("{}/git/trees", repo_base(repo))
}

pub fn create_tree_body(entries: &[TreeEntry]) -> Value {
    let entries: Vec<Value> = entries
        .iter()
        .map(|entry| {
            json!({
                "path": entry.name,
                "mode": entry.api_mode(),
                "type": entry.api_type(),
                "sha": entry.sha,
            })
        })
        .collect();
    json!({ "tree": entries })
}

pub fn create_commit_path(repo: &str) -> String {
    format!("{}/git/commits", repo_base(repo))
}

/// `GET` answers 200 when the repository has the commit, 404 when it does not; the 200 body is
/// what [`parse_git_commit`] reads.
pub fn get_commit_path(repo: &str, sha: &str) -> String {
    format!("{}/git/commits/{sha}", repo_base(repo))
}

pub fn create_commit_body(commit: &Commit) -> Value {
    json!({
        "message": commit.message,
        "tree": commit.tree,
        "parents": commit.parents,
        "author": identity_json(&commit.author),
        "committer": identity_json(&commit.committer),
    })
}

fn identity_json(identity: &Identity) -> Value {
    json!({
        "name": identity.name,
        "email": identity.email,
        "date": to_iso8601(identity),
    })
}

/// The body of a commit this tool builds itself as the configured `commit_identity`: the same
/// `{name, email}` for author and committer, and no `date`, so GitHub stamps the current time.
/// [`create_commit_body`] is the byte-reproducing form `push` uses.
pub fn create_built_commit_body(
    message: &str,
    tree: &str,
    parents: &[&str],
    identity: &CommitIdentity,
) -> Value {
    let person = json!({ "name": identity.name, "email": identity.email });
    json!({
        "message": message,
        "tree": tree,
        "parents": parents,
        "author": person,
        "committer": person,
    })
}

/// The tree and parents of a commit, as a `GET .../git/commits/{sha}` response reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    pub tree: String,
    pub parents: Vec<String>,
}

/// `tree.sha` and every `parents[].sha` from a `GET .../git/commits/{sha}` response.
pub fn parse_git_commit(body: &Value) -> Result<GitCommit, String> {
    let tree = body
        .pointer("/tree/sha")
        .and_then(Value::as_str)
        .ok_or("GitHub's commit response has no tree.sha")?
        .to_string();
    let parents = body
        .get("parents")
        .and_then(Value::as_array)
        .ok_or("GitHub's commit response has no parents list")?
        .iter()
        .map(|parent| {
            parent
                .get("sha")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "a parent in GitHub's commit response has no sha".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(GitCommit { tree, parents })
}

/// `value["sha"]`, common to blob/tree/commit creation responses.
pub fn created_sha(body: &Value) -> Result<String, String> {
    body.get("sha")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "GitHub's response has no sha".to_string())
}

pub fn create_ref_path(repo: &str) -> String {
    format!("{}/git/refs", repo_base(repo))
}

pub fn create_ref_body(branch: &str, sha: &str) -> Value {
    json!({ "ref": format!("refs/heads/{branch}"), "sha": sha })
}

pub fn update_ref_path(repo: &str, branch: &str) -> String {
    format!("{}/git/refs/heads/{branch}", repo_base(repo))
}

/// `DELETE` removes the branch; it is sent with no body, and GitHub answers 204 with none.
pub fn delete_ref_path(repo: &str, branch: &str) -> String {
    format!("{}/git/refs/heads/{branch}", repo_base(repo))
}

pub fn update_ref_body(sha: &str, force: bool) -> Value {
    json!({ "sha": sha, "force": force })
}

/// Move one branch with a compare-and-swap: GitHub applies the update only while the ref still
/// holds `beforeOid` (forty zeros: only while it does not exist), atomically.
const UPDATE_REFS_MUTATION: &str = "mutation($input: UpdateRefsInput!) { \
    updateRefs(input: $input) { clientMutationId } }";

/// The GraphQL body that moves `refs/heads/{branch}` of the repository `repository_id` (its
/// `node_id`) from `before_oid` to `after_oid`. `force` allows a non-fast-forward.
pub fn update_refs_body(
    repository_id: &str,
    branch: &str,
    before_oid: &str,
    after_oid: &str,
    force: bool,
) -> Value {
    json!({
        "query": UPDATE_REFS_MUTATION,
        "variables": {
            "input": {
                "repositoryId": repository_id,
                "refUpdates": [{
                    "name": format!("refs/heads/{branch}"),
                    "beforeOid": before_oid,
                    "afterOid": after_oid,
                    "force": force,
                }],
            },
        },
    })
}

/// Whether a 200 answer to [`update_refs_body`] applied the update: `data.updateRefs` is an
/// object and there is no `errors` entry. GitHub refuses a stale `beforeOid` with `errors` and
/// a null `updateRefs`, still as HTTP 200.
pub fn update_refs_applied(body: &Value) -> bool {
    graphql_errors(body).is_none()
        && body
            .pointer("/data/updateRefs")
            .is_some_and(Value::is_object)
}

// ── reads that reproduce a remote branch's history locally ───────────────────

/// GitHub's GraphQL endpoint, relative to the gateway like every REST path here.
pub const GRAPHQL_PATH: &str = "/graphql";

/// Up to 100 commits of history from `$oid`, newest first, each with what
/// [`crate::git::rebuild::rebuild_commit`] needs. GraphQL rather than REST because only its
/// `GitTimestamp` keeps the offset a date was written with.
const COMMIT_HISTORY_QUERY: &str = "query($owner: String!, $name: String!, $oid: GitObjectID!) { \
    repository(owner: $owner, name: $name) { object(oid: $oid) { ... on Commit { \
    history(first: 100) { nodes { oid message tree { oid } parents(first: 100) { nodes { oid } } \
    author { name email date } committer { name email date } \
    signature { signature payload } } } } } } }";

pub fn commit_history_body(repo: &str, sha: &str) -> Value {
    let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
    json!({
        "query": COMMIT_HISTORY_QUERY,
        "variables": { "owner": owner, "name": name, "oid": sha },
    })
}

/// The messages of a GraphQL response's `errors`, which GitHub sends with HTTP 200.
pub fn graphql_errors(body: &Value) -> Option<String> {
    let errors = body.get("errors")?.as_array()?;
    let messages: Vec<&str> = errors
        .iter()
        .map(|error| {
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("<no message>")
        })
        .collect();
    (!messages.is_empty()).then(|| messages.join("; "))
}

/// The `type` of each entry in a GraphQL response's `errors` (`FORBIDDEN`, `NOT_FOUND`, …),
/// skipping an entry that has none.
pub fn graphql_error_types(body: &Value) -> Vec<String> {
    body.get("errors")
        .and_then(Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .filter_map(|error| error.get("type").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Adds a pull request to its base branch's merge queue, pinned to the head the caller saw:
/// GitHub refuses the mutation when the head is no longer `$oid`.
const ENQUEUE_PR_MUTATION: &str = "mutation($pullRequestId: ID!, $expectedHeadOid: GitObjectID!) { \
    enqueuePullRequest(input: {pullRequestId: $pullRequestId, expectedHeadOid: $expectedHeadOid}) { \
    mergeQueueEntry { position state enqueuedAt headCommit { oid } } } }";

/// The `POST /graphql` body that puts the pull request whose GraphQL id is `node_id` in its
/// merge queue.
pub fn enqueue_pr_body(node_id: &str, expected_head_sha: &str) -> Value {
    json!({
        "query": ENQUEUE_PR_MUTATION,
        "variables": { "pullRequestId": node_id, "expectedHeadOid": expected_head_sha },
    })
}

/// A merge queue entry, from an [`enqueue_pr_body`] response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeQueueEntry {
    /// The entry's place in the queue, as GitHub counts it.
    pub position: Option<u64>,
    /// `MergeQueueEntryState`: `AWAITING_CHECKS`, `LOCKED`, `MERGEABLE`, `QUEUED` or
    /// `UNMERGEABLE`.
    pub state: Option<String>,
    pub enqueued_at: Option<String>,
    /// The head commit the queue holds (`headCommit.oid`).
    pub head_sha: Option<String>,
}

/// `data.enqueuePullRequest.mergeQueueEntry`; `Err` when GitHub returned no entry.
pub fn parse_merge_queue_entry(body: &Value) -> Result<MergeQueueEntry, String> {
    let entry = body
        .pointer("/data/enqueuePullRequest/mergeQueueEntry")
        .filter(|entry| entry.is_object())
        .ok_or("GitHub's enqueuePullRequest response has no mergeQueueEntry")?;
    Ok(MergeQueueEntry {
        position: entry.get("position").and_then(Value::as_u64),
        state: optional_text(entry.get("state")),
        enqueued_at: optional_text(entry.get("enqueuedAt")),
        head_sha: optional_text(entry.pointer("/headCommit/oid")),
    })
}

/// The commits of a [`commit_history_body`] response, newest first.
pub fn parse_commit_history(body: &Value) -> Result<Vec<RemoteCommit>, String> {
    let repository = body
        .pointer("/data/repository")
        .filter(|value| !value.is_null())
        .ok_or("GitHub's GraphQL response has no repository; the token may not see this repo")?;
    let nodes = repository
        .pointer("/object/history/nodes")
        .and_then(Value::as_array)
        .ok_or("GitHub's GraphQL response has no commit history for the requested sha")?;
    nodes.iter().map(parse_remote_commit).collect()
}

fn parse_remote_commit(node: &Value) -> Result<RemoteCommit, String> {
    let text = |pointer: &str| {
        node.pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("a commit in GitHub's GraphQL response has no {pointer}"))
    };
    let identity = |field: &str| -> Result<RemoteIdentity, String> {
        Ok(RemoteIdentity {
            name: text(&format!("/{field}/name"))?,
            email: text(&format!("/{field}/email"))?,
            date: text(&format!("/{field}/date"))?,
        })
    };
    let parents = node
        .pointer("/parents/nodes")
        .and_then(Value::as_array)
        .ok_or("a commit in GitHub's GraphQL response has no parents list")?
        .iter()
        .map(|parent| {
            parent
                .get("oid")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "a parent in GitHub's GraphQL response has no oid".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let signature = match node.get("signature") {
        Some(signature) if !signature.is_null() => Some(RemoteSignature {
            signature: text("/signature/signature")?,
            payload: text("/signature/payload")?,
        }),
        _ => None,
    };
    Ok(RemoteCommit {
        sha: text("/oid")?,
        tree: text("/tree/oid")?,
        parents,
        author: identity("author")?,
        committer: identity("committer")?,
        message: text("/message")?,
        signature,
    })
}

pub fn get_tree_path(repo: &str, sha: &str) -> String {
    format!("{}/git/trees/{sha}", repo_base(repo))
}

/// A `GET .../git/trees/{sha}` response's entries, in tree order, with each mode in git's
/// on-disk form: the API reports a directory as `040000`, a tree object stores `40000`.
pub fn parse_tree_response(body: &Value) -> Result<Vec<TreeEntry>, String> {
    if body.get("truncated").and_then(Value::as_bool) == Some(true) {
        return Err(
            "GitHub truncated its tree listing; this tree is too large to fetch".to_string(),
        );
    }
    body.get("tree")
        .and_then(Value::as_array)
        .ok_or("GitHub's tree response has no tree list")?
        .iter()
        .map(|entry| {
            let text = |key: &str| {
                entry
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| format!("a tree entry in GitHub's response has no {key}"))
            };
            let mode = text("mode")?;
            Ok(TreeEntry {
                mode: if mode == "040000" {
                    "40000".to_string()
                } else {
                    mode
                },
                name: text("path")?,
                sha: text("sha")?,
            })
        })
        .collect()
}

pub fn get_blob_path(repo: &str, sha: &str) -> String {
    format!("{}/git/blobs/{sha}", repo_base(repo))
}

/// A `GET .../git/blobs/{sha}` response's content, decoded.
pub fn parse_blob_response(body: &Value) -> Result<Vec<u8>, String> {
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .ok_or("GitHub's blob response has no content")?;
    match body.get("encoding").and_then(Value::as_str) {
        Some("base64") => base64_decode(content),
        Some("utf-8") => Ok(content.as_bytes().to_vec()),
        other => Err(format!(
            "GitHub's blob response has an unknown encoding {other:?}"
        )),
    }
}

// ── pull requests ────────────────────────────────────────────────────────────

pub fn create_pr_path(repo: &str) -> String {
    format!("{}/pulls", repo_base(repo))
}

/// `draft: true` sends `"draft": true`; `false` sends no `draft` field at all, matching how
/// `body` is only sent when `Some`.
pub fn create_pr_body(
    title: &str,
    body: Option<&str>,
    head: &str,
    base: &str,
    draft: bool,
) -> Value {
    let mut value = json!({ "title": title, "head": head, "base": base });
    if let Some(body) = body {
        value["body"] = json!(body);
    }
    if draft {
        value["draft"] = json!(true);
    }
    value
}

/// `head_repo` names the repo a cross-repository pull request's head branch is in, which GitHub
/// needs when both repos have one owner. It takes `owner/name`: a bare repo name, as its
/// documentation describes, is answered with HTTP 422.
pub fn set_head_repo(body: &mut Value, head_repo: &str) {
    body["head_repo"] = json!(head_repo);
}

pub fn get_pr_path(repo: &str, number: u64) -> String {
    format!("{}/pulls/{number}", repo_base(repo))
}

/// The `PATCH .../pulls/{number}` body for `pr_close`.
pub fn close_pr_body() -> Value {
    json!({ "state": "closed" })
}

/// `POST` adds a conversation comment to a pull request, which GitHub keeps on the issue the
/// pull request is.
pub fn create_issue_comment_path(repo: &str, number: u64) -> String {
    format!("{}/issues/{number}/comments", repo_base(repo))
}

/// The comment's text, sent as given.
pub fn create_issue_comment_body(comment: &str) -> Value {
    json!({ "body": comment })
}

/// The `PATCH .../pulls/{number}` body for `pr_edit`: only the fields being changed.
pub fn edit_pr_body(title: Option<&str>, body: Option<&str>) -> Value {
    let mut value = json!({});
    if let Some(title) = title {
        value["title"] = json!(title);
    }
    if let Some(body) = body {
        value["body"] = json!(body);
    }
    value
}

pub fn list_prs_path(
    repo: &str,
    state: Option<&str>,
    head: Option<&str>,
    base: Option<&str>,
) -> String {
    let mut query = Vec::new();
    if let Some(state) = state {
        query.push(format!("state={}", url_encode(state)));
    }
    if let Some(head) = head {
        query.push(format!("head={}", url_encode(head)));
    }
    if let Some(base) = base {
        query.push(format!("base={}", url_encode(base)));
    }
    let path = format!("{}/pulls", repo_base(repo));
    if query.is_empty() {
        path
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

/// One page of [`list_prs_path`].
pub fn list_prs_page_path(
    repo: &str,
    state: Option<&str>,
    head: Option<&str>,
    base: Option<&str>,
    per_page: usize,
    page: usize,
) -> String {
    let path = list_prs_path(repo, state, head, base);
    let join = if path.contains('?') { '&' } else { '?' };
    format!("{path}{join}per_page={per_page}&page={page}")
}

pub fn reviews_path(repo: &str, number: u64) -> String {
    format!("{}/pulls/{number}/reviews", repo_base(repo))
}

pub fn check_runs_path(repo: &str, head_sha: &str) -> String {
    format!("{}/commits/{head_sha}/check-runs", repo_base(repo))
}

/// The head commit's combined status, whose `statuses` holds the latest status per context.
pub fn combined_status_path(repo: &str, head_sha: &str) -> String {
    format!("{}/commits/{head_sha}/status?per_page=100", repo_base(repo))
}

/// One page of a pull request's conversation comments, oldest first. GitHub keeps these on
/// the issue the pull request is; inline review comments live elsewhere.
pub fn issue_comments_path(repo: &str, number: u64, per_page: usize, page: usize) -> String {
    format!(
        "{}/issues/{number}/comments?per_page={per_page}&page={page}",
        repo_base(repo)
    )
}

/// One page of a pull request's commits. GitHub lists at most 250.
pub fn pr_commits_path(repo: &str, number: u64, per_page: usize, page: usize) -> String {
    format!(
        "{}/pulls/{number}/commits?per_page={per_page}&page={page}",
        repo_base(repo)
    )
}

// ── GitHub Actions ───────────────────────────────────────────────────────────

/// The workflow runs for one commit, newest first, at most 100.
pub fn list_runs_path(repo: &str, head_sha: &str) -> String {
    format!(
        "{}/actions/runs?head_sha={}&per_page=100",
        repo_base(repo),
        url_encode(head_sha)
    )
}

/// One workflow run.
pub fn get_run_path(repo: &str, run_id: u64) -> String {
    format!("{}/actions/runs/{run_id}", repo_base(repo))
}

/// One job of a workflow run.
pub fn get_job_path(repo: &str, job_id: u64) -> String {
    format!("{}/actions/jobs/{job_id}", repo_base(repo))
}

/// The repository a workflow run's head is in (`head_repository.full_name`).
pub fn run_head_repo(run: &Value) -> Option<&str> {
    run.pointer("/head_repository/full_name")
        .and_then(Value::as_str)
}

/// The run a job belongs to (`run_id`), `None` unless it is a positive integer.
pub fn job_run_id(job: &Value) -> Option<u64> {
    job.get("run_id")
        .and_then(Value::as_u64)
        .filter(|&id| id > 0)
}

/// The jobs of a run's latest attempt, at most 100.
pub fn run_jobs_path(repo: &str, run_id: u64) -> String {
    format!(
        "{}/actions/runs/{run_id}/jobs?filter=latest&per_page=100",
        repo_base(repo)
    )
}

/// A job's log. GitHub answers with a redirect to its results storage.
pub fn job_logs_path(repo: &str, job_id: u64) -> String {
    format!("{}/actions/jobs/{job_id}/logs", repo_base(repo))
}

/// Reruns every failed job of a run, and the jobs that depend on them.
pub fn rerun_failed_jobs_path(repo: &str, run_id: u64) -> String {
    format!(
        "{}/actions/runs/{run_id}/rerun-failed-jobs",
        repo_base(repo)
    )
}

pub fn merge_pr_path(repo: &str, number: u64) -> String {
    format!("{}/pulls/{number}/merge", repo_base(repo))
}

pub fn merge_pr_body(
    method: &str,
    expected_head_sha: &str,
    commit_title: Option<&str>,
    commit_message: Option<&str>,
) -> Value {
    let mut value = json!({ "sha": expected_head_sha, "merge_method": method });
    if let Some(title) = commit_title {
        value["commit_title"] = json!(title);
    }
    if let Some(message) = commit_message {
        value["commit_message"] = json!(message);
    }
    value
}

/// A pull request as this tool reports it, taken from a `GET .../pulls/{number}` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    /// The PR's page on GitHub (`html_url`).
    pub url: String,
    pub state: String,
    pub mergeable: Option<bool>,
    pub head_sha: String,
    pub head_ref: String,
    pub base_ref: String,
    pub title: String,
    pub body: String,
    /// Whether the PR is a draft; `false` when GitHub's `draft` is absent or not a bool.
    pub draft: bool,
    /// GitHub's summary of whether the PR can merge now (`clean`, `unstable`, `blocked`,
    /// `dirty`, `behind`, `draft`, `has_hooks`, `unknown`), `None` when absent or not a string.
    pub mergeable_state: Option<String>,
    /// GitHub's test merge of the head into the base (`merge_commit_sha`), while the PR is open.
    pub merge_commit_sha: Option<String>,
    /// The repository the head branch lives in (`head.repo.full_name`).
    pub head_repo: Option<String>,
    /// The base repository's default branch (`base.repo.default_branch`).
    pub default_branch: Option<String>,
    /// When the PR was merged (`merged_at`), `None` when it was not or the value is not a
    /// string. Both `GET .../pulls/{number}` and the list endpoint carry it, so it is the one
    /// test of "merged" every op shares.
    pub merged_at: Option<String>,
    /// GitHub's own `merged`; `false` when absent, as it is in the list endpoint's items.
    pub merged: bool,
    /// The pull request's GraphQL id (`node_id`), which `pr_enqueue` names it by.
    pub node_id: Option<String>,
}

impl PullRequest {
    /// Whether the pull request was merged: GitHub's `merged`, or a `merged_at`.
    pub fn is_merged(&self) -> bool {
        self.merged || self.merged_at.is_some()
    }
}

pub fn parse_pull_request(body: &Value) -> Result<PullRequest, String> {
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let number = body
        .get("number")
        .and_then(Value::as_u64)
        .ok_or_else(|| "pull request response has no number".to_string())?;
    let head = body
        .get("head")
        .ok_or_else(|| "pull request response has no head".to_string())?;
    let base = body
        .get("base")
        .ok_or_else(|| "pull request response has no base".to_string())?;
    Ok(PullRequest {
        number,
        url: text("html_url"),
        state: text("state"),
        mergeable: body.get("mergeable").and_then(Value::as_bool),
        head_sha: head
            .get("sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        head_ref: head
            .get("ref")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        base_ref: base
            .get("ref")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        title: text("title"),
        body: text("body"),
        draft: body.get("draft").and_then(Value::as_bool).unwrap_or(false),
        mergeable_state: optional_text(body.get("mergeable_state")),
        merge_commit_sha: optional_text(body.get("merge_commit_sha")),
        head_repo: optional_text(head.pointer("/repo/full_name")),
        default_branch: optional_text(base.pointer("/repo/default_branch")),
        merged_at: optional_text(body.get("merged_at")),
        merged: body.get("merged").and_then(Value::as_bool).unwrap_or(false),
        node_id: optional_text(body.get("node_id")),
    })
}

fn optional_text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b2 & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Standard base64, as GitHub sends a blob: padded, wrapped with newlines.
fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in text
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
    {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("GitHub's blob content is not valid base64".to_string()),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Ok(out)
}

fn url_encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ref_read_takes_only_the_exact_branch() {
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let exact = json!({"ref": "refs/heads/feat", "object": {"sha": a}});
        assert_eq!(exact_branch_sha(&exact, "feat"), Ok(Some(a.clone())));
        assert_eq!(
            exact_branch_sha(&json!({"object": {"sha": a}}), "feat"),
            Ok(Some(a.clone())),
            "an object without ref is the branch asked for"
        );
        let prefixes = json!([
            {"ref": "refs/heads/feature", "object": {"sha": a}},
            {"ref": "refs/heads/feature-x", "object": {"sha": b}},
        ]);
        assert_eq!(exact_branch_sha(&prefixes, "feat"), Ok(None));
        assert_eq!(exact_branch_sha(&prefixes, "feature-x"), Ok(Some(b)));
        assert_eq!(
            exact_branch_sha(
                &json!({"ref": "refs/heads/feature", "object": {"sha": a}}),
                "feat"
            ),
            Ok(None)
        );
        assert!(exact_branch_sha(&json!("x"), "feat").is_err());
    }

    #[test]
    fn update_refs_names_the_branch_and_both_oids() {
        let body = update_refs_body("R_1", "feature", &"a".repeat(40), &"b".repeat(40), false);
        assert_eq!(
            body["variables"]["input"],
            json!({"repositoryId": "R_1", "refUpdates": [{"name": "refs/heads/feature",
                "beforeOid": "a".repeat(40), "afterOid": "b".repeat(40), "force": false}]})
        );
        assert!(body["query"]
            .as_str()
            .unwrap()
            .contains("updateRefs(input: $input)"));
        assert!(update_refs_applied(
            &json!({"data": {"updateRefs": {"clientMutationId": null}}})
        ));
        assert!(!update_refs_applied(
            &json!({"data": {"updateRefs": null}, "errors": [{"message": "stale"}]})
        ));
        assert!(!update_refs_applied(&json!({"data": {"updateRefs": null}})));
    }

    #[test]
    fn actions_paths_are_relative_and_carry_their_queries() {
        let sha = "a".repeat(40);
        assert_eq!(
            list_runs_path("acme/widgets", &sha),
            format!("/repos/acme/widgets/actions/runs?head_sha={sha}&per_page=100")
        );
        assert_eq!(
            run_jobs_path("acme/widgets", 77),
            "/repos/acme/widgets/actions/runs/77/jobs?filter=latest&per_page=100"
        );
        assert_eq!(
            job_logs_path("acme/widgets", 555),
            "/repos/acme/widgets/actions/jobs/555/logs"
        );
        assert_eq!(
            rerun_failed_jobs_path("acme/widgets", 77),
            "/repos/acme/widgets/actions/runs/77/rerun-failed-jobs"
        );
    }

    #[test]
    fn base64_encodes_without_padding_edge_cases() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn an_edit_body_holds_only_the_fields_given() {
        assert_eq!(edit_pr_body(Some("t"), None), json!({"title": "t"}));
        assert_eq!(edit_pr_body(None, Some("b")), json!({"body": "b"}));
        assert_eq!(
            edit_pr_body(Some("t"), Some("b")),
            json!({"title": "t", "body": "b"})
        );
    }

    #[test]
    fn builds_a_query_string_for_list_prs() {
        let path = list_prs_path("acme/widgets", Some("open"), Some("acme:feature"), None);
        assert_eq!(
            path,
            "/repos/acme/widgets/pulls?state=open&head=acme%3Afeature"
        );
    }

    #[test]
    fn builds_the_status_comment_and_commit_paths_with_their_page_sizes() {
        let sha = "a".repeat(40);
        assert_eq!(
            combined_status_path("acme/widgets", &sha),
            format!("/repos/acme/widgets/commits/{sha}/status?per_page=100")
        );
        assert_eq!(
            issue_comments_path("acme/widgets", 7, 100, 2),
            "/repos/acme/widgets/issues/7/comments?per_page=100&page=2"
        );
        assert_eq!(
            pr_commits_path("acme/widgets", 7, 100, 3),
            "/repos/acme/widgets/pulls/7/commits?per_page=100&page=3"
        );
    }

    #[test]
    fn merged_at_is_read_only_when_it_is_a_string() {
        let mut body = json!({
            "number": 7, "state": "closed", "merged_at": "2026-12-01T10:00:00Z",
            "head": {"sha": "a".repeat(40), "ref": "feature-x"},
            "base": {"ref": "main"},
        });
        let pr = parse_pull_request(&body).unwrap();
        assert_eq!(pr.merged_at.as_deref(), Some("2026-12-01T10:00:00Z"));
        for odd in [Value::Null, json!(1), json!(true)] {
            body["merged_at"] = odd;
            assert_eq!(parse_pull_request(&body).unwrap().merged_at, None);
        }
        body.as_object_mut().unwrap().remove("merged_at");
        assert_eq!(parse_pull_request(&body).unwrap().merged_at, None);
    }

    #[test]
    fn parses_a_pull_request_response() {
        let body = json!({
            "number": 7,
            "state": "open",
            "mergeable": true,
            "title": "Add feature",
            "body": "Does the thing",
            "user": {"login": "release-bot"},
            "head": {"sha": "a".repeat(40), "ref": "feature-x"},
            "base": {"ref": "main"},
        });
        let pr = parse_pull_request(&body).unwrap();
        assert_eq!(pr.number, 7);
        assert_eq!(pr.mergeable, Some(true));
        assert_eq!(pr.head_ref, "feature-x");
    }

    #[test]
    fn base64_round_trips_through_githubs_wrapped_form() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foobar", &[0, 255, 128, 7]] {
            let wrapped: String = base64_encode(bytes)
                .chars()
                .flat_map(|c| [c, '\n'])
                .collect();
            assert_eq!(base64_decode(&wrapped).unwrap(), bytes);
        }
    }

    #[test]
    fn reads_a_tree_response_with_the_on_disk_directory_mode() {
        let body = json!({"sha": "x", "truncated": false, "tree": [
            {"path": "a.txt", "mode": "100644", "type": "blob", "sha": "a".repeat(40)},
            {"path": "sub", "mode": "040000", "type": "tree", "sha": "b".repeat(40)},
        ]});
        let entries = parse_tree_response(&body).unwrap();
        assert_eq!(entries[1].mode, "40000");
        assert!(entries[1].is_tree());
        assert_eq!(
            create_tree_body(&entries)["tree"][1]["mode"],
            json!("040000")
        );
    }

    #[test]
    fn close_delete_and_comment_requests_have_their_exact_shapes() {
        assert_eq!(close_pr_body(), json!({"state": "closed"}));
        assert_eq!(
            create_issue_comment_path("acme/widgets", 7),
            "/repos/acme/widgets/issues/7/comments"
        );
        assert_eq!(
            create_issue_comment_body("line one\n\n  line two  \n"),
            json!({"body": "line one\n\n  line two  \n"})
        );
        assert_eq!(
            delete_ref_path("acme/widgets", "probe/ae30"),
            "/repos/acme/widgets/git/refs/heads/probe/ae30"
        );
    }

    #[test]
    fn the_enqueue_mutation_names_its_variables_as_it_sends_them() {
        let body = enqueue_pr_body("PR_kwDOtest", &"a".repeat(40));
        let query = body["query"].as_str().unwrap();
        for needle in [
            "mutation($pullRequestId: ID!, $expectedHeadOid: GitObjectID!)",
            "enqueuePullRequest(input: {pullRequestId: $pullRequestId, expectedHeadOid: \
             $expectedHeadOid})",
            "mergeQueueEntry { position state enqueuedAt headCommit { oid } }",
        ] {
            assert!(query.contains(needle), "{needle} not in {query}");
        }
        assert_eq!(
            body["variables"],
            json!({"pullRequestId": "PR_kwDOtest", "expectedHeadOid": "a".repeat(40)})
        );
    }

    #[test]
    fn reads_a_merge_queue_entry_and_refuses_a_null_one() {
        let body = json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": {
            "position": 2, "state": "QUEUED", "enqueuedAt": "2026-12-17T10:00:00Z",
            "headCommit": {"oid": "a".repeat(40)}}}}});
        assert_eq!(
            parse_merge_queue_entry(&body).unwrap(),
            MergeQueueEntry {
                position: Some(2),
                state: Some("QUEUED".to_string()),
                enqueued_at: Some("2026-12-17T10:00:00Z".to_string()),
                head_sha: Some("a".repeat(40)),
            }
        );
        for empty in [
            json!({"data": {"enqueuePullRequest": null}}),
            json!({"data": {"enqueuePullRequest": {"mergeQueueEntry": null}}}),
            json!({"data": null}),
        ] {
            assert!(parse_merge_queue_entry(&empty).is_err(), "{empty}");
        }
    }

    #[test]
    fn graphql_error_types_skip_an_entry_without_one() {
        let body = json!({"errors": [{"type": "FORBIDDEN", "message": "no"}, {"message": "x"}]});
        assert_eq!(graphql_error_types(&body), vec!["FORBIDDEN".to_string()]);
        assert!(graphql_error_types(&json!({"data": {}})).is_empty());
    }

    #[test]
    fn reads_merged_and_node_id_and_counts_either_merge_signal() {
        let mut body = json!({"number": 7, "head": {"sha": "a"}, "base": {"ref": "main"}});
        let pr = parse_pull_request(&body).unwrap();
        assert!(!pr.merged && pr.node_id.is_none() && !pr.is_merged());
        body["merged"] = json!(true);
        body["node_id"] = json!("PR_kwDOtest");
        let pr = parse_pull_request(&body).unwrap();
        assert!(pr.merged && pr.is_merged());
        assert_eq!(pr.node_id.as_deref(), Some("PR_kwDOtest"));
        body["merged"] = json!(false);
        body["merged_at"] = json!("2026-12-17T10:00:00Z");
        assert!(parse_pull_request(&body).unwrap().is_merged());
    }

    #[test]
    fn reports_graphql_errors_sent_with_a_200() {
        let body =
            json!({"data": null, "errors": [{"message": "Could not resolve to a Repository"}]});
        assert_eq!(
            graphql_errors(&body).as_deref(),
            Some("Could not resolve to a Repository")
        );
        assert_eq!(graphql_errors(&json!({"data": {}})), None);
    }

    #[test]
    fn sends_a_directory_with_the_six_digit_mode_github_requires() {
        let entry = |mode: &str| TreeEntry {
            mode: mode.to_string(),
            name: "x".to_string(),
            sha: "a".repeat(40),
        };
        let body = create_tree_body(&[
            entry("40000"),
            entry("100644"),
            entry("100755"),
            entry("120000"),
            entry("160000"),
        ]);
        let modes: Vec<&str> = body["tree"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["mode"].as_str().unwrap())
            .collect();
        assert_eq!(modes, ["040000", "100644", "100755", "120000", "160000"]);
    }

    #[test]
    fn a_pull_request_with_no_merge_commit_or_repos_reads_them_as_none() {
        let body = json!({
            "number": 7, "state": "open",
            "head": {"sha": "a".repeat(40), "ref": "feature-x", "repo": null},
            "base": {"ref": "main"},
        });
        let pr = parse_pull_request(&body).unwrap();
        assert_eq!(pr.merge_commit_sha, None);
        assert_eq!(pr.head_repo, None);
        assert_eq!(pr.default_branch, None);
    }

    #[test]
    fn parses_the_merge_commit_and_both_repos_of_a_pull_request() {
        let body = json!({
            "number": 7, "state": "open", "merge_commit_sha": "c".repeat(40),
            "head": {"sha": "a".repeat(40), "ref": "feature-x",
                     "repo": {"full_name": "acme/widgets"}},
            "base": {"ref": "main",
                     "repo": {"full_name": "acme/widgets", "default_branch": "main"}},
        });
        let pr = parse_pull_request(&body).unwrap();
        assert_eq!(pr.merge_commit_sha, Some("c".repeat(40)));
        assert_eq!(pr.head_repo.as_deref(), Some("acme/widgets"));
        assert_eq!(pr.default_branch.as_deref(), Some("main"));
    }

    #[test]
    fn parses_a_git_commit_tree_and_parents_in_order() {
        let body = json!({
            "sha": "c".repeat(40),
            "tree": {"sha": "d".repeat(40), "url": "x"},
            "parents": [{"sha": "1".repeat(40), "url": "x"}, {"sha": "2".repeat(40)}],
            "author": {"name": "GitHub"},
        });
        assert_eq!(
            parse_git_commit(&body).unwrap(),
            GitCommit {
                tree: "d".repeat(40),
                parents: vec!["1".repeat(40), "2".repeat(40)],
            }
        );
    }

    #[test]
    fn a_malformed_git_commit_response_is_refused() {
        for body in [
            json!({"parents": []}),
            json!({"tree": {}, "parents": []}),
            json!({"tree": {"sha": "d"}}),
            json!({"tree": {"sha": "d"}, "parents": "x"}),
            json!({"tree": {"sha": "d"}, "parents": [{"url": "x"}]}),
            json!(null),
        ] {
            assert!(parse_git_commit(&body).is_err(), "{body}");
        }
    }

    #[test]
    fn a_built_commit_body_carries_the_identity_twice_and_no_date() {
        let identity = CommitIdentity {
            name: "Release Bot".to_string(),
            email: "bot@example.com".to_string(),
        };
        let parents = ["1".repeat(40), "2".repeat(40)];
        let body = create_built_commit_body(
            "msg",
            &"d".repeat(40),
            &[&parents[0], &parents[1]],
            &identity,
        );
        let person = json!({"name": "Release Bot", "email": "bot@example.com"});
        assert_eq!(
            body,
            json!({
                "message": "msg",
                "tree": "d".repeat(40),
                "parents": parents,
                "author": person,
                "committer": person,
            })
        );
    }
}
