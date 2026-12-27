//! One call, end to end: validate the configuration, the input, the repo it names and the
//! credential its owner uses, send the request(s) one operation needs, and map the reply to a
//! tool result.
//!
//! Every check that can fail runs before the first request an operation would send from a
//! refused call, so a refused `push`, `pr_create`, `pr_edit` or `pr_merge` sends nothing, and
//! neither does a call refused for its repo or its credential. The gate of each op that
//! `config:` must open (`pr_merge`, `pr_enqueue`, `run_rerun_failed`, `pr_close`,
//! `branch_delete`) is checked before its first request.
//!
//! A call on `config.pr_upstream` goes through its own allow list ([`upstream_operation`]). There,
//! `pr_edit`, `run_jobs` and `job_log` read what they are about to touch, and go no further when
//! it is not from the pinned repo.
//!
//! A call goes one of two ways ([`Route`]): through the credential gateway, which attaches the
//! entry's token itself, or — for a repo whose owner `config.owners` maps to an environment
//! variable — directly to `config.api_url` with that variable's token. A token read that way
//! reaches only the direct request's header and [`redact_response`], which replaces it with
//! [`REDACTED`] anywhere in the result.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::config::{
    self, is_loopback_host, is_valid_host, parse_port, repo_owner, split_host_port, CommitIdentity,
    Config, MergeMethod,
};
use crate::git::date;
use crate::git::object::{parse_commit, parse_tree, ObjectKind};
use crate::git::pack::OpenError as PackOpenError;
use crate::git::rebuild::{self, RemoteCommit};
use crate::git::store::ObjectStore;
use crate::git::walk::{self, PlanError};
use crate::git::write;
use crate::github;
use crate::input::{
    self, BodySource, BranchDeleteInput, BranchViewInput, FetchInput, Input, JobLogInput,
    PrCloseInput, PrCreateInput, PrEditInput, PrEnqueueInput, PrListInput, PrMergeInput,
    PrViewInput, PushInput, RunJobsInput, RunListInput, RunRerunInput,
};
use crate::log::{self as job_log_text, LOG_DOWNLOAD_WINDOW_BYTES};
use crate::trailer;

/// The `error_kind` values a failure carries.
pub mod kind {
    pub const INVALID_INPUT: &str = "invalid_input";
    pub const CONFIG_INVALID: &str = "config_invalid";
    pub const GATEWAY_MISSING: &str = "gateway_missing";
    pub const OPERATION_NOT_ALLOWED: &str = "operation_not_allowed";
    pub const CONFLICT: &str = "conflict";
    pub const REPO_NOT_ALLOWED: &str = "repo_not_allowed";
    pub const HEAD_MOVED: &str = "head_moved";
    pub const UPSTREAM_UNAUTHORIZED: &str = "upstream_unauthorized";
    pub const UPSTREAM_FORBIDDEN: &str = "upstream_forbidden";
    pub const NOT_FOUND: &str = "not_found";
    pub const NOT_MERGEABLE: &str = "not_mergeable";
    pub const RATE_LIMITED: &str = "rate_limited";
    pub const REPO_UNREADABLE: &str = "repo_unreadable";
    pub const REPO_UNWRITABLE: &str = "repo_unwritable";
    pub const UPSTREAM_ERROR: &str = "upstream_error";
    pub const TRANSPORT_ERROR: &str = "transport_error";
    pub const RESPONSE_INVALID: &str = "response_invalid";
    pub const BODY_MISMATCH: &str = "body_mismatch";
    pub const CREDENTIAL_MISSING: &str = "credential_missing";
    pub const LOG_HOST_NOT_ALLOWED: &str = "log_host_not_allowed";
    pub const REMOTE_MOVED: &str = "remote_moved";
    pub const HEAD_MISMATCH: &str = "head_mismatch";
}

/// The longest request body a refusal record keeps, in bytes; a longer one is cut on a UTF-8
/// character boundary at or below it.
pub const MAX_RECORDED_BODY_BYTES: usize = 4096;
/// Most characters a refusal record keeps from GitHub's top-level `message`, before the `…`.
pub const MAX_GITHUB_MESSAGE_CHARS: usize = 1000;
/// What stands in for a token value anywhere in a result.
pub const REDACTED: &str = "[redacted]";
/// A refusal record's `credential` for a call sent through the gateway.
pub const GATEWAY_CREDENTIAL: &str = "gateway";

/// A token value read from the environment. It has no `Display`, and its `Debug` never shows
/// the value, so it cannot reach a message by formatting.
pub struct Secret(String);

impl Secret {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value, for the one header that carries it and for redaction.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Where one request goes.
#[derive(Debug, Clone, Copy)]
pub enum Route<'a> {
    /// To the credential gateway (`MURMUR_GATEWAY_ENDPOINT` + path), which attaches the
    /// entry's token. The request carries only the standard headers.
    Gateway,
    /// To `base_url` + path, carrying the standard headers plus the one header that holds
    /// `secret`, already added by the caller of [`Transport::request_via`].
    Direct {
        base_url: &'a str,
        secret: &'a Secret,
    },
}

/// The largest `body_file` this tool reads, in bytes (1 MiB).
pub const MAX_BODY_FILE_BYTES: u64 = 1024 * 1024;

/// Sends one request, headers included. The wasm adapter implements it over `wasi:http`; host
/// tests implement it with a recording fake — which is what lets a host-level test assert on
/// the standard headers below, not just the wasm-component-level ones.
pub trait Transport {
    /// Send one request through the credential gateway.
    fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<HttpReply, String>;

    /// Send one request by `route`. `headers` is complete: on [`Route::Direct`] it already
    /// holds the token header. The default sends a [`Route::Gateway`] request with
    /// [`Transport::request`] and refuses a direct one, so a transport that only knows the
    /// gateway never sends a token anywhere.
    fn request_via(
        &mut self,
        route: &Route<'_>,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        match route {
            Route::Gateway => self.request(method, path, headers, body),
            Route::Direct { .. } => Err("this transport sends only to the gateway".to_string()),
        }
    }

    /// Fetch the absolute `url` a GitHub redirect named, outside the gateway, holding only the
    /// last `keep_last` bytes of the body however long it is. `headers` is complete and never
    /// carries a token. The default follows nothing.
    fn download(
        &mut self,
        url: &str,
        headers: &[(String, String)],
        keep_last: usize,
    ) -> Result<Download, DownloadError> {
        let _ = (url, headers, keep_last);
        Err(DownloadError::Failed(
            "this transport does not follow log redirects".into(),
        ))
    }

    /// Send every request of `requests` by `route` and return one result per request, in the
    /// same order. An implementation may keep several in flight at once; the default sends them
    /// one at a time with [`Transport::request_via`], so a transport that only implements that
    /// keeps working unchanged.
    fn request_many(
        &mut self,
        route: &Route<'_>,
        requests: &[HttpRequest],
    ) -> Vec<Result<HttpReply, String>> {
        requests
            .iter()
            .map(|request| {
                self.request_via(
                    route,
                    &request.method,
                    &request.path,
                    &request.headers,
                    request.body.as_ref(),
                )
            })
            .collect()
    }
}

/// One request of a [`Transport::request_many`] batch: what [`Transport::request_via`] takes,
/// owned. `headers` is complete, as there, so on [`Route::Direct`] it holds the token: the type
/// deliberately implements no `Debug`.
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Value>,
}

/// What a [`Transport::download`] read: the status, the `Location` header (set on a redirect),
/// the last bytes of the body, and the whole body's length and number of `\n` bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Download {
    pub status: u16,
    pub location: Option<String>,
    pub tail: Vec<u8>,
    pub bytes_total: u64,
    pub newlines_total: u64,
}

/// Why a [`Transport::download`] read nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// murmur refused the request: its host is not in the entry's effective
    /// `capabilities.network.allow`.
    Denied,
    /// Anything else; the text may name the URL, so it is scrubbed before it reaches a result.
    Failed(String),
}

/// The only header a log download carries.
pub fn download_headers() -> Vec<(String, String)> {
    vec![("user-agent".to_string(), "tool-github".to_string())]
}

/// Standard headers on every request this tool sends, whatever the operation. `body_len` is
/// the request body's byte length, so a `Content-Length` is always sent rather than the guest
/// http implementation falling back to `Transfer-Encoding: chunked` for a length it does not
/// otherwise know up front.
pub fn standard_headers(body_len: Option<usize>) -> Vec<(String, String)> {
    let mut headers = vec![
        ("user-agent".to_string(), "tool-github".to_string()),
        (
            "accept".to_string(),
            "application/vnd.github+json".to_string(),
        ),
        ("x-github-api-version".to_string(), "2022-11-28".to_string()),
    ];
    if let Some(len) = body_len {
        headers.push(("content-type".to_string(), "application/json".to_string()));
        headers.push(("content-length".to_string(), len.to_string()));
    }
    headers
}

/// What came back: the status, the `Location` header (set on a redirect), and the body.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpReply {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// Mirrors the WIT `status` enum without depending on the generated bindings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpStatus {
    Passed,
    Failed,
    Error,
}

/// The tool result, field for field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: OpStatus,
    pub summary: String,
    pub data: String,
    pub metadata: Vec<(String, String)>,
}

/// Run one call with no environment to read: [`run_with_env`] with a lookup that finds no
/// variable, so an owner `config.owners` maps is always `credential_missing`.
pub fn run(
    gateway_endpoint: Option<&str>,
    config_json: Option<&str>,
    data: &str,
    transport: &mut dyn Transport,
    repo_root: &Path,
) -> Response {
    run_with_env(
        gateway_endpoint,
        config_json,
        data,
        transport,
        repo_root,
        &|_| None,
    )
}

/// Run one call. `gateway_endpoint` is `MURMUR_GATEWAY_ENDPOINT` and `config_json` is
/// `MURMUR_ARTIFACT_CONFIG`, each `None` when the runtime did not set it. `repo_root` is the
/// tool's work folder: it resolves `push` and `fetch`'s `repo_path` and `pr_create` and
/// `pr_edit`'s `body_file`. `env` looks up an environment variable; it is called only for the
/// variable `config.owners` maps to the call's owner, at most once per call.
pub fn run_with_env(
    gateway_endpoint: Option<&str>,
    config_json: Option<&str>,
    data: &str,
    transport: &mut dyn Transport,
    repo_root: &Path,
    env: &dyn Fn(&str) -> Option<String>,
) -> Response {
    let config = match config_json {
        Some(text) => match config::parse_config(text) {
            Ok(config) => config,
            Err(message) => return failure(kind::CONFIG_INVALID, message, Map::new()),
        },
        None => {
            return failure(
                kind::CONFIG_INVALID,
                "this tool requires a config: block naming the one repo it may touch \
                 (config_version: 1, repo: \"owner/name\")"
                    .to_string(),
                Map::new(),
            )
        }
    };

    let request = match input::parse_request(data) {
        Ok(request) => request,
        Err(message) => return failure(kind::INVALID_INPUT, message, Map::new()),
    };
    let target = match resolve_target(&config, request.repo.as_deref()) {
        Ok(target) => target,
        Err(response) => return response,
    };
    let owner = repo_owner(target.pinned());
    // Built before the credential lookup, so a call the upstream refuses reads no variable.
    let operation: Operation<'_> = match target {
        Target::Pinned(repo) => {
            let config = &config;
            Box::new(move |link| run_inner(config, repo, request.input, link, repo_root))
        }
        Target::Upstream { upstream, pinned } => {
            match upstream_operation(&config, upstream, pinned, request.input, repo_root) {
                Ok(operation) => operation,
                Err(response) => return response,
            }
        }
    };
    let gateway_bound = matches!(gateway_endpoint.map(str::trim), Some(endpoint) if endpoint.starts_with("http://") || endpoint.starts_with("https://"));
    let direct = match config.owner_credential(owner) {
        Some(mapping) => match env(&mapping.variable) {
            Some(value) if !value.trim().is_empty() => {
                Some((Secret::new(value.trim()), mapping.variable.as_str()))
            }
            _ => {
                return failure(
                    kind::CREDENTIAL_MISSING,
                    variable_missing_message(owner, &mapping.variable),
                    Map::new(),
                )
            }
        },
        None if gateway_bound => None,
        None if config.owners.is_empty() => {
            return failure(kind::GATEWAY_MISSING, gateway_missing_message(), Map::new())
        }
        None => {
            return failure(
                kind::CREDENTIAL_MISSING,
                no_credential_message(owner),
                Map::new(),
            )
        }
    };
    let (route, credential) = match &direct {
        Some((secret, variable)) => (
            Route::Direct {
                base_url: &config.api_url,
                secret,
            },
            *variable,
        ),
        None => (Route::Gateway, GATEWAY_CREDENTIAL),
    };

    let mut link = Link {
        transport,
        route,
        credential,
    };
    let response = match operation(&mut link) {
        Ok(response) => response,
        Err(response) => response,
    };
    match route {
        Route::Direct { secret, .. } => redact_response(response, secret.expose()),
        Route::Gateway => response,
    }
}

/// Which repo a call is for, each name in the operator's spelling.
#[derive(Debug, Clone, Copy)]
enum Target<'c> {
    /// A pinned repo.
    Pinned(&'c str),
    /// `config.pr_upstream`, with the one pinned repo whose pull requests and runs it is for.
    Upstream { upstream: &'c str, pinned: &'c str },
}

impl<'c> Target<'c> {
    /// The pinned repo behind the call, whose owner's credential it uses.
    fn pinned(self) -> &'c str {
        match self {
            Target::Pinned(pinned) | Target::Upstream { pinned, .. } => pinned,
        }
    }
}

/// The repo a call is for: the one named by `asked` (case-insensitively), a pinned repo before
/// `pr_upstream`, or the only one pinned when `asked` is `None`.
fn resolve_target<'c>(config: &'c Config, asked: Option<&str>) -> Result<Target<'c>, Response> {
    let pinned = || config.repos.join(", ");
    match (asked, config.repos.as_slice()) {
        (None, [only]) => Ok(Target::Pinned(only)),
        (None, many) => Err(failure(
            kind::INVALID_INPUT,
            format!(
                "\"repo\" is required: this tool's config: pins {} repos ({}); name the one \
                 this call is for as owner/name",
                many.len(),
                pinned()
            ),
            Map::new(),
        )),
        (Some(asked), repos) => {
            if let Some(repo) = config.pinned_repo(asked) {
                return Ok(Target::Pinned(repo));
            }
            let mut also = String::new();
            if let (Some(upstream), [only]) = (config.pr_upstream.as_deref(), repos) {
                if config::same_name(upstream, asked) {
                    return Ok(Target::Upstream {
                        upstream,
                        pinned: only,
                    });
                }
                also = format!(
                    ", and open, edit and read pull requests on its pr_upstream {upstream}"
                );
            }
            Err(failure(
                kind::REPO_NOT_ALLOWED,
                format!(
                    "repo '{asked}' is not pinned by this tool's config:; this tool's entry may \
                     only touch {}{also}",
                    pinned()
                ),
                Map::new(),
            ))
        }
    }
}

fn variable_missing_message(owner: &str, variable: &str) -> String {
    format!(
        "owner '{owner}' uses the token in the environment variable {variable}, which is unset \
         or empty in this tool's environment; list {variable} in the capsule's \
         capabilities.env.allow and set it in the environment mur run starts from"
    )
}

fn no_credential_message(owner: &str) -> String {
    format!(
        "owner '{owner}' has no credential: this tool's config: maps no variable to it under \
         owners, and the entry binds no gateway; add owners: {{{owner}: <VARIABLE>}} to config: \
         (and list the variable in the capsule's capabilities.env.allow), or bind gateway: \
         {{endpoint: {}, api_key: {}}} on the tool-github entry",
        crate::SUGGESTED_ENDPOINT,
        crate::SUGGESTED_KEY_REFERENCE
    )
}

fn run_inner(
    config: &Config,
    repo: &str,
    op: Input,
    transport: &mut Link<'_>,
    repo_root: &Path,
) -> Result<Response, Response> {
    match op {
        Input::Push(input) => push(config, repo, input, transport, repo_root),
        Input::Fetch(input) => fetch(repo, input, transport, repo_root),
        Input::BranchView(input) => branch_view(repo, input, transport),
        Input::PrCreate(input) => pr_create(config, repo, input, transport, repo_root),
        Input::PrEdit(input) => pr_edit(config, repo, None, input, transport, repo_root),
        Input::PrView(input) => pr_view(repo, None, input, transport),
        Input::PrList(input) => pr_list(repo, input, transport),
        Input::PrMerge(input) => pr_merge(config, repo, input, transport),
        Input::RunList(input) => run_list(repo, None, input, transport),
        Input::RunJobs(input) => run_jobs(repo, input, transport),
        Input::JobLog(input) => job_log(repo, input, transport),
        Input::RunRerunFailed(input) => run_rerun_failed(config, repo, input, transport),
        Input::PrClose(input) => pr_close(config, repo, input, transport),
        Input::BranchDelete(input) => branch_delete(config, repo, input, transport),
        Input::PrEnqueue(input) => pr_enqueue(config, repo, input, transport),
    }
}

/// One call's operation, ready for the [`Link`] its credential gives.
type Operation<'a> = Box<dyn FnOnce(&mut Link<'_>) -> Result<Response, Response> + 'a>;

// ── the upstream ─────────────────────────────────────────────────────────────

/// The ops [`upstream_operation`] allows, as its refusal lists them.
const UPSTREAM_OPS: &str = "pr_create, pr_view, pr_edit, pr_list, run_list, run_jobs and job_log";

/// `op` on `upstream`: an allow list, so an op is refused there until it is named here. Every
/// refusal it returns, a disallowed op or an unusable head branch, comes before the credential
/// is looked up. No `allow_*` key of `config` is read for the upstream.
///
/// The only writes an allowed op makes are `POST /pulls` and, after the pull request was read and
/// found ours, `PATCH /pulls/{n}`.
fn upstream_operation<'a>(
    config: &'a Config,
    upstream: &'a str,
    pinned: &'a str,
    op: Input,
    repo_root: &'a Path,
) -> Result<Operation<'a>, Response> {
    Ok(match op {
        Input::PrCreate(mut input) => {
            input.head = upstream_head(&input.head, upstream, pinned)?;
            Box::new(move |link| open_pr(config, upstream, Some(pinned), input, link, repo_root))
        }
        Input::PrView(input) => Box::new(move |link| pr_view(upstream, Some(pinned), input, link)),
        Input::PrEdit(input) => {
            Box::new(move |link| pr_edit(config, upstream, Some(pinned), input, link, repo_root))
        }
        Input::PrList(mut input) => {
            if let Some(head) = input.head.as_deref() {
                input.head = Some(upstream_head(head, upstream, pinned)?);
            }
            Box::new(move |link| upstream_pr_list(upstream, pinned, input, link))
        }
        Input::RunList(input) => {
            Box::new(move |link| run_list(upstream, Some(pinned), input, link))
        }
        Input::RunJobs(input) => Box::new(move |link| {
            let refused = format!("run {}", input.run_id);
            require_our_run(upstream, pinned, input.run_id, &refused, link)?;
            run_jobs(upstream, input, link)
        }),
        Input::JobLog(input) => Box::new(move |link| {
            require_our_job(upstream, pinned, input.job_id, link)?;
            job_log(upstream, input, link)
        }),
        refused => {
            return Err(failure(
                kind::OPERATION_NOT_ALLOWED,
                format!(
                    "{} is not allowed on the upstream {upstream}: this tool runs only \
                     {UPSTREAM_OPS} there, and no config: key changes this; leave \"repo\" out to \
                     use the pinned repo {pinned}",
                    refused.op()
                ),
                Map::new(),
            ))
        }
    })
}

/// Whether one owner holds both repos, where GitHub's `owner:branch` names the branch of only one.
fn same_owner(a: &str, b: &str) -> bool {
    config::same_name(repo_owner(a), repo_owner(b))
}

/// Whether a pull request or workflow run on the upstream is ours: its head repo is the pinned
/// repo. One with no head repo, as from a deleted fork, is not.
fn is_ours(head_repo: Option<&str>, pinned: &str) -> bool {
    head_repo.is_some_and(|head_repo| config::same_name(head_repo, pinned))
}

/// The refusal of a pull request or run that is not ours. `subject` names it by the number or id
/// the caller gave, so nothing read from it reaches the result.
fn not_ours(subject: &str, upstream: &str, pinned: &str) -> Response {
    failure(
        kind::REPO_NOT_ALLOWED,
        format!(
            "{subject} on the upstream {upstream} is not from the pinned repo {pinned}; this tool \
             reads and edits on the upstream only what comes from {pinned}"
        ),
        Map::new(),
    )
}

/// `head` as the `<pinned owner>:<branch>` GitHub takes for a branch of `pinned`. The caller
/// gives `<branch>` or `<pinned owner>:<branch>`, the owner in any case.
fn upstream_head(head: &str, upstream: &str, pinned: &str) -> Result<String, Response> {
    let owner = repo_owner(pinned);
    let branch = match head.split_once(':') {
        Some((named, branch)) if config::same_name(named, owner) => branch,
        Some(_) => {
            return Err(failure(
                kind::REPO_NOT_ALLOWED,
                format!(
                    "head '{head}' is not a branch of the pinned repo {pinned}; on the upstream \
                     {upstream}, give head as <branch> or {owner}:<branch>"
                ),
                Map::new(),
            ))
        }
        None => head,
    };
    if !input::is_valid_ref_name(branch) {
        return Err(failure(
            kind::INVALID_INPUT,
            format!(
                "\"head\" must name a branch of {pinned} as <branch> or {owner}:<branch>, got \
                 {head:?}"
            ),
            Map::new(),
        ));
    }
    Ok(format!("{owner}:{branch}"))
}

/// `Ok` when the upstream's run `run_id` is ours, read with one `GET`. `subject` is what the
/// refusal names.
fn require_our_run(
    upstream: &str,
    pinned: &str,
    run_id: u64,
    subject: &str,
    link: &mut Link<'_>,
) -> Result<(), Response> {
    let reply = send(link, "GET", &github::get_run_path(upstream, run_id), None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    if !is_ours(github::run_head_repo(&reply.body), pinned) {
        return Err(not_ours(subject, upstream, pinned));
    }
    Ok(())
}

/// [`require_our_run`] for the run of job `job_id`: GitHub's job holds no head repo, only the id
/// of its run.
fn require_our_job(
    upstream: &str,
    pinned: &str,
    job_id: u64,
    link: &mut Link<'_>,
) -> Result<(), Response> {
    let reply = send(link, "GET", &github::get_job_path(upstream, job_id), None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    let run_id = github::job_run_id(&reply.body)
        .ok_or_else(|| response_invalid("GitHub's job response has no run_id".to_string()))?;
    require_our_run(upstream, pinned, run_id, &format!("job {job_id}"), link)
}

/// The transport and the route every request of one call takes, with the credential name its
/// refusal records carry.
struct Link<'a> {
    transport: &'a mut dyn Transport,
    route: Route<'a>,
    /// [`GATEWAY_CREDENTIAL`], or the name of the variable the direct route's token came from.
    credential: &'a str,
}

impl Link<'_> {
    /// `text` with the direct route's token replaced by [`REDACTED`].
    fn redact(&self, text: String) -> String {
        match self.route {
            Route::Direct { secret, .. } if text.contains(secret.expose()) => {
                text.replace(secret.expose(), REDACTED)
            }
            _ => text,
        }
    }
}

/// What one request sent, as a refusal record describes it. Never a header.
struct Sent {
    method: String,
    /// The path and query, starting with `/`, without the gateway address or `api_url`.
    path: String,
    credential: String,
    /// The body text sent, with the direct route's token redacted.
    body_text: Option<String>,
    /// The body's full length as sent, `0` with none.
    body_bytes: usize,
}

/// A response that reached this tool, with the request it answers.
struct Reply {
    status: u16,
    /// The parsed body; `null` when it was empty. On a status of 400 or more the direct
    /// route's token is already redacted from every string in it.
    body: Value,
    sent: Sent,
}

/// The headers one request of `link` carries: [`standard_headers`], and on the direct route the
/// token header.
fn request_headers(link: &Link<'_>, body_len: Option<usize>) -> Vec<(String, String)> {
    let mut headers = standard_headers(body_len);
    if let Route::Direct { secret, .. } = link.route {
        headers.push(crate::authorization_header(secret));
    }
    headers
}

/// Send one request and return its reply, or a ready-made failure [`Response`].
fn send(
    link: &mut Link<'_>,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Reply, Response> {
    let (reply, sent) = send_raw(link, method, path, body)?;
    accept(link, reply, sent)
}

/// `reply` as [`send`] returns it: a redirect is refused, and anything else goes through
/// [`parse_reply`].
fn accept(link: &Link<'_>, reply: HttpReply, sent: Sent) -> Result<Reply, Response> {
    if (300..400).contains(&reply.status) {
        let location = reply
            .location
            .clone()
            .unwrap_or_else(|| "<no Location header>".to_string());
        return Err(failure(
            kind::UPSTREAM_ERROR,
            format!(
                "GitHub answered HTTP {} (redirect to {location}); this tool does not follow \
                 redirects from the upstream",
                reply.status
            ),
            Map::new(),
        ));
    }
    parse_reply(link, reply, sent)
}

/// Send one request and return the reply as it came, with the record of what was sent.
fn send_raw(
    link: &mut Link<'_>,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<(HttpReply, Sent), Response> {
    let body_text = body.map(|value| value.to_string());
    let headers = request_headers(link, body_text.as_ref().map(String::len));
    let reply = link
        .transport
        .request_via(&link.route, method, path, &headers, body);
    record(link, method, path, body_text, reply)
}

/// One request of a [`send_all`] batch.
struct Ask {
    method: &'static str,
    path: String,
    body: Option<Value>,
}

impl Ask {
    fn get(path: String) -> Self {
        Self {
            method: "GET",
            path,
            body: None,
        }
    }
}

/// [`send`] for every request of `asks` at once, through [`Transport::request_many`]: one result
/// per ask, in the same order, each handled exactly as [`send`] handles its one reply. A caller
/// that stops at the first failure in this order reports the failure of the earliest request,
/// whichever reply arrived first.
fn send_all(link: &mut Link<'_>, asks: Vec<Ask>) -> Vec<Result<Reply, Response>> {
    let bodies: Vec<Option<String>> = asks
        .iter()
        .map(|ask| ask.body.as_ref().map(Value::to_string))
        .collect();
    let requests: Vec<HttpRequest> = asks
        .into_iter()
        .zip(&bodies)
        .map(|(ask, text)| HttpRequest {
            method: ask.method.to_string(),
            headers: request_headers(link, text.as_ref().map(String::len)),
            path: ask.path,
            body: ask.body,
        })
        .collect();
    let replies = link.transport.request_many(&link.route, &requests);
    assert_eq!(
        replies.len(),
        requests.len(),
        "the transport answered a batch with a different number of replies"
    );
    requests
        .iter()
        .zip(bodies)
        .zip(replies)
        .map(|((request, text), reply)| {
            let (reply, sent) = record(link, &request.method, &request.path, text, reply)?;
            accept(link, reply, sent)
        })
        .collect()
}

/// `reply` — the transport's answer to `method path` with `body_text` — paired with the record
/// of what was sent, or the `transport_error` failure when there was no answer.
fn record(
    link: &Link<'_>,
    method: &str,
    path: &str,
    body_text: Option<String>,
    reply: Result<HttpReply, String>,
) -> Result<(HttpReply, Sent), Response> {
    let reply = reply.map_err(|e| {
        failure(
            kind::TRANSPORT_ERROR,
            transport_error_message(&link.route, &e),
            Map::new(),
        )
    })?;
    let sent = Sent {
        method: method.to_string(),
        path: path.to_string(),
        credential: link.credential.to_string(),
        body_bytes: body_text.as_ref().map_or(0, String::len),
        body_text: body_text.map(|text| link.redact(text)),
    };
    Ok((reply, sent))
}

/// `reply` with its body parsed as JSON, and the direct route's token redacted from a refusal.
fn parse_reply(link: &Link<'_>, reply: HttpReply, sent: Sent) -> Result<Reply, Response> {
    let mut parsed: Value = if reply.body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&reply.body) {
            Ok(parsed) => parsed,
            Err(e) => {
                let invalid = failure(
                    kind::RESPONSE_INVALID,
                    format!("GitHub's response is not valid JSON: {e}"),
                    Map::new(),
                );
                if reply.status < 400 {
                    return Err(invalid);
                }
                let refused = Reply {
                    status: reply.status,
                    body: Value::Null,
                    sent,
                };
                return Err(with_record(invalid, &refused));
            }
        }
    };
    if reply.status >= 400 {
        if let Route::Direct { secret, .. } = link.route {
            redact_value(&mut parsed, secret.expose());
        }
    }
    Ok(Reply {
        status: reply.status,
        body: parsed,
        sent,
    })
}

fn transport_error_message(route: &Route<'_>, error: &str) -> String {
    match route {
        Route::Gateway => format!("the request to the credential gateway failed: {error}"),
        Route::Direct { base_url, .. } => format!(
            "the direct request to api_url {base_url} failed: {error}; murmur refuses a direct \
             request the entry does not allow before it connects, so check this tool's api_url \
             and that the entry's capabilities.network.allow (and the capsule's) reaches its host"
        ),
    }
}

/// The failure for a GitHub refusal, carrying the record of the request it answers.
fn refusal(reply: &Reply) -> Response {
    with_record(upstream_error(reply.status, &reply.body), reply)
}

/// [`refusal`] with `hint` appended to its message and summary.
fn refusal_with_hint(reply: &Reply, hint: &str) -> Response {
    with_record(
        upstream_error_with_hint(reply.status, &reply.body, hint),
        reply,
    )
}

/// `response` with `data.request`: the record of the request `reply` answers. Taking the reply
/// rather than "the last request sent" is what ties the record to the response the failure
/// reports.
fn with_record(response: Response, reply: &Reply) -> Response {
    with_data(response, "request", request_record(reply))
}

/// `{method, path, credential, status, github_message, errors?, errors_omitted?, body,
/// body_bytes, body_truncated}` for a refused request. No header, no token, no address.
fn request_record(reply: &Reply) -> Value {
    let sent = &reply.sent;
    let message = reply
        .body
        .get("message")
        .and_then(Value::as_str)
        .map(|message| clip_chars(message, MAX_GITHUB_MESSAGE_CHARS));
    let mut record = Map::new();
    record.insert("method".to_string(), json!(sent.method));
    record.insert("path".to_string(), json!(sent.path));
    record.insert("credential".to_string(), json!(sent.credential));
    record.insert("status".to_string(), json!(reply.status));
    record.insert("github_message".to_string(), json!(message));
    let (entries, omitted, _) = github_errors(&reply.body);
    if !entries.is_empty() {
        if omitted > 0 {
            record.insert("errors_omitted".to_string(), json!(omitted));
        }
        record.insert("errors".to_string(), Value::Array(entries));
    }
    let (body, truncated) = match &sent.body_text {
        Some(text) => {
            let kept = cut_at_char_boundary(text, MAX_RECORDED_BODY_BYTES);
            (json!(kept), kept.len() < text.len())
        }
        None => (Value::Null, false),
    };
    record.insert("body".to_string(), body);
    record.insert("body_bytes".to_string(), json!(sent.body_bytes));
    record.insert("body_truncated".to_string(), json!(truncated));
    Value::Object(record)
}

/// The longest prefix of `text` at most `max_bytes` long that ends on a character boundary.
fn cut_at_char_boundary(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Every string in `value` (object keys included) with `secret` replaced by [`REDACTED`].
/// Returns whether anything changed.
fn redact_value(value: &mut Value, secret: &str) -> bool {
    match value {
        Value::String(text) if text.contains(secret) => {
            *text = text.replace(secret, REDACTED);
            true
        }
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |changed, item| redact_value(item, secret) | changed),
        Value::Object(map) => {
            let mut changed = false;
            let entries = std::mem::take(map);
            for (key, mut item) in entries {
                changed |= redact_value(&mut item, secret);
                let key = if key.contains(secret) {
                    changed = true;
                    key.replace(secret, REDACTED)
                } else {
                    key
                };
                map.insert(key, item);
            }
            changed
        }
        _ => false,
    }
}

/// `response` with `secret` replaced by [`REDACTED`] in its summary, its data (every string in
/// the JSON, then the text itself) and every metadata key and value.
fn redact_response(mut response: Response, secret: &str) -> Response {
    if secret.is_empty() {
        return response;
    }
    response.summary = response.summary.replace(secret, REDACTED);
    if let Ok(mut data) = serde_json::from_str::<Value>(&response.data) {
        if redact_value(&mut data, secret) {
            response.data = data.to_string();
        }
    }
    response.data = response.data.replace(secret, REDACTED);
    for (key, value) in &mut response.metadata {
        *key = key.replace(secret, REDACTED);
        *value = value.replace(secret, REDACTED);
    }
    response
}

fn upstream_error(status: u16, body: &Value) -> Response {
    upstream_error_with_hint(status, body, "")
}

/// [`upstream_error`] with `hint` appended to its message and summary.
fn upstream_error_with_hint(status: u16, body: &Value, hint: &str) -> Response {
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>");
    let (entries, omitted, rendered) = github_errors(body);
    let mut summary = format!("GitHub answered HTTP {status}: {message}");
    let mut extra = Map::new();
    extra.insert("http_status".to_string(), json!(status));
    if !entries.is_empty() {
        let mut list = rendered.join("; ");
        if omitted > 0 {
            list.push_str(&format!("; +{omitted} more"));
            extra.insert("errors_omitted".to_string(), json!(omitted));
        }
        summary.push_str(&format!(" ({list})"));
        extra.insert("errors".to_string(), Value::Array(entries));
    }
    summary.push_str(hint);
    failure(upstream_kind(status, message), summary, extra)
}

/// Most entries of GitHub's `errors` list a failure carries; the rest are only counted.
const MAX_GITHUB_ERRORS: usize = 10;
/// Most characters kept from one string in GitHub's `errors` list, before the `…` marker.
const MAX_GITHUB_ERROR_CHARS: usize = 200;
/// The keys kept from an object entry of GitHub's `errors` list. Every other key is dropped:
/// `value`, for one, can echo back what the request submitted.
const GITHUB_ERROR_KEYS: [&str; 4] = ["resource", "field", "code", "message"];

/// GitHub's `errors` list from a refusal body, sanitized: the kept entries (at most
/// [`MAX_GITHUB_ERRORS`]), how many more survived sanitizing, and each kept entry rendered
/// for the summary. An absent or non-array `errors` gives no entries.
fn github_errors(body: &Value) -> (Vec<Value>, usize, Vec<String>) {
    let Some(list) = body.get("errors").and_then(Value::as_array) else {
        return (Vec::new(), 0, Vec::new());
    };
    let mut surviving = list.iter().filter_map(github_error_entry);
    let mut entries = Vec::new();
    let mut rendered = Vec::new();
    for (entry, text) in surviving.by_ref().take(MAX_GITHUB_ERRORS) {
        entries.push(entry);
        rendered.push(text);
    }
    (entries, surviving.count(), rendered)
}

/// One entry of GitHub's `errors` list, sanitized and rendered, or `None` when nothing in it
/// is kept. A string entry is kept as itself; an object keeps only the string values of
/// [`GITHUB_ERROR_KEYS`].
fn github_error_entry(entry: &Value) -> Option<(Value, String)> {
    match entry {
        Value::String(text) => {
            let text = clip(text);
            Some((json!(text), text))
        }
        Value::Object(object) => {
            let mut kept = Map::new();
            for key in GITHUB_ERROR_KEYS {
                if let Some(text) = object.get(key).and_then(Value::as_str) {
                    kept.insert(key.to_string(), json!(clip(text)));
                }
            }
            if kept.is_empty() {
                return None;
            }
            let text = render_github_error(&kept);
            Some((Value::Object(kept), text))
        }
        _ => None,
    }
}

/// `label: detail`, or whichever of the two exists. The label is `field`, else `resource`.
/// The detail is `code` with ` (<message>)` when `code` is not `custom`, else `message`; a
/// lone `custom` code with neither label nor message renders as `custom`.
fn render_github_error(kept: &Map<String, Value>) -> String {
    let get = |key: &str| kept.get(key).and_then(Value::as_str);
    let label = get("field").or_else(|| get("resource"));
    let message = get("message");
    let detail = match get("code") {
        Some(code) if code != "custom" => Some(match message {
            Some(message) => format!("{code} ({message})"),
            None => code.to_string(),
        }),
        _ => message.map(str::to_string),
    };
    match (label, detail) {
        (Some(label), Some(detail)) => format!("{label}: {detail}"),
        (Some(label), None) => label.to_string(),
        (None, Some(detail)) => detail,
        (None, None) => get("code").unwrap_or_default().to_string(),
    }
}

/// `text` cut to [`MAX_GITHUB_ERROR_CHARS`] characters, with `…` appended when it was cut.
fn clip(text: &str) -> String {
    clip_chars(text, MAX_GITHUB_ERROR_CHARS)
}

/// `text` cut to `max` characters, with `…` appended when it was cut.
fn clip_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// GitHub answers both its primary and its secondary rate limit with a 403 (sometimes a 429)
/// whose message names the limit; any other 403 is a permission refusal.
fn upstream_kind(status: u16, message: &str) -> &'static str {
    match status {
        401 => kind::UPSTREAM_UNAUTHORIZED,
        429 => kind::RATE_LIMITED,
        403 if message.to_ascii_lowercase().contains("rate limit") => kind::RATE_LIMITED,
        403 => kind::UPSTREAM_FORBIDDEN,
        404 => kind::NOT_FOUND,
        _ => kind::UPSTREAM_ERROR,
    }
}

// ── push ──────────────────────────────────────────────────────────────────────

fn push(
    config: &Config,
    repo: &str,
    input: PushInput,
    transport: &mut Link<'_>,
    repo_root: &Path,
) -> Result<Response, Response> {
    let git_dir = local_git_dir(repo_root, &input.repo_path, "")?;
    // Opened once, here, before any request: this is the one place the push's pack set is read
    // from disk, and every object the walk below needs is served from this same store.
    let store = ObjectStore::open(&git_dir).map_err(store_open_error_response)?;

    let reply = send(transport, "GET", &github::get_repo_path(repo), None)?;
    let (status, repo_body) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let default_branch = github::default_branch(repo_body)
        .map_err(|e| failure(kind::RESPONSE_INVALID, e, Map::new()))?;

    if input.remote_branch == default_branch && !config.allow_push_default_branch {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            format!(
                "'{}' is this repo's default branch; set allow_push_default_branch: true on \
                 this tool's config: to push directly to it",
                input.remote_branch
            ),
            Map::new(),
        ));
    }

    if input.force && !config.allow_force_push {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            "the input asked to force-push, but this tool's config: does not set \
             allow_force_push: true"
                .to_string(),
            Map::new(),
        ));
    }
    let effective_force = input.force && config.allow_force_push;

    // The lease and the repository's GraphQL ID its ref update names, both known before the
    // first upload, so a push the lease refuses uploads nothing.
    let lease = match input.expected_remote_sha.as_deref() {
        Some(expected) => Some((
            expected,
            github::repo_node_id(repo_body).map_err(response_invalid)?,
        )),
        None => None,
    };

    let remote_sha = read_branch(transport, repo, &input.remote_branch)?;
    let created = remote_sha.is_none();
    if let Some((expected, _)) = lease {
        if !lease_holds(expected, remote_sha.as_deref()) {
            return Err(remote_moved(
                &input.remote_branch,
                expected,
                remote_sha.as_deref(),
            ));
        }
    }

    let mut on_remote = |sha: &str| -> Result<bool, Response> {
        let reply = send(transport, "GET", &github::get_commit_path(repo, sha), None)?;
        match reply.status {
            200 => Ok(true),
            404 => Ok(false),
            _ => Err(refusal(&reply)),
        }
    };
    let plan = walk::plan_push(
        &store,
        &input.head_sha,
        remote_sha.as_deref(),
        effective_force,
        &mut on_remote,
    )?;

    for blob in &plan.blobs {
        let body = github::create_blob_body(&blob.content);
        let reply = send(
            transport,
            "POST",
            &github::create_blob_path(repo),
            Some(&body),
        )?;
        let (status, response) = (reply.status, &reply.body);
        if status != 201 {
            return Err(refusal(&reply));
        }
        verify_sha(response, &blob.sha)?;
    }
    for tree in &plan.trees {
        let body = github::create_tree_body(&tree.entries);
        let reply = send(
            transport,
            "POST",
            &github::create_tree_path(repo),
            Some(&body),
        )?;
        let (status, response) = (reply.status, &reply.body);
        if status != 201 {
            return Err(refusal(&reply));
        }
        verify_sha(response, &tree.sha)?;
    }
    for commit in &plan.commits {
        let body = github::create_commit_body(&commit.commit);
        let reply = send(
            transport,
            "POST",
            &github::create_commit_path(repo),
            Some(&body),
        )?;
        let (status, response) = (reply.status, &reply.body);
        if status != 201 {
            return Err(refusal(&reply));
        }
        verify_sha(response, &commit.sha)?;
    }

    if let Some((expected, repository_id)) = &lease {
        update_ref_leased(
            transport,
            repo,
            repository_id,
            &input.remote_branch,
            expected,
            &input.head_sha,
            effective_force,
        )?;
        return Ok(pushed(
            repo,
            &input,
            created,
            remote_sha,
            plan.object_count(),
        ));
    }

    let reply = if created {
        let body = github::create_ref_body(&input.remote_branch, &input.head_sha);
        send(
            transport,
            "POST",
            &github::create_ref_path(repo),
            Some(&body),
        )?
    } else {
        let body = github::update_ref_body(&input.head_sha, effective_force);
        send(
            transport,
            "PATCH",
            &github::update_ref_path(repo, &input.remote_branch),
            Some(&body),
        )?
    };
    let status = reply.status;
    if status == 409 || status == 422 {
        return Err(with_record(
            failure(
                kind::CONFLICT,
                "GitHub refused the ref update as a non-fast-forward; the remote branch moved"
                    .to_string(),
                Map::new(),
            ),
            &reply,
        ));
    }
    if !(200..300).contains(&status) {
        return Err(refusal(&reply));
    }

    Ok(pushed(
        repo,
        &input,
        created,
        remote_sha,
        plan.object_count(),
    ))
}

/// The result of a push that landed. `previous_sha` is the branch tip read before the push,
/// `None` when it created the branch.
fn pushed(
    repo: &str,
    input: &PushInput,
    created: bool,
    previous_sha: Option<String>,
    objects_uploaded: usize,
) -> Response {
    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("remote_branch".to_string(), json!(input.remote_branch));
    data.insert("head_sha".to_string(), json!(input.head_sha));
    data.insert("created".to_string(), json!(created));
    data.insert("previous_sha".to_string(), json!(previous_sha));
    data.insert("objects_uploaded".to_string(), json!(objects_uploaded));
    Response {
        status: OpStatus::Passed,
        summary: format!(
            "pushed {objects_uploaded} object(s) to {}:{}",
            repo, input.remote_branch
        ),
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "mutate".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{}:branch:{}", repo, input.remote_branch),
            ),
        ],
    }
}

/// Whether a branch whose tip is `remote_sha` (`None`: absent) satisfies the lease `expected`.
fn lease_holds(expected: &str, remote_sha: Option<&str>) -> bool {
    match remote_sha {
        None => expected == input::NO_BRANCH_SHA,
        Some(remote) => remote == expected,
    }
}

/// The `remote_moved` failure: `branch` holds `remote_sha` (`None`: it does not exist), not the
/// lease's `expected`.
fn remote_moved(branch: &str, expected: &str, remote_sha: Option<&str>) -> Response {
    let wanted = if expected == input::NO_BRANCH_SHA {
        "to not exist".to_string()
    } else {
        format!("at {}", short(expected))
    };
    let found = match remote_sha {
        Some(sha) => format!("is at {}", short(sha)),
        None => "does not exist".to_string(),
    };
    let mut extra = Map::new();
    extra.insert("remote_sha".to_string(), json!(remote_sha));
    extra.insert("expected_remote_sha".to_string(), json!(expected));
    failure(
        kind::REMOTE_MOVED,
        format!(
            "the lease expected '{branch}' {wanted}, but it {found}; the branch did not move. \
             Read it again with branch_view before retrying"
        ),
        extra,
    )
}

/// Move `branch` from the lease's `expected` to `head_sha` with GitHub's atomic compare-and-swap
/// (`updateRefs` with `beforeOid`). A refused update is re-read: a branch that no longer holds
/// `expected` is `remote_moved`, anything else `upstream_error` with GitHub's message.
fn update_ref_leased(
    transport: &mut Link<'_>,
    repo: &str,
    repository_id: &str,
    branch: &str,
    expected: &str,
    head_sha: &str,
    force: bool,
) -> Result<(), Response> {
    let body = github::update_refs_body(repository_id, branch, expected, head_sha, force);
    let reply = send(transport, "POST", github::GRAPHQL_PATH, Some(&body))?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    if github::update_refs_applied(&reply.body) {
        return Ok(());
    }
    let message = github::graphql_errors(&reply.body)
        .unwrap_or_else(|| "updateRefs returned no result".to_string());
    let now = read_branch(transport, repo, branch)?;
    if !lease_holds(expected, now.as_deref()) {
        return Err(remote_moved(branch, expected, now.as_deref()));
    }
    Err(with_record(
        failure(
            kind::UPSTREAM_ERROR,
            format!(
                "GitHub refused to move '{branch}' (it still holds the lease's commit): {}",
                clip_chars(&message, MAX_GITHUB_MESSAGE_CHARS)
            ),
            Map::new(),
        ),
        &reply,
    ))
}

/// The tip of exactly `branch` on `repo`, `None` when it does not exist: the read `push`,
/// `fetch`, `branch_view` and `branch_delete` take a branch's existence from. See
/// [`read_branch_reply`].
fn read_branch(
    transport: &mut Link<'_>,
    repo: &str,
    branch: &str,
) -> Result<Option<String>, Response> {
    read_branch_reply(transport, repo, branch).map(|(sha, _)| sha)
}

/// [`read_branch`] with the reply it read, for a caller that reports an absent branch with the
/// request record. A 404 is absent, and so is a 200 that lists only other branches (GitHub's
/// prefix matches, see [`github::exact_branch_sha`]); any other status is a refusal.
fn read_branch_reply(
    transport: &mut Link<'_>,
    repo: &str,
    branch: &str,
) -> Result<(Option<String>, Reply), Response> {
    let reply = send(transport, "GET", &github::get_ref_path(repo, branch), None)?;
    let sha = match reply.status {
        200 => github::exact_branch_sha(&reply.body, branch).map_err(response_invalid)?,
        404 => None,
        _ => return Err(refusal(&reply)),
    };
    Ok((sha, reply))
}

fn verify_sha(response: &Value, expected: &str) -> Result<(), Response> {
    let actual = github::created_sha(response)
        .map_err(|e| failure(kind::RESPONSE_INVALID, e, Map::new()))?;
    if actual != expected {
        return Err(failure(
            kind::RESPONSE_INVALID,
            format!(
                "GitHub computed sha {actual} for an object this tool sent as {expected}; \
                 the remote object store would not byte-reproduce the local history"
            ),
            Map::new(),
        ));
    }
    Ok(())
}

/// Map a failure to open the pack set (before any GitHub request was sent) to a `repo_unreadable`
/// response, naming the specific file or size at fault.
fn store_open_error_response(error: PackOpenError) -> Response {
    let message = match error {
        PackOpenError::Alternates(path) => format!(
            "{} is present; this tool does not resolve objects through git alternates",
            path.display()
        ),
        PackOpenError::Unmatched(path) => format!(
            "{} has no matching pack index/data file; a packfile's .pack and .idx must both \
             be present",
            path.display()
        ),
        PackOpenError::Corrupt(path) => {
            format!(
                "{} could not be read as a well-formed pack index or pack data file",
                path.display()
            )
        }
        PackOpenError::TooLarge { observed, ceiling } => format!(
            "the pack files under objects/pack total {observed} bytes, exceeding this tool's \
             {ceiling}-byte ceiling; refusing to read them into memory"
        ),
    };
    failure(kind::REPO_UNREADABLE, message, Map::new())
}

impl From<PlanError> for Response {
    fn from(error: PlanError) -> Self {
        match error {
            PlanError::Unreadable(message) => failure(kind::REPO_UNREADABLE, message, Map::new()),
            PlanError::Signed(sha) => failure(
                kind::INVALID_INPUT,
                format!(
                    "commit {sha} carries a gpgsig header (a GPG or SSH signature) and is not on \
                     GitHub yet; this tool cannot upload a signed commit through GitHub's API, so \
                     the push is refused"
                ),
                Map::new(),
            ),
            PlanError::Gitlink(name) => failure(
                kind::INVALID_INPUT,
                format!("tree entry {name} is a gitlink (a submodule); pushing a gitlink is not supported"),
                Map::new(),
            ),
            PlanError::Corrupt(sha) => failure(
                kind::REPO_UNREADABLE,
                format!("object {sha} could not be read as a well-formed git object"),
                Map::new(),
            ),
            PlanError::NotFastForward => failure(
                kind::CONFLICT,
                "the local range does not build on the remote branch's current tip; pass force: \
                 true (and set allow_force_push: true in config:) to overwrite it"
                    .to_string(),
                Map::new(),
            ),
        }
    }
}

/// The git directory of the repository at `repo_path` (a worktree's `.git`, or a bare repo
/// itself), refused as `repo_unreadable` when it has no objects directory, with `hint` appended
/// to the message.
fn local_git_dir(repo_root: &Path, repo_path: &str, hint: &str) -> Result<PathBuf, Response> {
    let git_dir = resolve_git_dir(&repo_root.join(repo_path));
    if !git_dir.join("objects").is_dir() {
        return Err(failure(
            kind::REPO_UNREADABLE,
            format!(
                "{} is not a readable git repository: it has no objects directory{hint}",
                git_dir.display()
            ),
            Map::new(),
        ));
    }
    Ok(git_dir)
}

fn resolve_git_dir(repo_path: &Path) -> PathBuf {
    let dot_git = repo_path.join(".git");
    if dot_git.is_dir() {
        dot_git
    } else {
        repo_path.to_path_buf()
    }
}

// ── fetch ─────────────────────────────────────────────────────────────────────

/// Most commits one fetch rebuilds before refusing: a bound on the requests and memory a single
/// call spends, far above what a branch gains between two fetches.
const MAX_FETCH_COMMITS: usize = 10_000;

/// Objects a fetch has rebuilt and verified, written only once all of them are: the trees and
/// blobs in the order [`Fetched::write_order`] gives, then the `shallow` lines, then the
/// commits, and the remote-tracking ref last.
struct Fetched<'a> {
    repo: &'a str,
    git_dir: &'a Path,
    store: ObjectStore<'a>,
    /// Trees and blobs already requested or found held, so each is considered once.
    seen: HashSet<String>,
    /// Trees and blobs in the order they were requested: one level of the trees under the
    /// fetched commits after another, top level first.
    contents: Vec<(ObjectKind, String, Vec<u8>)>,
    /// Fetched commits, in [`Selection::commits`] order.
    commits: Vec<(String, Vec<u8>)>,
    /// Fetched commits with a parent the repository neither holds nor fetches: a shallow
    /// clone's new edge, added to its `shallow` file.
    grafts: Vec<String>,
}

/// The commit graph one fetch has learned from GitHub, and where the local repository's history
/// stops: what decides which commits a fetch takes.
///
/// The walk from the branch tip goes through commits the repository lacks and stops at any
/// commit it holds and at its shallow boundary. It also stops at a commit that is an ancestor —
/// in the graph GitHub has returned so far — of a held commit or of a boundary commit: such a
/// commit is not held, yet the clone's history contains it, and leaving it out is how git itself
/// keeps the history below a shallow clone's edge out of a fetch. A walked commit whose
/// committer date is not newer than what the boundary's unexplored history may hold could still
/// be such an ancestor, so the boundary's history is paged back past that date before the walk
/// is final.
///
/// The branch tip is the exception: one the repository lacks is always taken, even at or below
/// the boundary — a stale or already merged branch — and, its parents being cut, it becomes a
/// new edge of the shallow clone.
///
/// A taken commit with one parent held or taken and another below the boundary also takes that
/// cut parent: git ignores every parent of a commit its `shallow` file lists, so only a commit
/// whose parents are all cut can become the clone's new edge.
///
/// A `depth` limits the walk the way `git clone --depth` does: the walk is breadth-first from
/// the tip, which is at distance 0, and a commit is taken only while its shortest distance from
/// the tip is below `depth`. A parent beyond it is cut like a parent below the boundary, except
/// that a commit with such a parent becomes a new edge whatever its other parents are, as in
/// git, and no history is asked for beyond the depth.
struct CommitWalk {
    /// Every commit of every GraphQL history batch this fetch received, by sha.
    known: HashMap<String, RemoteCommit>,
    /// The known commits the repository holds: where exclusion starts, with `boundary`.
    known_held: Vec<String>,
    /// The parents of each commit `shallow` lists — commits a shallow clone's history reaches
    /// but does not hold — each with the committer time of the listed commit, which bounds the
    /// dates of its ancestors. Empty for a full clone.
    boundary: HashMap<String, i64>,
    /// Shas a GraphQL history query was sent for.
    asked: HashSet<String>,
}

/// What [`CommitWalk::select`] found from the tip.
struct Selection {
    /// The commits to fetch: first the ones the walk from the tip took, then the cut parents
    /// of the mixed merges among them.
    commits: Vec<String>,
    /// How many of `commits` the walk from the tip took.
    walked: usize,
    /// Shas the walk reached but no batch has described yet, so it cannot tell whether to take
    /// them or what their parents are.
    unknown: Vec<String>,
    /// The excluded shas no batch has described yet and the repository does not hold — where
    /// the history below the boundary continues — each with the newest committer time any of
    /// its ancestors can have.
    frontier: Vec<(String, i64)>,
}

/// `commit`'s committer time in seconds since the epoch, if GitHub's date parses.
fn committer_time(commit: &RemoteCommit) -> Option<i64> {
    date::from_iso8601(&commit.committer.date)
        .ok()
        .map(|(seconds, _, _)| seconds)
}

impl CommitWalk {
    /// An empty graph for the repository `store` holds, its shallow boundary read from
    /// `<git_dir>/shallow`: each listed commit is read from the store for its parents and
    /// committer time. A listed sha the store does not contain is skipped, as git does — a fetch
    /// interrupted after recording its new edge leaves one; a listed object the store holds but
    /// cannot read as a commit is `repo_unreadable`.
    fn open(git_dir: &Path, store: &ObjectStore<'_>) -> Result<Self, Response> {
        let shallow = write::read_shallow(git_dir).map_err(|e| {
            failure(
                kind::REPO_UNREADABLE,
                format!("could not read {}: {e}", git_dir.join("shallow").display()),
                Map::new(),
            )
        })?;
        let mut boundary: HashMap<String, i64> = HashMap::new();
        for sha in shallow.iter().filter(|sha| store.contains(sha)) {
            let unreadable = || {
                failure(
                    kind::REPO_UNREADABLE,
                    format!(
                        "shallow commit {sha} listed in {} could not be read as a commit",
                        git_dir.join("shallow").display()
                    ),
                    Map::new(),
                )
            };
            let raw = store.read(sha).map_err(|_| unreadable())?;
            if raw.kind != ObjectKind::Commit {
                return Err(unreadable());
            }
            let commit = parse_commit(&raw.content).map_err(|_| unreadable())?;
            for parent in commit.parents {
                let newest = boundary.entry(parent).or_insert(commit.committer.seconds);
                *newest = (*newest).max(commit.committer.seconds);
            }
        }
        Ok(Self {
            known: HashMap::new(),
            known_held: Vec::new(),
            boundary,
            asked: HashSet::new(),
        })
    }

    /// Add one history batch's commits to the graph.
    fn learn(&mut self, batch: Vec<RemoteCommit>, store: &ObjectStore<'_>) {
        for commit in batch {
            if self.known.contains_key(&commit.sha) {
                continue;
            }
            if store.contains(&commit.sha) {
                self.known_held.push(commit.sha.clone());
            }
            self.known.insert(commit.sha.clone(), commit);
        }
    }

    /// The known commits that are held or on the boundary and every known ancestor of them,
    /// and the frontier of that set: see [`Selection::frontier`].
    fn excluded(&self, store: &ObjectStore<'_>) -> (HashSet<&str>, Vec<(String, i64)>) {
        let mut excluded = HashSet::new();
        let mut frontier = Vec::new();
        let mut stack: Vec<(&str, i64)> = self
            .known_held
            .iter()
            .map(|sha| (sha.as_str(), i64::MAX))
            .chain(
                self.boundary
                    .iter()
                    .map(|(sha, time)| (sha.as_str(), *time)),
            )
            .collect();
        while let Some((sha, newest)) = stack.pop() {
            if !excluded.insert(sha) {
                continue;
            }
            match self.known.get(sha) {
                Some(commit) => {
                    // An unreadable date bounds nothing: its parents may be as new as any.
                    let time = committer_time(commit).unwrap_or(i64::MAX);
                    stack.extend(commit.parents.iter().map(|parent| (parent.as_str(), time)));
                }
                None if !store.contains(sha) => frontier.push((sha.to_string(), newest)),
                None => {}
            }
        }
        (excluded, frontier)
    }

    /// Walk the known graph from `tip` and pick what to fetch, as the type's doc describes.
    fn select(&self, tip: &str, depth: Option<u64>, store: &ObjectStore<'_>) -> Selection {
        let (excluded, frontier) = self.excluded(store);
        let mut commits: Vec<String> = Vec::new();
        let mut taken: HashSet<&str> = HashSet::new();
        let mut unknown: Vec<String> = Vec::new();
        let mut visited = HashSet::new();
        // Shas first reached at `depth` or beyond.
        let mut too_deep: HashSet<&str> = HashSet::new();
        // Breadth-first, so a sha is first popped at its shortest distance from the tip.
        let mut queue = VecDeque::from([(tip, 0u64)]);
        while let Some((sha, distance)) = queue.pop_front() {
            if !visited.insert(sha) || (sha != tip && excluded.contains(sha)) || store.contains(sha)
            {
                continue;
            }
            if depth.is_some_and(|depth| distance >= depth) {
                too_deep.insert(sha);
                continue;
            }
            let Some((sha, commit)) = self.known.get_key_value(sha) else {
                unknown.push(sha.to_string());
                continue;
            };
            taken.insert(sha);
            commits.push(sha.clone());
            queue.extend(
                commit
                    .parents
                    .iter()
                    .map(|parent| (parent.as_str(), distance + 1)),
            );
        }
        let walked = commits.len();

        // A cut parent is excluded and not held; a commit with both kinds of parent takes its
        // cut ones, which can make another taken commit mixed in turn.
        loop {
            let mut cut_parents: Vec<&str> = Vec::new();
            for sha in &commits {
                let parents = &self.known[sha].parents;
                // A depth-cut parent already makes this commit an edge.
                if parents
                    .iter()
                    .any(|parent| too_deep.contains(parent.as_str()))
                {
                    continue;
                }
                let cut: Vec<&str> = parents
                    .iter()
                    .map(String::as_str)
                    .filter(|parent| {
                        excluded.contains(parent)
                            && !taken.contains(parent)
                            && !store.contains(parent)
                    })
                    .collect();
                if !cut.is_empty() && cut.len() < parents.len() {
                    cut_parents.extend(cut);
                }
            }
            let mut grew = false;
            for parent in cut_parents {
                match self.known.get_key_value(parent) {
                    Some((sha, _)) if taken.insert(sha) => {
                        commits.push(sha.clone());
                        grew = true;
                    }
                    Some(_) => {}
                    None if !unknown.iter().any(|sha| sha == parent) => {
                        unknown.push(parent.to_string());
                    }
                    None => {}
                }
            }
            if !grew {
                break;
            }
        }

        Selection {
            commits,
            walked,
            unknown,
            frontier,
        }
    }

    /// The next sha to ask GitHub's history for, or `None` when `selection` is final.
    ///
    /// The boundary's history comes first, while a walked commit may still lie in it: the
    /// frontier sha whose ancestors can be newest is asked, as long as they can be as new as
    /// the oldest walked commit. A sha the walk reached but no batch described comes next; the
    /// branch tip is the first of those.
    fn next_query(&self, selection: &Selection) -> Option<String> {
        let oldest_walked = selection.commits[..selection.walked]
            .iter()
            .map(|sha| committer_time(&self.known[sha]).unwrap_or(i64::MIN))
            .min();
        if let Some(oldest) = oldest_walked {
            let newest_frontier = selection
                .frontier
                .iter()
                .filter(|(sha, newest)| *newest >= oldest && !self.asked.contains(sha))
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)));
            if let Some((sha, _)) = newest_frontier {
                return Some(sha.clone());
            }
        }
        selection.unknown.first().cloned()
    }
}

impl Fetched<'_> {
    /// Every commit [`CommitWalk`] takes from `tip`, rebuilt from GitHub's GraphQL history and
    /// kept in `commits`; the root tree of each, for [`Fetched::contents_of`]. One history
    /// request goes out per sha [`CommitWalk::next_query`] names, each a sha no earlier batch
    /// described. A taken commit with a parent it neither takes nor holds is recorded in
    /// `grafts`.
    fn commits_from(
        &mut self,
        tip: &str,
        depth: Option<u64>,
        transport: &mut Link<'_>,
    ) -> Result<Vec<String>, Response> {
        if self.store.contains(tip) {
            return Ok(Vec::new());
        }
        let mut walk = CommitWalk::open(self.git_dir, &self.store)?;
        let selection = loop {
            let selection = walk.select(tip, depth, &self.store);
            if selection.commits.len() > MAX_FETCH_COMMITS {
                return Err(failure(
                    kind::OPERATION_NOT_ALLOWED,
                    format!(
                        "the branch is more than {MAX_FETCH_COMMITS} commits ahead of this \
                         repository; fetch it with a depth, or clone it outside the capsule"
                    ),
                    Map::new(),
                ));
            }
            let Some(sha) = walk.next_query(&selection) else {
                break selection;
            };
            walk.asked.insert(sha.clone());
            let body = github::commit_history_body(self.repo, &sha);
            let reply = send(transport, "POST", github::GRAPHQL_PATH, Some(&body))?;
            let (status, response) = (reply.status, &reply.body);
            if status != 200 {
                return Err(refusal(&reply));
            }
            if let Some(message) = github::graphql_errors(response) {
                return Err(failure(
                    kind::UPSTREAM_ERROR,
                    format!("GitHub's GraphQL API answered: {message}"),
                    Map::new(),
                ));
            }
            let history = github::parse_commit_history(response).map_err(response_invalid)?;
            if !history.iter().any(|commit| commit.sha == sha) {
                return Err(response_invalid(format!(
                    "GitHub's history for {sha} does not include it"
                )));
            }
            walk.learn(history, &self.store);
        };

        let taken: HashSet<&str> = selection.commits.iter().map(String::as_str).collect();
        let mut trees = Vec::new();
        for sha in &selection.commits {
            let commit = &walk.known[sha];
            let content = rebuild::rebuild_commit(commit).map_err(response_invalid)?;
            if commit
                .parents
                .iter()
                .any(|parent| !taken.contains(parent.as_str()) && !self.store.contains(parent))
            {
                self.grafts.push(sha.clone());
            }
            trees.push(commit.tree.clone());
            self.commits.push((sha.clone(), content));
        }
        Ok(trees)
    }

    /// Every tree and blob under `trees` that the local repository lacks, breadth first: each
    /// level's missing trees and blobs are requested together through [`send_all`], then the
    /// next level's. Gitlinks name commits in another repository and are not followed.
    fn contents_of(
        &mut self,
        trees: Vec<String>,
        transport: &mut Link<'_>,
    ) -> Result<(), Response> {
        let mut level: Vec<(ObjectKind, String)> = trees
            .into_iter()
            .map(|sha| (ObjectKind::Tree, sha))
            .collect();
        while !level.is_empty() {
            let wanted: Vec<(ObjectKind, String)> = level
                .into_iter()
                .filter(|(_, sha)| self.seen.insert(sha.clone()) && !self.store.contains(sha))
                .collect();
            let asks = wanted
                .iter()
                .map(|(object_kind, sha)| {
                    Ask::get(match object_kind {
                        ObjectKind::Tree => github::get_tree_path(self.repo, sha),
                        _ => github::get_blob_path(self.repo, sha),
                    })
                })
                .collect();
            let replies = send_all(transport, asks);
            let mut next = Vec::new();
            for ((object_kind, sha), reply) in wanted.into_iter().zip(replies) {
                let reply = reply?;
                if reply.status != 200 {
                    return Err(refusal(&reply));
                }
                let content = if object_kind == ObjectKind::Tree {
                    let entries =
                        github::parse_tree_response(&reply.body).map_err(response_invalid)?;
                    for entry in &entries {
                        if entry.is_tree() {
                            next.push((ObjectKind::Tree, entry.sha.clone()));
                        } else if !entry.is_gitlink() {
                            next.push((ObjectKind::Blob, entry.sha.clone()));
                        }
                    }
                    rebuild::encode_tree(&entries).map_err(response_invalid)?
                } else {
                    github::parse_blob_response(&reply.body).map_err(response_invalid)?
                };
                let content =
                    rebuild::verified(object_kind, &sha, content).map_err(response_invalid)?;
                self.contents.push((object_kind, sha, content));
            }
            level = next;
        }
        Ok(())
    }

    /// Every fetched object, each after every fetched object it names: all blobs, then the
    /// trees with each subtree before the trees containing it, then the commits with each
    /// parent before its children. `fetch` records the new shallow edge ([`Fetched::grafts`])
    /// between the last tree and the first commit, so a write interrupted part way leaves no
    /// written object that names one still missing and no written commit whose cut parent is
    /// unlisted, and a later fetch may treat everything written as complete. Such a write can
    /// leave a `shallow` line naming a commit not yet written, which git and
    /// [`CommitWalk::open`] skip.
    fn write_order(&self) -> Vec<(ObjectKind, &str, &[u8])> {
        let blobs = self
            .contents
            .iter()
            .filter(|(object_kind, _, _)| *object_kind != ObjectKind::Tree);
        let trees: Vec<(&str, &[u8])> = self
            .contents
            .iter()
            .filter(|(object_kind, _, _)| *object_kind == ObjectKind::Tree)
            .map(|(_, sha, content)| (sha.as_str(), content.as_slice()))
            .collect();
        let commits: Vec<(&str, &[u8])> = self
            .commits
            .iter()
            .map(|(sha, content)| (sha.as_str(), content.as_slice()))
            .collect();
        // Every tree and commit here was rebuilt by this tool and verified against its sha;
        // content that did not parse would name no dependency.
        let subtrees = |content: &[u8]| -> Vec<String> {
            parse_tree(content)
                .unwrap_or_default()
                .into_iter()
                .filter(|entry| entry.is_tree())
                .map(|entry| entry.sha)
                .collect()
        };
        let parents =
            |content: &[u8]| parse_commit(content).map_or_else(|_| Vec::new(), |c| c.parents);

        blobs
            .map(|(object_kind, sha, content)| (*object_kind, sha.as_str(), content.as_slice()))
            .chain(
                dependencies_first(&trees, subtrees)
                    .into_iter()
                    .map(|(sha, content)| (ObjectKind::Tree, sha, content)),
            )
            .chain(
                dependencies_first(&commits, parents)
                    .into_iter()
                    .map(|(sha, content)| (ObjectKind::Commit, sha, content)),
            )
            .collect()
    }
}

/// `objects` reordered so each comes after every other member of `objects` that
/// `dependencies` names in its content: a depth-first post-order over the graph they form.
fn dependencies_first<'a>(
    objects: &[(&'a str, &'a [u8])],
    dependencies: impl Fn(&[u8]) -> Vec<String>,
) -> Vec<(&'a str, &'a [u8])> {
    let index: HashMap<&str, usize> = objects
        .iter()
        .enumerate()
        .map(|(i, (sha, _))| (*sha, i))
        .collect();
    let mut entered = vec![false; objects.len()];
    let mut order = Vec::with_capacity(objects.len());
    for root in 0..objects.len() {
        // `(i, false)` enters object i; `(i, true)` places it once its dependencies are placed.
        let mut stack = vec![(root, false)];
        while let Some((i, ready)) = stack.pop() {
            if ready {
                order.push(objects[i]);
                continue;
            }
            if entered[i] {
                continue;
            }
            entered[i] = true;
            stack.push((i, true));
            for dependency in dependencies(objects[i].1) {
                if let Some(&j) = index.get(dependency.as_str()) {
                    if !entered[j] {
                        stack.push((j, false));
                    }
                }
            }
        }
    }
    order
}

/// What a fetch points its remote-tracking ref at: a branch's tip, or a pull request's head.
enum FetchTarget {
    Branch(String),
    PullRequest(u64),
}

fn fetch(
    repo: &str,
    input: FetchInput,
    transport: &mut Link<'_>,
    repo_root: &Path,
) -> Result<Response, Response> {
    let git_dir = local_git_dir(repo_root, &input.repo_path, &clone_recipe(&input))?;
    let store = ObjectStore::open(&git_dir).map_err(store_open_error_response)?;

    let (target, tip) = match input.number {
        Some(number) => {
            let reply = send(transport, "GET", &github::get_pr_path(repo, number), None)?;
            if reply.status != 200 {
                return Err(refusal(&reply));
            }
            let pr = github::parse_pull_request(&reply.body).map_err(response_invalid)?;
            if pr.head_sha.len() != 40 || !pr.head_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(response_invalid(format!(
                    "GitHub's pull request #{number} has no head sha"
                )));
            }
            (FetchTarget::PullRequest(number), pr.head_sha)
        }
        None => {
            let branch = match input.branch {
                Some(branch) => branch,
                None => default_branch_name(transport, repo)?,
            };
            let (tip, reply) = read_branch_reply(transport, repo, &branch)?;
            let Some(tip) = tip else {
                return Err(with_record(
                    failure(
                        kind::NOT_FOUND,
                        format!("{} has no branch '{branch}'", repo),
                        Map::new(),
                    ),
                    &reply,
                ));
            };
            (FetchTarget::Branch(branch), tip)
        }
    };

    let mut fetched = Fetched {
        repo,
        git_dir: &git_dir,
        store,
        seen: HashSet::new(),
        contents: Vec::new(),
        commits: Vec::new(),
        grafts: Vec::new(),
    };
    let trees = fetched.commits_from(&tip, input.depth, transport)?;
    fetched.contents_of(trees, transport)?;

    // Everything is verified. The shallow clone's new edge is recorded after the trees and blobs
    // and before the first commit, so no written commit ever lacks its `shallow` line.
    let objects = fetched.contents.len() + fetched.commits.len();
    let order = fetched.write_order();
    let first_commit = order
        .iter()
        .position(|(object_kind, _, _)| *object_kind == ObjectKind::Commit)
        .unwrap_or(order.len());
    let (contents, commits) = order.split_at(first_commit);
    let write_all = |objects: &[(ObjectKind, &str, &[u8])]| -> Result<(), Response> {
        for &(object_kind, sha, content) in objects {
            write::write_loose(&git_dir, object_kind, sha, content).map_err(|e| {
                failure(
                    kind::REPO_UNWRITABLE,
                    format!(
                        "could not write {} {sha} into {}: {e}",
                        object_kind.as_str(),
                        git_dir.display()
                    ),
                    Map::new(),
                )
            })?;
        }
        Ok(())
    };

    write_all(contents)?;
    write::add_shallow(&git_dir, &fetched.grafts).map_err(|e| {
        failure(
            kind::REPO_UNWRITABLE,
            format!(
                "could not record the fetched history's shallow edge in {}: {e}",
                git_dir.join("shallow").display()
            ),
            Map::new(),
        )
    })?;
    write_all(commits)?;

    let (remote_ref, resource_id) = match &target {
        FetchTarget::Branch(branch) => (
            format!("refs/remotes/{}/{branch}", input.remote),
            format!("github:{repo}:branch:{branch}"),
        ),
        FetchTarget::PullRequest(number) => (
            format!("refs/remotes/{}/pull/{number}/head", input.remote),
            format!("github:{repo}:pull:{number}"),
        ),
    };
    let previous = write::read_ref(&git_dir, &remote_ref);
    if previous.as_deref() != Some(tip.as_str()) {
        write::write_ref(&git_dir, &remote_ref, &tip).map_err(|e| {
            failure(
                kind::REPO_UNWRITABLE,
                format!(
                    "could not update {remote_ref} in {}: {e}",
                    git_dir.display()
                ),
                Map::new(),
            )
        })?;
    }

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    match &target {
        FetchTarget::Branch(branch) => data.insert("branch".to_string(), json!(branch)),
        FetchTarget::PullRequest(number) => data.insert("number".to_string(), json!(number)),
    };
    data.insert("remote_ref".to_string(), json!(remote_ref));
    data.insert("head_sha".to_string(), json!(tip));
    data.insert("previous_sha".to_string(), json!(previous));
    data.insert("objects_written".to_string(), json!(objects));
    Ok(Response {
        status: OpStatus::Passed,
        summary: if previous.as_deref() == Some(tip.as_str()) {
            format!("{remote_ref} is already at {}", short(&tip))
        } else {
            format!(
                "fetched {objects} object(s); {remote_ref} is now at {}",
                short(&tip)
            )
        },
        data: Value::Object(data).to_string(),
        metadata: read_metadata(resource_id),
    })
}

/// What a fetch's `repo_unreadable` for a folder with no repository adds: the recipe that makes
/// one, since this tool has no clone op and never creates a repository.
fn clone_recipe(input: &FetchInput) -> String {
    let branch = input.branch.as_deref().unwrap_or("<branch>");
    let dir = &input.repo_path;
    format!(
        "; this tool has no clone op and never creates a repository. To clone, run \
         `git init -q -b {branch} {dir}`, then fetch with repo_path: {dir:?} (and depth for a \
         shallow copy), then `git -C {dir} checkout -q -B {branch} refs/remotes/{}/{branch}`",
        input.remote
    )
}

/// The repo's default branch, from `GET /repos/{repo}`, checked to be a usable ref name.
fn default_branch_name(transport: &mut Link<'_>, repo: &str) -> Result<String, Response> {
    let reply = send(transport, "GET", &github::get_repo_path(repo), None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    let branch = github::default_branch(&reply.body).map_err(response_invalid)?;
    if !input::is_valid_ref_name(&branch) {
        return Err(response_invalid(format!(
            "GitHub's default branch {branch:?} is not a valid ref name"
        )));
    }
    Ok(branch)
}

// ── branch_view ───────────────────────────────────────────────────────────────

/// `branch_view`: whether a branch exists and its tip, from one exact ref read (and the repo
/// read first when no branch is named). A missing branch is a result, not a failure.
fn branch_view(
    repo: &str,
    input: BranchViewInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    let branch = match input.branch {
        Some(branch) => branch,
        None => default_branch_name(transport, repo)?,
    };
    let head_sha = read_branch(transport, repo, &branch)?;
    let summary = match &head_sha {
        Some(sha) => format!("{repo}:{branch} is at {}", short(sha)),
        None => format!("{repo} has no branch '{branch}'"),
    };
    let data = json!({
        "ok": true,
        "branch": branch,
        "exists": head_sha.is_some(),
        "head_sha": head_sha,
    });
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: data.to_string(),
        metadata: read_metadata(format!("github:{repo}:branch:{branch}")),
    })
}

fn response_invalid(message: String) -> Response {
    failure(kind::RESPONSE_INVALID, message, Map::new())
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

// ── pull requests ────────────────────────────────────────────────────────────

/// The text of a pull request body, and the `body_file` path it was read from (`None` for an
/// inline `body`). A file is read here, so before the op's first request.
fn resolve_body(
    source: Option<BodySource>,
    repo_root: &Path,
) -> Result<(Option<String>, Option<String>), Response> {
    match source {
        None => Ok((None, None)),
        Some(BodySource::Inline(text)) => Ok((Some(text), None)),
        Some(BodySource::File(path)) => {
            let text = read_body_file(repo_root, &path)?;
            Ok((Some(text), Some(path)))
        }
    }
}

/// The bytes of `path` (relative to `repo_root`, already shape-checked by
/// [`input::check_body_file_path`]) as text, or an `invalid_input` failure naming the path when
/// it is missing, not a regular file, over [`MAX_BODY_FILE_BYTES`], empty, or not UTF-8. The
/// size comes from metadata, before anything is read.
fn read_body_file(repo_root: &Path, path: &str) -> Result<String, Response> {
    let refuse = |message: String| failure(kind::INVALID_INPUT, message, Map::new());
    let over_limit = |size: u64| {
        refuse(format!(
            "body_file {path:?} is {size} bytes, over the 1 MiB limit ({MAX_BODY_FILE_BYTES} \
             bytes) for a PR body file"
        ))
    };
    let full = repo_root.join(path);
    let metadata = fs::metadata(&full).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            refuse(format!(
                "body_file {path:?} does not exist in the work folder"
            ))
        } else {
            refuse(format!("body_file {path:?} cannot be read: {e}"))
        }
    })?;
    if !metadata.is_file() {
        return Err(refuse(format!("body_file {path:?} is not a regular file")));
    }
    if metadata.len() > MAX_BODY_FILE_BYTES {
        return Err(over_limit(metadata.len()));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    fs::File::open(&full)
        .and_then(|file| file.take(MAX_BODY_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| refuse(format!("body_file {path:?} cannot be read: {e}")))?;
    if bytes.len() as u64 > MAX_BODY_FILE_BYTES {
        return Err(over_limit(bytes.len() as u64));
    }
    if bytes.is_empty() {
        return Err(refuse(format!("body_file {path:?} is empty")));
    }
    String::from_utf8(bytes).map_err(|e| {
        refuse(format!(
            "body_file {path:?} is not valid UTF-8: the first invalid byte sequence starts at \
             byte offset {}",
            e.utf8_error().valid_up_to()
        ))
    })
}

/// The first byte offset at which `sent` and `stored` differ, or the shorter length when one
/// is a prefix of the other.
fn first_difference(sent: &[u8], stored: &[u8]) -> usize {
    sent.iter()
        .zip(stored)
        .position(|(a, b)| a != b)
        .unwrap_or(sent.len().min(stored.len()))
}

/// How every `head_moved` refusal tells the caller to recover.
const HEAD_MOVED_FIX: &str = "read the current head with pr_view and pass it as expected_head_sha";

/// `Ok` when the body GitHub stored (`pr.body`, `null` read as `""`) is byte for byte the body
/// sent from `body_file`; otherwise a `body_mismatch` failure. The PR exists either way.
fn verify_body(pr: &github::PullRequest, sent: &str, body_file: &str) -> Result<(), Response> {
    if pr.body == sent {
        return Ok(());
    }
    let at = first_difference(sent.as_bytes(), pr.body.as_bytes());
    let mut extra = Map::new();
    extra.insert("number".to_string(), json!(pr.number));
    extra.insert("url".to_string(), json!(pr.url));
    extra.insert("body_file".to_string(), json!(body_file));
    extra.insert("sent_bytes".to_string(), json!(sent.len()));
    extra.insert("stored_bytes".to_string(), json!(pr.body.len()));
    extra.insert("first_difference".to_string(), json!(at));
    Err(failure(
        kind::BODY_MISMATCH,
        format!(
            "PR #{} exists at {}, but the body GitHub stored is not the body sent from body_file \
             {body_file:?}: sent {} bytes, stored {} bytes, first difference at byte {at}; \
             retry with pr_edit {{number: {}, body_file: {body_file:?}}}, and do not merge the \
             pull request until a retry returns body_verified: true",
            pr.number,
            pr.url,
            sent.len(),
            pr.body.len(),
            pr.number
        ),
        extra,
    ))
}

/// Add the verified `body_file` keys to a success `data`.
fn insert_body_file_keys(data: &mut Map<String, Value>, body_file: &str, sent: &str) {
    data.insert("body_file".to_string(), json!(body_file));
    data.insert("body_bytes".to_string(), json!(sent.len()));
    data.insert("body_verified".to_string(), json!(true));
}

/// The summary fragment for a verified `body_file` body.
fn body_file_summary(body_file: &str, sent: &str) -> String {
    format!("body from {body_file} ({} bytes, verified)", sent.len())
}

fn pr_create(
    config: &Config,
    repo: &str,
    input: PrCreateInput,
    transport: &mut Link<'_>,
    repo_root: &Path,
) -> Result<Response, Response> {
    if let Some((owner, _)) = input.head.split_once(':') {
        if owner != repo_owner(repo) {
            return Err(failure(
                kind::REPO_NOT_ALLOWED,
                format!(
                    "head '{}' names a fork outside the pinned repo {}; this tool's entry may \
                     only touch {}",
                    input.head, repo, repo
                ),
                Map::new(),
            ));
        }
    }

    open_pr(config, repo, None, input, transport, repo_root)
}

/// The `POST` of `pr_create`, its `head` already checked. `from` is the pinned repo when `repo`
/// is the upstream: the pull request GitHub opened must then have its head in `from`, and is
/// reported as `head_mismatch` when it does not.
fn open_pr(
    config: &Config,
    repo: &str,
    from: Option<&str>,
    input: PrCreateInput,
    transport: &mut Link<'_>,
    repo_root: &Path,
) -> Result<Response, Response> {
    let (text, body_file) = resolve_body(input.body, repo_root)?;
    let body = crate::footer::apply(text.as_deref(), config.pr_footer.as_deref());

    let mut request_body = github::create_pr_body(
        &input.title,
        body.as_deref(),
        &input.head,
        &input.base,
        input.draft,
    );
    // Between two repos of one owner, `owner:branch` does not say which repo the branch is in,
    // and GitHub takes the base repo's.
    if let Some(from) = from {
        if same_owner(from, repo) {
            github::set_head_repo(&mut request_body, from);
        }
    }
    let reply = send(
        transport,
        "POST",
        &github::create_pr_path(repo),
        Some(&request_body),
    )?;
    let (status, response) = (reply.status, &reply.body);
    if status != 201 {
        return Err(refusal(&reply));
    }
    let pr = github::parse_pull_request(response)
        .map_err(|e| failure(kind::RESPONSE_INVALID, e, Map::new()))?;
    if let Some(from) = from {
        if !is_ours(pr.head_repo.as_deref(), from) {
            return Err(head_mismatch(&pr, repo, from));
        }
    }

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("number".to_string(), json!(pr.number));
    data.insert("url".to_string(), json!(pr.url));
    data.insert("head_sha".to_string(), json!(pr.head_sha));
    let mut summary = format!("opened PR #{} on {}", pr.number, repo);
    if let (Some(path), Some(sent)) = (body_file.as_deref(), body.as_deref()) {
        verify_body(&pr, sent, path)?;
        insert_body_file_keys(&mut data, path, sent);
        summary.push_str(&format!("; {}", body_file_summary(path, sent)));
    }
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "mutate".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{}:pr:{}", repo, pr.number),
            ),
        ],
    })
}

/// The failure for a pull request `pr_create` opened on the upstream whose head is not in the
/// pinned repo. It is left open: this tool closes nothing on the upstream.
fn head_mismatch(pr: &github::PullRequest, upstream: &str, pinned: &str) -> Response {
    let extra = Map::from_iter([
        ("number".to_string(), json!(pr.number)),
        ("url".to_string(), json!(pr.url)),
    ]);
    failure(
        kind::HEAD_MISMATCH,
        format!(
            "PR #{} exists at {}, but its head is not a branch of the pinned repo {pinned}; a \
             person has to close it, because this tool cannot close a pull request on the \
             upstream {upstream}",
            pr.number, pr.url
        ),
        extra,
    )
}

/// Change an open or closed PR's title, body or both with one `PATCH`. With `owned_by`, the
/// pull request is read first and must be ours.
fn pr_edit(
    config: &Config,
    repo: &str,
    owned_by: Option<&str>,
    input: PrEditInput,
    transport: &mut Link<'_>,
    repo_root: &Path,
) -> Result<Response, Response> {
    let (text, body_file) = resolve_body(input.body, repo_root)?;
    let body = text
        .as_deref()
        .and_then(|text| crate::footer::apply(Some(text), config.pr_footer.as_deref()));

    if let Some(pinned) = owned_by {
        let pr = read_pr(repo, input.number, transport)?;
        if !is_ours(pr.head_repo.as_deref(), pinned) {
            return Err(not_ours(&format!("PR #{}", input.number), repo, pinned));
        }
    }

    let request_body = github::edit_pr_body(input.title.as_deref(), body.as_deref());
    let reply = send(
        transport,
        "PATCH",
        &github::get_pr_path(repo, input.number),
        Some(&request_body),
    )?;
    let (status, response) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let pr = github::parse_pull_request(response)
        .map_err(|e| failure(kind::RESPONSE_INVALID, e, Map::new()))?;

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("number".to_string(), json!(pr.number));
    data.insert("url".to_string(), json!(pr.url));
    data.insert("head_sha".to_string(), json!(pr.head_sha));
    data.insert("state".to_string(), json!(pr.state));
    let mut changed = Vec::new();
    if input.title.is_some() {
        changed.push("title".to_string());
    }
    match (body_file.as_deref(), body.as_deref()) {
        (Some(path), Some(sent)) => {
            verify_body(&pr, sent, path)?;
            insert_body_file_keys(&mut data, path, sent);
            changed.push(body_file_summary(path, sent));
        }
        (None, Some(_)) => changed.push("body".to_string()),
        _ => {}
    }
    Ok(Response {
        status: OpStatus::Passed,
        summary: format!(
            "edited PR #{} on {}: {}",
            pr.number,
            repo,
            changed.join(", ")
        ),
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "mutate".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{}:pr:{}", repo, pr.number),
            ),
        ],
    })
}

/// The token permission the reviews request needs.
const REVIEWS_NEED: &str = "Pull requests: read";
/// The token permission the check-runs request needs.
const CHECKS_NEED: &str = "Checks: read";
/// The token permission the combined-status request needs.
const STATUSES_NEED: &str = "Commit statuses: read";
/// The token permission the conversation-comments request needs. GitHub also accepts Issues:
/// read for it; Pull requests: read is the one the recommended token already holds.
const COMMENTS_NEED: &str = "Pull requests: read";
/// The token permission the pull request commits request needs.
const COMMITS_NEED: &str = "Pull requests: read";

/// Items per page of every paged `pr_view` part, GitHub's maximum.
const PAGE_SIZE: usize = 100;
/// Most pages of conversation comments `pr_view` reads: 1,000 comments.
const MAX_COMMENT_PAGES: usize = 10;
/// Most pages of commits `pr_view` reads: GitHub lists at most 250 commits of a pull request.
const MAX_COMMIT_PAGES: usize = 3;

/// `pr_view`: the pull request, then its reviews, its head commit's check runs and combined
/// status, its conversation comments and its commits, in that order. Only the pull request is
/// essential; any other request that fails for any reason leaves its part out and adds an
/// entry to `missing` (see [`optional_get`] and [`optional_get_pages`]). `checks` is built
/// from two requests, so it is `null` only when both failed: a `checks` entry in `missing`
/// means the list holds only the part that was read. With `owned_by`, a pull request that is not
/// ours is refused after that first request.
fn pr_view(
    repo: &str,
    owned_by: Option<&str>,
    input: PrViewInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    let reply = send(
        transport,
        "GET",
        &github::get_pr_path(repo, input.number),
        None,
    )?;
    let (status, response) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let pr = github::parse_pull_request(response)
        .map_err(|e| failure(kind::RESPONSE_INVALID, e, Map::new()))?;
    if let Some(pinned) = owned_by {
        if !is_ours(pr.head_repo.as_deref(), pinned) {
            return Err(not_ours(&format!("PR #{}", input.number), repo, pinned));
        }
    }

    let mut missing = Vec::new();
    let reviews = optional_get(
        transport,
        &github::reviews_path(repo, input.number),
        "reviews",
        REVIEWS_NEED,
        &mut missing,
    )
    .map(|body| {
        let reviews: Vec<Value> = body
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|review| {
                json!({
                    "user": review.get("user").and_then(|u| u.get("login")).cloned().unwrap_or(Value::Null),
                    "state": review.get("state").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        Value::Array(reviews)
    })
    .unwrap_or(Value::Null);

    let check_runs = optional_get(
        transport,
        &github::check_runs_path(repo, &pr.head_sha),
        "checks",
        CHECKS_NEED,
        &mut missing,
    )
    .map(|body| {
        body.get("check_runs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|check| {
                json!({
                    "name": check.get("name").cloned().unwrap_or(Value::Null),
                    "kind": "check_run",
                    "status": check.get("status").cloned().unwrap_or(Value::Null),
                    "conclusion": check.get("conclusion").cloned().unwrap_or(Value::Null),
                })
            })
            .collect::<Vec<Value>>()
    });
    let statuses = optional_get(
        transport,
        &github::combined_status_path(repo, &pr.head_sha),
        "checks",
        STATUSES_NEED,
        &mut missing,
    )
    .map(|body| {
        body.get("statuses")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(status_check)
            .collect::<Vec<Value>>()
    });
    let checks = match (check_runs, statuses) {
        (None, None) => Value::Null,
        (runs, statuses) => Value::Array(
            runs.unwrap_or_default()
                .into_iter()
                .chain(statuses.unwrap_or_default())
                .collect(),
        ),
    };

    let comments = optional_get_pages(
        transport,
        |page| github::issue_comments_path(repo, input.number, PAGE_SIZE, page),
        MAX_COMMENT_PAGES,
        "comments",
        COMMENTS_NEED,
        &mut missing,
    )
    .map(|items| {
        let comments: Vec<Value> = items
            .iter()
            .map(|comment| {
                json!({
                    "user": comment.get("user").and_then(|u| u.get("login")).cloned().unwrap_or(Value::Null),
                    "body": comment.get("body").and_then(Value::as_str).unwrap_or_default(),
                    "created_at": comment.get("created_at").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        Value::Array(comments)
    })
    .unwrap_or(Value::Null);

    let unverified_commits = optional_get_pages(
        transport,
        |page| github::pr_commits_path(repo, input.number, PAGE_SIZE, page),
        MAX_COMMIT_PAGES,
        "unverified_commits",
        COMMITS_NEED,
        &mut missing,
    )
    .map(|commits| {
        let unverified = commits
            .iter()
            .filter(|commit| {
                commit.pointer("/commit/verification/verified") != Some(&Value::Bool(true))
            })
            .count();
        json!(unverified)
    })
    .unwrap_or(Value::Null);

    let merged = pr.merged_at.is_some();
    let mut summary = if merged {
        format!("PR #{} is merged", pr.number)
    } else {
        format!("PR #{} is {}", pr.number, pr.state)
    };
    if !missing.is_empty() {
        let parts: Vec<String> = missing.iter().map(missing_summary).collect();
        summary.push_str(&format!("; missing {}", parts.join(", ")));
    }

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("number".to_string(), json!(pr.number));
    data.insert("state".to_string(), json!(pr.state));
    data.insert("merged".to_string(), json!(merged));
    data.insert("merged_at".to_string(), json!(pr.merged_at));
    data.insert("title".to_string(), json!(pr.title));
    data.insert("body".to_string(), json!(pr.body));
    data.insert("url".to_string(), json!(pr.url));
    data.insert("head_ref".to_string(), json!(pr.head_ref));
    data.insert("base_ref".to_string(), json!(pr.base_ref));
    data.insert("draft".to_string(), json!(pr.draft));
    data.insert("mergeable".to_string(), json!(pr.mergeable));
    data.insert("mergeable_state".to_string(), json!(pr.mergeable_state));
    data.insert("head_sha".to_string(), json!(pr.head_sha));
    data.insert("checks".to_string(), checks);
    data.insert("reviews".to_string(), reviews);
    data.insert("comments".to_string(), comments);
    data.insert("unverified_commits".to_string(), unverified_commits);
    data.insert("missing".to_string(), Value::Array(missing));
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "read".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{}:pr:{}", repo, pr.number),
            ),
        ],
    })
}

/// One entry of a combined status's `statuses` as a `checks` entry: `name` is its `context`, a
/// `pending` state is `status: "pending"` with no conclusion, and any other state (`success`,
/// `failure`, `error`) is `status: "completed"` with that state as the conclusion. An absent
/// or non-string state leaves both `null`.
fn status_check(status: &Value) -> Value {
    let (state, conclusion) = match status.get("state").and_then(Value::as_str) {
        Some("pending") => (json!("pending"), Value::Null),
        Some(state) => (json!("completed"), json!(state)),
        None => (Value::Null, Value::Null),
    };
    json!({
        "name": status.get("context").cloned().unwrap_or(Value::Null),
        "kind": "status",
        "status": state,
        "conclusion": conclusion,
    })
}

/// One GET whose failure leaves `field` absent instead of failing the call. A 200 gives its
/// parsed body. Any other outcome gives `None` and pushes onto `missing` the entry
/// `{field, error_kind, message, http_status?, needs}`, whose kind, message and status are read
/// back out of the failure this request would have returned had it been essential: a
/// transport error, redirect or unparsable body from [`send`], else [`upstream_error`]. GitHub's
/// `errors` list stays rendered inside `message` and is not copied into the entry.
fn optional_get(
    transport: &mut Link<'_>,
    path: &str,
    field: &str,
    needs: &str,
    missing: &mut Vec<Value>,
) -> Option<Value> {
    let failed = match send(transport, "GET", path, None) {
        Ok(reply) if reply.status == 200 => return Some(reply.body),
        Ok(reply) => upstream_error(reply.status, &reply.body),
        Err(failed) => failed,
    };
    let failed: Value = serde_json::from_str(&failed.data).unwrap_or(Value::Null);
    let mut entry = Map::new();
    entry.insert("field".to_string(), json!(field));
    for key in ["error_kind", "message", "http_status"] {
        if let Some(value) = failed.get(key) {
            entry.insert(key.to_string(), value.clone());
        }
    }
    entry.insert("needs".to_string(), json!(needs));
    missing.push(Value::Object(entry));
    None
}

/// [`optional_get`] over the pages `path_for(1)`, `path_for(2)`, … of a list of
/// [`PAGE_SIZE`] items a page. The next page is read only while the last one was full, and
/// never past `max_pages`. A 200 whose body is not an array is an empty page and ends the
/// list. Any failed page makes the whole part `None`, with the one `missing` entry
/// [`optional_get`] built for that page; the pages already read are dropped.
fn optional_get_pages(
    transport: &mut Link<'_>,
    path_for: impl Fn(usize) -> String,
    max_pages: usize,
    field: &str,
    needs: &str,
    missing: &mut Vec<Value>,
) -> Option<Vec<Value>> {
    let mut items = Vec::new();
    for page in 1..=max_pages {
        let body = optional_get(transport, &path_for(page), field, needs, missing)?;
        let page_items = match body {
            Value::Array(page_items) => page_items,
            _ => Vec::new(),
        };
        let full = page_items.len() == PAGE_SIZE;
        items.extend(page_items);
        if !full {
            break;
        }
    }
    Some(items)
}

/// A `missing` entry as the summary names it: `<field> (HTTP <status>, needs <needs>)`, or
/// `<field> (<error_kind>, needs <needs>)` when the failure carried no HTTP status.
fn missing_summary(entry: &Value) -> String {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default();
    let cause = match entry.get("http_status").and_then(Value::as_u64) {
        Some(status) => format!("HTTP {status}"),
        None => text("error_kind").to_string(),
    };
    format!("{} ({cause}, needs {})", text("field"), text("needs"))
}

/// `pr_list`: one GET, however many pull requests it returns. Each item's `merged` is whether
/// it carries a `merged_at`, the same rule `pr_view` uses; GitHub's list has no `merged` field.
fn pr_list(repo: &str, input: PrListInput, transport: &mut Link<'_>) -> Result<Response, Response> {
    let path = github::list_prs_path(
        repo,
        input.state.as_deref(),
        input.head.as_deref(),
        input.base.as_deref(),
    );
    let reply = send(transport, "GET", &path, None)?;
    let (status, response) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let prs: Vec<Value> = response
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| github::parse_pull_request(item).ok())
        .map(|pr| pr_list_item(&pr))
        .collect();

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("prs".to_string(), json!(prs));
    Ok(Response {
        status: OpStatus::Passed,
        summary: format!("{} pull request(s) on {}", prs.len(), repo),
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "read".to_string()),
            ("resource_id".to_string(), format!("github:{}:pulls", repo)),
        ],
    })
}

/// One entry of `pr_list`'s `prs`.
fn pr_list_item(pr: &github::PullRequest) -> Value {
    json!({
        "number": pr.number,
        "state": pr.state,
        "title": pr.title,
        "head_ref": pr.head_ref,
        "base_ref": pr.base_ref,
        "head_sha": pr.head_sha,
        "merged": pr.merged_at.is_some(),
        "merged_at": pr.merged_at,
        "url": pr.url,
    })
}

/// Most pages of the upstream's pull requests `pr_list` reads: 1,000 pull requests.
const MAX_UPSTREAM_PR_PAGES: usize = 10;

/// `pr_list` on the upstream: our pull requests, out of the upstream's read page by page.
/// Every item's head repo is checked, whatever GitHub filtered by. Between two repos of one
/// owner its `head` filter matches the upstream's own branch and never the pinned repo's, so
/// there the branch is matched here instead. `complete` is whether the last page read was short.
fn upstream_pr_list(
    upstream: &str,
    pinned: &str,
    input: PrListInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    let (head_filter, branch) = match input.head.as_deref() {
        Some(head) if same_owner(pinned, upstream) => {
            (None, head.split_once(':').map(|(_, branch)| branch))
        }
        head => (head, None),
    };
    let mut prs = Vec::new();
    let mut complete = false;
    for page in 1..=MAX_UPSTREAM_PR_PAGES {
        let path = github::list_prs_page_path(
            upstream,
            input.state.as_deref(),
            head_filter,
            input.base.as_deref(),
            PAGE_SIZE,
            page,
        );
        let reply = send(transport, "GET", &path, None)?;
        if reply.status != 200 {
            return Err(refusal(&reply));
        }
        let items = reply.body.as_array().ok_or_else(|| {
            response_invalid("GitHub's pull request list is not an array".to_string())
        })?;
        prs.extend(
            items
                .iter()
                .filter_map(|item| github::parse_pull_request(item).ok())
                .filter(|pr| is_ours(pr.head_repo.as_deref(), pinned))
                .filter(|pr| branch.is_none_or(|branch| pr.head_ref == branch))
                .map(|pr| pr_list_item(&pr)),
        );
        if items.len() < PAGE_SIZE {
            complete = true;
            break;
        }
    }

    let mut summary = format!("{} pull request(s) on {upstream} from {pinned}", prs.len());
    if !complete {
        summary.push_str(&format!(
            "; this list is incomplete: only {MAX_UPSTREAM_PR_PAGES} pages of {PAGE_SIZE} were \
             read"
        ));
    }
    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("prs".to_string(), json!(prs));
    data.insert("complete".to_string(), json!(complete));
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: read_metadata(format!("github:{upstream}:pulls")),
    })
}

fn pr_merge(
    config: &Config,
    repo: &str,
    input: PrMergeInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    if !config.allow_merge {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            "this tool's config: does not set allow_merge: true".to_string(),
            Map::new(),
        ));
    }
    let method = match &input.method {
        None => config.merge_methods.first().copied().ok_or_else(|| {
            failure(
                kind::OPERATION_NOT_ALLOWED,
                "this tool's config: lists no merge_methods".to_string(),
                Map::new(),
            )
        })?,
        Some(name) => MergeMethod::parse(name).ok_or_else(|| {
            failure(
                kind::INVALID_INPUT,
                format!("\"method\" must be one of merge, squash, rebase, got {name:?}"),
                Map::new(),
            )
        })?,
    };
    if !config.merge_methods.contains(&method) {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            format!(
                "'{}' is not in this tool's config: merge_methods",
                method.as_str()
            ),
            Map::new(),
        ));
    }

    let reply = send(
        transport,
        "GET",
        &github::get_pr_path(repo, input.number),
        None,
    )?;
    let (status, pr_body) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let pr = github::parse_pull_request(pr_body)
        .map_err(|e| failure(kind::RESPONSE_INVALID, e, Map::new()))?;

    if let Some(identity) = &config.commit_identity {
        if method != MergeMethod::Rebase {
            return merge_as_identity(config, repo, identity, method, &input, &pr, transport);
        }
    }

    let composed = trailer::compose(
        method,
        &pr.title,
        &pr.body,
        input.message.as_deref(),
        config.merge_trailer.as_deref(),
    );

    let merge_body = github::merge_pr_body(
        method.as_str(),
        &input.expected_head_sha,
        None,
        composed.commit_message.as_deref(),
    );
    let reply = send(
        transport,
        "PUT",
        &github::merge_pr_path(repo, input.number),
        Some(&merge_body),
    )?;
    let (status, response) = (reply.status, &reply.body);
    if status == 409 {
        return Err(with_record(
            failure(
                kind::HEAD_MOVED,
                format!("the pull request's head moved since it was read; {HEAD_MOVED_FIX}"),
                Map::new(),
            ),
            &reply,
        ));
    }
    if status == 405 {
        return Err(with_record(
            failure(
                kind::NOT_MERGEABLE,
                "GitHub reports this pull request is not mergeable".to_string(),
                Map::new(),
            ),
            &reply,
        ));
    }
    if status != 200 {
        return Err(refusal(&reply));
    }

    let merged = response
        .get("merged")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let merge_sha = response
        .get("sha")
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("merged".to_string(), json!(merged));
    data.insert("merge_sha".to_string(), json!(merge_sha));
    data.insert("trailer".to_string(), json!(composed.trailer));
    if config.commit_identity.is_some() {
        // Only a rebase reaches GitHub's merge endpoint with an identity configured, and the
        // identity never applies to it.
        data.insert("identity".to_string(), Value::Null);
    }
    Ok(Response {
        status: OpStatus::Passed,
        summary: format!(
            "merged PR #{} on {} via {}",
            pr.number,
            repo,
            method.as_str()
        ),
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "mutate".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{}:pr:{}", repo, pr.number),
            ),
        ],
    })
}

/// Appended to a refused base-branch update on the identity path, whose usual cause is branch
/// protection that only GitHub's own merge satisfies.
const PROTECTED_BASE_HINT: &str = "; a protected base branch refuses a commit this tool builds \
     itself — unset commit_identity to let GitHub merge as the token owner";

/// A `merge` or `squash` with `config.commit_identity` set: build the commit through the Git
/// Data API from GitHub's own test merge, authored and committed as `identity`, then
/// fast-forward the base branch to it. A squash first force-moves the PR's head branch to the
/// squashed commit, so the head stays reachable from the base and GitHub records the PR as
/// merged rather than closed.
///
/// Every check on the PR runs before the first request after the PR read, and no ref is
/// written until the commit exists.
fn merge_as_identity(
    config: &Config,
    repo: &str,
    identity: &CommitIdentity,
    method: MergeMethod,
    input: &PrMergeInput,
    pr: &github::PullRequest,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    let number = pr.number;
    if pr.state != "open" {
        return Err(failure(
            kind::NOT_MERGEABLE,
            format!(
                "PR #{number} is {}, not open; only an open PR can be merged",
                pr.state
            ),
            Map::new(),
        ));
    }
    if pr.head_repo.as_deref() != Some(repo) {
        return Err(failure(
            kind::REPO_NOT_ALLOWED,
            format!(
                "PR #{number}'s head branch is in {}, not the pinned repo {}; a commit this tool \
                 builds can only merge a head branch in the pinned repo",
                pr.head_repo.as_deref().unwrap_or("an unknown repository"),
                repo
            ),
            Map::new(),
        ));
    }
    if pr.head_sha != input.expected_head_sha {
        return Err(failure(
            kind::HEAD_MOVED,
            format!(
                "PR #{number}'s head is {}, not the expected {}; the pull request's head moved \
                 since it was read; {HEAD_MOVED_FIX}",
                pr.head_sha, input.expected_head_sha
            ),
            Map::new(),
        ));
    }
    match pr.mergeable {
        None => {
            return Err(failure(
                kind::NOT_MERGEABLE,
                format!(
                    "GitHub is still computing whether PR #{number} is mergeable; run pr_merge \
                     again in a few seconds"
                ),
                Map::new(),
            ))
        }
        Some(false) => {
            return Err(failure(
                kind::NOT_MERGEABLE,
                format!("GitHub reports PR #{number} is not mergeable"),
                Map::new(),
            ))
        }
        Some(true) => {}
    }
    let Some(test_merge) = pr.merge_commit_sha.as_deref() else {
        return Err(response_invalid(format!(
            "GitHub's response for PR #{number} has no merge_commit_sha to build the merge from"
        )));
    };
    if method == MergeMethod::Squash {
        match pr.default_branch.as_deref() {
            Some(default) if default == pr.head_ref => {
                return Err(failure(
                    kind::OPERATION_NOT_ALLOWED,
                    format!(
                        "a squash with commit_identity rewrites the head branch, and PR \
                         #{number}'s head '{}' is the default branch",
                        pr.head_ref
                    ),
                    Map::new(),
                ))
            }
            Some(_) => {}
            None => {
                return Err(response_invalid(format!(
                    "GitHub's response for PR #{number} has no base.repo.default_branch, so a \
                     squash cannot tell whether rewriting its head branch is safe"
                )))
            }
        }
    }

    let reply = send(
        transport,
        "GET",
        &github::get_commit_path(repo, test_merge),
        None,
    )?;
    let (status, commit_body) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let merged = github::parse_git_commit(commit_body).map_err(response_invalid)?;
    let [base_tip, merged_head] = merged.parents.as_slice() else {
        return Err(stale_test_merge(number));
    };
    if *merged_head != pr.head_sha {
        return Err(stale_test_merge(number));
    }

    let message = trailer::built_message(
        method,
        trailer::PrText {
            number,
            owner: repo_owner(repo),
            head_ref: &pr.head_ref,
            title: &pr.title,
            body: &pr.body,
        },
        input.message.as_deref(),
        config.merge_trailer.as_deref(),
    );
    let parents: Vec<&str> = match method {
        MergeMethod::Squash => vec![base_tip],
        _ => vec![base_tip, &pr.head_sha],
    };
    let commit_request =
        github::create_built_commit_body(&message, &merged.tree, &parents, identity);
    let reply = send(
        transport,
        "POST",
        &github::create_commit_path(repo),
        Some(&commit_request),
    )?;
    let (status, created) = (reply.status, &reply.body);
    if status != 201 {
        return Err(refusal(&reply));
    }
    let built = github::created_sha(created).map_err(response_invalid)?;

    if method == MergeMethod::Squash {
        move_head_to_squash(repo, pr, &built, transport)?;
        fast_forward_base(repo, pr, method, &built, transport)
            .map_err(|response| with_data(response, "head_sha", json!(built)))?;
    } else {
        fast_forward_base(repo, pr, method, &built, transport)?;
    }

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("merged".to_string(), json!(true));
    data.insert("merge_sha".to_string(), json!(built));
    data.insert("trailer".to_string(), json!(config.merge_trailer));
    data.insert(
        "identity".to_string(),
        json!({ "name": identity.name, "email": identity.email }),
    );
    Ok(Response {
        status: OpStatus::Passed,
        summary: format!(
            "merged PR #{number} on {} via {} as {} <{}>",
            repo,
            method.as_str(),
            identity.name,
            identity.email
        ),
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "mutate".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{}:pr:{number}", repo),
            ),
        ],
    })
}

fn stale_test_merge(number: u64) -> Response {
    failure(
        kind::CONFLICT,
        format!(
            "GitHub's test merge for PR #{number} is out of date (it does not merge the PR's \
             current head into its base); run pr_merge again"
        ),
        Map::new(),
    )
}

/// Point the PR's head branch at the squashed commit, after checking it still holds the head
/// that was squashed.
fn move_head_to_squash(
    repo: &str,
    pr: &github::PullRequest,
    squashed: &str,
    transport: &mut Link<'_>,
) -> Result<(), Response> {
    let ref_path = github::get_ref_path(repo, &pr.head_ref);
    let reply = send(transport, "GET", &ref_path, None)?;
    let (status, body) = (reply.status, &reply.body);
    if status != 200 {
        return Err(refusal(&reply));
    }
    let current = github::ref_sha(body).map_err(response_invalid)?;
    if current != pr.head_sha {
        return Err(failure(
            kind::HEAD_MOVED,
            format!(
                "the head branch '{}' is at {current}, not PR #{}'s head {}; the pull \
                 request's head moved since it was read; {HEAD_MOVED_FIX}",
                pr.head_ref, pr.number, pr.head_sha
            ),
            Map::new(),
        ));
    }
    let reply = send(
        transport,
        "PATCH",
        &github::update_ref_path(repo, &pr.head_ref),
        Some(&github::update_ref_body(squashed, true)),
    )?;
    if !(200..300).contains(&reply.status) {
        return Err(refusal(&reply));
    }
    Ok(())
}

/// Fast-forward the base branch to the built commit.
fn fast_forward_base(
    repo: &str,
    pr: &github::PullRequest,
    method: MergeMethod,
    built: &str,
    transport: &mut Link<'_>,
) -> Result<(), Response> {
    let reply = send(
        transport,
        "PATCH",
        &github::update_ref_path(repo, &pr.base_ref),
        Some(&github::update_ref_body(built, false)),
    )?;
    let (status, body) = (reply.status, &reply.body);
    if (200..300).contains(&status) {
        return Ok(());
    }
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if status == 422 && message.to_ascii_lowercase().contains("fast forward") {
        let moved = format!(
            "the base branch '{}' moved since GitHub computed the merge for PR #{}, and nothing \
             was merged",
            pr.base_ref, pr.number
        );
        let message = match method {
            MergeMethod::Squash => format!(
                "{moved}; the PR's head branch '{}' now holds the squashed commit {built}, with \
                 the same change — run pr_merge again with expected_head_sha {built}",
                pr.head_ref
            ),
            _ => format!("{moved}; run pr_merge again"),
        };
        return Err(with_record(
            failure(kind::CONFLICT, message, Map::new()),
            &reply,
        ));
    }
    Err(refusal_with_hint(&reply, PROTECTED_BASE_HINT))
}

// ── GitHub Actions ───────────────────────────────────────────────────────────

/// Whether a run, job or step ended `failure`, `timed_out` or `cancelled`.
fn ended_badly(item: &Value) -> bool {
    matches!(
        item.get("conclusion").and_then(Value::as_str),
        Some("failure" | "timed_out" | "cancelled")
    )
}

/// `item[key]`, or `null` when absent.
fn field(item: &Value, key: &str) -> Value {
    item.get(key).cloned().unwrap_or(Value::Null)
}

fn read_metadata(resource_id: String) -> Vec<(String, String)> {
    vec![
        ("state_effect".to_string(), "read".to_string()),
        ("resource_id".to_string(), resource_id),
    ]
}

/// `run_list`: one GET of the workflow runs for a commit, newest first. With `owned_by`, only
/// our runs are listed and counted, and `complete` says whether GitHub's reply held every run.
fn run_list(
    repo: &str,
    owned_by: Option<&str>,
    input: RunListInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    let path = github::list_runs_path(repo, &input.head_sha);
    let reply = send(transport, "GET", &path, None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    let items = reply
        .body
        .get("workflow_runs")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            response_invalid("GitHub's workflow run list has no workflow_runs array".to_string())
        })?;
    let runs: Vec<Value> = items
        .iter()
        .filter(|run| owned_by.is_none_or(|pinned| is_ours(github::run_head_repo(run), pinned)))
        .map(|run| {
            json!({
                "id": field(run, "id"),
                "name": field(run, "name"),
                "workflow_id": field(run, "workflow_id"),
                "event": field(run, "event"),
                "status": field(run, "status"),
                "conclusion": field(run, "conclusion"),
                "head_sha": field(run, "head_sha"),
                "head_branch": field(run, "head_branch"),
                "run_attempt": field(run, "run_attempt"),
                "url": field(run, "html_url"),
                "created_at": field(run, "created_at"),
                "updated_at": field(run, "updated_at"),
            })
        })
        .collect();
    let github_total = reply.body.get("total_count").and_then(Value::as_u64);
    // Our own count on the upstream: GitHub's counts other repositories' runs too.
    let total_count = match owned_by {
        Some(_) => runs.len() as u64,
        None => github_total.unwrap_or(runs.len() as u64),
    };
    let complete = owned_by.map(|_| github_total.is_none_or(|total| total <= items.len() as u64));

    let unfinished = runs
        .iter()
        .filter(|run| run["status"] != json!("completed"))
        .count();
    let failed = runs.iter().filter(|run| ended_badly(run)).count();
    let mut summary = format!(
        "{} workflow run(s) for commit {} on {repo}: {unfinished} not completed, {failed} failed, \
         cancelled or timed out",
        runs.len(),
        short(&input.head_sha)
    );
    if total_count > runs.len() as u64 {
        summary.push_str(&format!(
            " ({total_count} in all; the newest 100 are listed)"
        ));
    }
    if let Some(complete) = complete {
        summary.push_str(&format!(
            "; {} run(s) of other repositories left out",
            items.len() - runs.len()
        ));
        if !complete {
            summary.push_str(
                "; this list is incomplete: GitHub holds more runs for this commit than it sent",
            );
        }
    }

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("head_sha".to_string(), json!(input.head_sha));
    data.insert("runs".to_string(), json!(runs));
    data.insert("total_count".to_string(), json!(total_count));
    if let Some(complete) = complete {
        data.insert("complete".to_string(), json!(complete));
    }
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: read_metadata(format!("github:{repo}:actions")),
    })
}

/// `run_jobs`: one GET of the jobs of a run's latest attempt.
fn run_jobs(
    repo: &str,
    input: RunJobsInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    let path = github::run_jobs_path(repo, input.run_id);
    let reply = send(transport, "GET", &path, None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    let items = reply
        .body
        .get("jobs")
        .and_then(Value::as_array)
        .ok_or_else(|| response_invalid("GitHub's job list has no jobs array".to_string()))?;
    let jobs: Vec<Value> = items
        .iter()
        .map(|job| {
            let failed_steps: Vec<Value> = job
                .get("steps")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter(|step| ended_badly(step))
                .map(|step| {
                    json!({
                        "number": field(step, "number"),
                        "name": field(step, "name"),
                        "conclusion": field(step, "conclusion"),
                    })
                })
                .collect();
            json!({
                "id": field(job, "id"),
                "name": field(job, "name"),
                "status": field(job, "status"),
                "conclusion": field(job, "conclusion"),
                "started_at": field(job, "started_at"),
                "completed_at": field(job, "completed_at"),
                "url": field(job, "html_url"),
                "failed_steps": failed_steps,
            })
        })
        .collect();
    let total_count = reply
        .body
        .get("total_count")
        .and_then(Value::as_u64)
        .unwrap_or(jobs.len() as u64);

    let failed: Vec<String> = jobs
        .iter()
        .filter(|job| ended_badly(job))
        .map(|job| match (job["name"].as_str(), &job["id"]) {
            (Some(name), id) => format!("{name} ({id})"),
            (None, id) => id.to_string(),
        })
        .collect();
    let mut summary = format!("{} job(s) in run {} on {repo}", jobs.len(), input.run_id);
    if total_count > jobs.len() as u64 {
        summary.push_str(&format!(" ({total_count} in all)"));
    }
    if failed.is_empty() {
        summary.push_str("; none failed");
    } else {
        summary.push_str(&format!(
            "; failed, cancelled or timed out: {}",
            failed.join(", ")
        ));
    }

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("run_id".to_string(), json!(input.run_id));
    data.insert("jobs".to_string(), json!(jobs));
    data.insert("total_count".to_string(), json!(total_count));
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: read_metadata(format!("github:{repo}:actions:run:{}", input.run_id)),
    })
}

/// Where GitHub redirected a job-log request, once this tool has agreed to follow it.
struct LogTarget<'a> {
    /// The `Location` exactly as GitHub sent it: what is downloaded, and never returned.
    url: &'a str,
    /// `scheme://host`, plus the port when it is not the scheme's default. The only part of
    /// the URL a result may hold.
    origin: String,
}

/// The `Location` of a job-log redirect as a [`LogTarget`], or the `response_invalid` failure
/// for one this tool does not follow. A failure names at most the scheme and host: the path
/// and query are GitHub's signature for one blob.
fn log_target(location: Option<&str>, status: u16) -> Result<LogTarget<'_>, Response> {
    let refuse = |why: String| {
        Err(response_invalid(format!(
            "GitHub answered the job log request with HTTP {status} and {why}; tool-github \
             follows only an absolute https:// Location (or http:// to loopback) with no \
             userinfo"
        )))
    };
    let Some(url) = location else {
        return refuse("no Location header".to_string());
    };
    if url
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return refuse("a Location holding whitespace or a control character".to_string());
    }
    let scheme = match url.find(':') {
        Some(at)
            if at > 0
                && url[..at].starts_with(|c: char| c.is_ascii_alphabetic())
                && url[..at]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
        {
            url[..at].to_ascii_lowercase()
        }
        _ => return refuse("a relative Location".to_string()),
    };
    if scheme != "https" && scheme != "http" {
        return refuse(format!("a Location with the scheme {scheme:?}"));
    }
    let Some(rest) = url[scheme.len() + 1..].strip_prefix("//") else {
        return refuse(format!("a {scheme}: Location with no host"));
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    // The dialler splits the authority off at the first `/`, so a query or fragment before one
    // would be dialled as part of the host that was checked here.
    if matches!(rest[authority.len()..].chars().next(), Some('?' | '#')) {
        return refuse(format!(
            "a {scheme}: Location with a query or fragment before any path"
        ));
    }
    if let Some(at) = authority.rfind('@') {
        let host = split_host_port(&authority[at + 1..])
            .map(|(host, _)| host)
            .filter(|host| is_valid_host(host))
            .unwrap_or("<host>");
        return refuse(format!(
            "a Location to {scheme}://{host} carrying userinfo before its host"
        ));
    }
    let Some((host, port)) = split_host_port(authority) else {
        return refuse(format!(
            "a {scheme}: Location with a malformed host or port"
        ));
    };
    let host = host.to_ascii_lowercase();
    if !is_valid_host(&host) {
        return refuse(format!("a {scheme}: Location with no usable host"));
    }
    let port = match port {
        None => None,
        Some(port) => match parse_port(port) {
            Some(port) => Some(port),
            None => return refuse(format!("a Location to {scheme}://{host} with a bad port")),
        },
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    let origin = match port {
        Some(port) if port != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    };
    if scheme == "http" && !is_loopback_host(&host) {
        return refuse(format!(
            "a Location to {origin}, plain http to a host that is not loopback"
        ));
    }
    Ok(LogTarget { url, origin })
}

/// `text` with `target`'s URL, path and query taken out, leaving only its origin.
fn scrub_log_url(text: &str, target: &LogTarget<'_>) -> String {
    let mut text = text.replace(target.url, &target.origin);
    let after_scheme = target.url.find("//").map_or(0, |at| at + 2);
    let tail = &target.url[after_scheme..];
    if let Some(at) = tail.find(['/', '?', '#']) {
        let path_and_query = &tail[at..];
        if path_and_query.len() > 1 {
            text = text.replace(path_and_query, "");
        }
        if let Some(query) = path_and_query.split_once('?').map(|(_, query)| query) {
            if !query.is_empty() {
                text = text.replace(query, "");
            }
        }
    }
    text
}

fn log_host_extra(origin: &str, http_status: Option<u16>) -> Map<String, Value> {
    let mut extra = Map::new();
    if let Some(status) = http_status {
        extra.insert("http_status".to_string(), json!(status));
    }
    extra.insert("log_host".to_string(), json!(origin));
    extra
}

/// Fetch the log GitHub redirected to, with nothing but a `user-agent`.
fn download_log(link: &mut Link<'_>, target: &LogTarget<'_>) -> Result<Download, Response> {
    let origin = &target.origin;
    let download =
        match link
            .transport
            .download(target.url, &download_headers(), LOG_DOWNLOAD_WINDOW_BYTES)
        {
            Ok(download) => download,
            Err(DownloadError::Denied) => {
                return Err(failure(
                    kind::LOG_HOST_NOT_ALLOWED,
                    format!(
                        "murmur refused the job log download from {origin}: GitHub keeps job logs \
                     on that host, and it is not in this entry's network allow-list. Add \
                     {origin} to the tool-github entry's capabilities.network.allow and to the \
                     capsule's capabilities.network.allow; murmur matches hosts exactly, so each \
                     log host GitHub redirects to needs its own entry"
                    ),
                    log_host_extra(origin, None),
                ))
            }
            Err(DownloadError::Failed(text)) => {
                return Err(failure(
                    kind::TRANSPORT_ERROR,
                    format!(
                        "the job log download from {origin} failed: {}",
                        scrub_log_url(&text, target)
                    ),
                    log_host_extra(origin, None),
                ))
            }
        };
    let status = download.status;
    if (300..400).contains(&status) {
        return Err(failure(
            kind::UPSTREAM_ERROR,
            format!(
                "the log host {origin} answered HTTP {status}, another redirect; tool-github \
                 follows one redirect only, GitHub's to the log host"
            ),
            log_host_extra(origin, Some(status)),
        ));
    }
    if !(200..300).contains(&status) {
        return Err(failure(
            kind::UPSTREAM_ERROR,
            format!(
                "the log host {origin} answered HTTP {status}; the signed URL GitHub gave may \
                 have expired, so ask for the log again"
            ),
            log_host_extra(origin, Some(status)),
        ));
    }
    Ok(download)
}

/// `job_log`: one GET through the call's route, then at most one download of the log host
/// GitHub redirects to, outside the gateway and with no token.
fn job_log(repo: &str, input: JobLogInput, transport: &mut Link<'_>) -> Result<Response, Response> {
    let path = github::job_logs_path(repo, input.job_id);
    let (reply, sent) = send_raw(transport, "GET", &path, None)?;
    let (log, log_host, bytes_total) = match reply.status {
        200..=299 => {
            // GitHub can answer with the log itself; it is plain text, never JSON.
            let mut buffer = job_log_text::TailBuffer::new(LOG_DOWNLOAD_WINDOW_BYTES);
            buffer.push(&reply.body);
            let (tail, bytes_total, newlines_total) = buffer.finish();
            let log = job_log_text::cut_log(&tail, bytes_total, newlines_total, input.tail_lines);
            (log, None, bytes_total)
        }
        300..=399 => {
            let target = log_target(reply.location.as_deref(), reply.status)?;
            let download = download_log(transport, &target)?;
            let log = job_log_text::cut_log(
                &download.tail,
                download.bytes_total,
                download.newlines_total,
                input.tail_lines,
            );
            (log, Some(target.origin), download.bytes_total)
        }
        status => {
            let reply = parse_reply(transport, reply, sent)?;
            if status == 410 {
                let message = reply
                    .body
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("<no message>");
                let mut extra = Map::new();
                extra.insert("http_status".to_string(), json!(status));
                return Err(with_record(
                    failure(
                        kind::NOT_FOUND,
                        format!(
                            "GitHub answered HTTP 410: {message}; the log of job {} expired or \
                             was deleted",
                            input.job_id
                        ),
                        extra,
                    ),
                    &reply,
                ));
            }
            return Err(refusal(&reply));
        }
    };

    let from = log_host.as_deref().unwrap_or("GitHub");
    let summary = if log.truncated {
        format!(
            "job {} log from {from}, cut to the last {} of {} lines ({bytes_total} bytes in all)",
            input.job_id, log.lines_returned, log.lines_total
        )
    } else {
        format!(
            "job {} log from {from}: {} lines ({bytes_total} bytes)",
            input.job_id, log.lines_total
        )
    };
    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("job_id".to_string(), json!(input.job_id));
    data.insert("log".to_string(), json!(log.text));
    data.insert("truncated".to_string(), json!(log.truncated));
    data.insert("lines_total".to_string(), json!(log.lines_total));
    data.insert("lines_returned".to_string(), json!(log.lines_returned));
    data.insert("bytes_total".to_string(), json!(bytes_total));
    data.insert("log_host".to_string(), json!(log_host));
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: read_metadata(format!("github:{repo}:actions:job:{}", input.job_id)),
    })
}

/// `run_rerun_failed`: one POST, if `allow_rerun` allows it.
fn run_rerun_failed(
    config: &Config,
    repo: &str,
    input: RunRerunInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    if !config.allow_rerun {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            "this tool's config: does not set allow_rerun: true".to_string(),
            Map::new(),
        ));
    }
    let path = github::rerun_failed_jobs_path(repo, input.run_id);
    let reply = send(transport, "POST", &path, Some(&json!({})))?;
    if !(200..300).contains(&reply.status) {
        return Err(refusal(&reply));
    }
    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("run_id".to_string(), json!(input.run_id));
    data.insert("rerun_requested".to_string(), json!(true));
    Ok(Response {
        status: OpStatus::Passed,
        summary: format!(
            "asked GitHub to rerun the failed jobs of run {} on {repo}",
            input.run_id
        ),
        data: Value::Object(data).to_string(),
        metadata: vec![
            ("state_effect".to_string(), "mutate".to_string()),
            (
                "resource_id".to_string(),
                format!("github:{repo}:actions:run:{}", input.run_id),
            ),
        ],
    })
}

// ── closing, deleting and queueing ───────────────────────────────────────────

fn pr_metadata(state_effect: &str, repo: &str, number: u64) -> Vec<(String, String)> {
    vec![
        ("state_effect".to_string(), state_effect.to_string()),
        (
            "resource_id".to_string(),
            format!("github:{repo}:pr:{number}"),
        ),
    ]
}

/// The pull request `number`, read with one `GET`.
fn read_pr(repo: &str, number: u64, link: &mut Link<'_>) -> Result<github::PullRequest, Response> {
    let reply = send(link, "GET", &github::get_pr_path(repo, number), None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    github::parse_pull_request(&reply.body).map_err(response_invalid)
}

/// `pr_close`: read the pull request, post `comment` on it when given, then close it. A pull
/// request already closed without merging writes nothing; a merged one is refused.
fn pr_close(
    config: &Config,
    repo: &str,
    input: PrCloseInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    if !config.allow_close_pr {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            "this tool's config: does not set allow_close_pr: true".to_string(),
            Map::new(),
        ));
    }
    let number = input.number;
    let pr = read_pr(repo, number, transport)?;
    if pr.is_merged() {
        return Err(failure(
            kind::CONFLICT,
            format!("PR #{number} is merged; a merged pull request cannot be closed"),
            Map::from_iter([("number".to_string(), json!(number))]),
        ));
    }
    if pr.state == "closed" {
        let mut data = Map::new();
        data.insert("ok".to_string(), json!(true));
        data.insert("number".to_string(), json!(number));
        data.insert("url".to_string(), json!(pr.url));
        data.insert("state".to_string(), json!(pr.state));
        data.insert("head_ref".to_string(), json!(pr.head_ref));
        data.insert("head_sha".to_string(), json!(pr.head_sha));
        data.insert("already_closed".to_string(), json!(true));
        data.insert("comment_url".to_string(), Value::Null);
        return Ok(Response {
            status: OpStatus::Passed,
            summary: format!("PR #{number} on {repo} is already closed; nothing was written"),
            data: Value::Object(data).to_string(),
            metadata: pr_metadata("read", repo, number),
        });
    }

    let comment_url = match &input.comment {
        None => None,
        Some(comment) => {
            let body = github::create_issue_comment_body(comment);
            let reply = send(
                transport,
                "POST",
                &github::create_issue_comment_path(repo, number),
                Some(&body),
            )?;
            if !(200..300).contains(&reply.status) {
                return Err(refusal(&reply));
            }
            Some(
                reply
                    .body
                    .get("html_url")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        }
    };
    // A failure from here on leaves the comment posted; say where it is.
    let posted = |response: Response| match &comment_url {
        Some(url) => with_data(response, "comment_url", json!(url)),
        None => response,
    };

    let reply = send(
        transport,
        "PATCH",
        &github::get_pr_path(repo, number),
        Some(&github::close_pr_body()),
    )
    .map_err(posted)?;
    if reply.status != 200 {
        return Err(posted(refusal(&reply)));
    }
    let closed =
        github::parse_pull_request(&reply.body).map_err(|e| posted(response_invalid(e)))?;

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("number".to_string(), json!(number));
    data.insert("url".to_string(), json!(closed.url));
    data.insert("state".to_string(), json!(closed.state));
    data.insert("head_ref".to_string(), json!(closed.head_ref));
    data.insert("head_sha".to_string(), json!(closed.head_sha));
    data.insert("already_closed".to_string(), json!(false));
    data.insert("comment_url".to_string(), json!(comment_url));
    Ok(Response {
        status: OpStatus::Passed,
        summary: match &comment_url {
            Some(_) => format!("commented on and closed PR #{number} on {repo}"),
            None => format!("closed PR #{number} on {repo}"),
        },
        data: Value::Object(data).to_string(),
        metadata: pr_metadata("mutate", repo, number),
    })
}

/// What GitHub says, as a 422, when it is asked to delete a ref that is already gone.
const REF_ALREADY_GONE: &str = "Reference does not exist";

/// `branch_delete`: read the repo's default branch and refuse it, read the branch's tip, then
/// delete the branch. A branch that is not there is reported, not refused.
fn branch_delete(
    config: &Config,
    repo: &str,
    input: BranchDeleteInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    if !config.allow_delete_branch {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            "this tool's config: does not set allow_delete_branch: true".to_string(),
            Map::new(),
        ));
    }
    let branch = input.branch;
    let reply = send(transport, "GET", &github::get_repo_path(repo), None)?;
    if reply.status != 200 {
        return Err(refusal(&reply));
    }
    let default_branch = github::default_branch(&reply.body).map_err(response_invalid)?;
    if branch.eq_ignore_ascii_case(&default_branch) {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            format!(
                "'{branch}' is {repo}'s default branch ('{default_branch}'); this tool never \
                 deletes the default branch"
            ),
            Map::new(),
        ));
    }

    let head_sha = read_branch(transport, repo, &branch)?;
    let deleted = match head_sha {
        None => false,
        Some(_) => {
            let reply = send(
                transport,
                "DELETE",
                &github::delete_ref_path(repo, &branch),
                None,
            )?;
            let message = reply
                .body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match reply.status {
                200..=299 => true,
                422 if message.contains(REF_ALREADY_GONE) => false,
                _ => return Err(refusal(&reply)),
            }
        }
    };

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("branch".to_string(), json!(branch));
    data.insert("deleted".to_string(), json!(deleted));
    data.insert("head_sha".to_string(), json!(head_sha));
    let summary = match (&head_sha, deleted) {
        (Some(sha), true) => format!("deleted branch '{branch}' on {repo} (was {})", short(sha)),
        (Some(_), false) => format!(
            "branch '{branch}' on {repo} was already gone when it was deleted; nothing was \
             written"
        ),
        (None, _) => format!("{repo} has no branch '{branch}'; nothing was written"),
    };
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: Value::Object(data).to_string(),
        metadata: vec![
            (
                "state_effect".to_string(),
                if deleted { "mutate" } else { "read" }.to_string(),
            ),
            (
                "resource_id".to_string(),
                format!("github:{repo}:branch:{branch}"),
            ),
        ],
    })
}

/// Appended to a merge queue refusal GitHub explains in GraphQL `errors`.
const NO_MERGE_QUEUE_HINT: &str = "; a base branch with no merge queue refuses this, and \
     pr_merge merges such a pull request directly";

/// `pr_enqueue`: read the pull request, check it is open with the head the caller saw, then add
/// it to its base branch's merge queue with one GraphQL mutation.
fn pr_enqueue(
    config: &Config,
    repo: &str,
    input: PrEnqueueInput,
    transport: &mut Link<'_>,
) -> Result<Response, Response> {
    if !config.allow_merge {
        return Err(failure(
            kind::OPERATION_NOT_ALLOWED,
            "this tool's config: does not set allow_merge: true".to_string(),
            Map::new(),
        ));
    }
    let number = input.number;
    let expected = &input.expected_head_sha;
    let pr = read_pr(repo, number, transport)?;
    if pr.is_merged() || pr.state != "open" {
        let state = if pr.is_merged() { "merged" } else { "closed" };
        return Err(failure(
            kind::CONFLICT,
            format!("PR #{number} is {state}; only an open pull request can join a merge queue"),
            Map::from_iter([("number".to_string(), json!(number))]),
        ));
    }
    if !pr.head_sha.eq_ignore_ascii_case(expected) {
        return Err(failure(
            kind::HEAD_MOVED,
            format!(
                "PR #{number}'s head is {}, not the expected {expected}; the pull request's head \
                 moved since it was read; {HEAD_MOVED_FIX}",
                pr.head_sha
            ),
            Map::from_iter([
                ("number".to_string(), json!(number)),
                ("expected_head_sha".to_string(), json!(expected)),
                ("head_sha".to_string(), json!(pr.head_sha)),
            ]),
        ));
    }
    let node_id = pr.node_id.as_deref().ok_or_else(|| {
        response_invalid("GitHub's pull request response has no node_id".to_string())
    })?;

    let body = github::enqueue_pr_body(node_id, expected);
    let reply = send(transport, "POST", github::GRAPHQL_PATH, Some(&body))?;
    if !(200..300).contains(&reply.status) {
        return Err(refusal(&reply));
    }
    if let Some(messages) = github::graphql_errors(&reply.body) {
        let types = github::graphql_error_types(&reply.body);
        let extra = Map::from_iter([("number".to_string(), json!(number))]);
        let message = format!("GitHub refused to queue PR #{number}: {messages}");
        return Err(if types.iter().any(|t| t == "FORBIDDEN") {
            failure(kind::UPSTREAM_FORBIDDEN, message, extra)
        } else if types.iter().any(|t| t == "NOT_FOUND") {
            failure(kind::NOT_FOUND, message, extra)
        } else {
            failure(
                kind::NOT_MERGEABLE,
                format!("{message}{NO_MERGE_QUEUE_HINT}"),
                extra,
            )
        });
    }
    let entry = github::parse_merge_queue_entry(&reply.body).map_err(response_invalid)?;

    let mut data = Map::new();
    data.insert("ok".to_string(), json!(true));
    data.insert("number".to_string(), json!(number));
    data.insert("url".to_string(), json!(pr.url));
    data.insert(
        "head_sha".to_string(),
        json!(entry.head_sha.as_deref().unwrap_or(expected)),
    );
    data.insert("queued".to_string(), json!(true));
    data.insert("position".to_string(), json!(entry.position));
    data.insert("queue_state".to_string(), json!(entry.state));
    data.insert("enqueued_at".to_string(), json!(entry.enqueued_at));
    Ok(Response {
        status: OpStatus::Passed,
        summary: format!(
            "queued PR #{number} on {repo} for merge into {}{}",
            pr.base_ref,
            entry
                .position
                .map(|position| format!(" at position {position}"))
                .unwrap_or_default()
        ),
        data: Value::Object(data).to_string(),
        metadata: pr_metadata("mutate", repo, number),
    })
}

/// `response` with `key` added to its `data` object.
fn with_data(mut response: Response, key: &str, value: Value) -> Response {
    if let Ok(Value::Object(mut data)) = serde_json::from_str::<Value>(&response.data) {
        data.insert(key.to_string(), value);
        response.data = Value::Object(data).to_string();
    }
    response
}

fn gateway_missing_message() -> String {
    format!(
        "this tool's entry binds no credential gateway, so there is nowhere to send the \
         request; add gateway: {{endpoint: {}, api_key: {}}} to the tool-github entry \
         in the capsule manifest and store the token with mur config set -g {} <token>",
        crate::SUGGESTED_ENDPOINT,
        crate::SUGGESTED_KEY_REFERENCE,
        crate::SUGGESTED_CREDENTIAL
    )
}

/// A failure: `data` is `{"ok":false,"error_kind":…,"message":…}` plus the kind's extra
/// fields, `summary` is the message, and nothing is written.
fn failure(error_kind: &str, message: impl Into<String>, extra: Map<String, Value>) -> Response {
    let message = message.into();
    let mut data = Map::new();
    data.insert("ok".to_string(), json!(false));
    data.insert("error_kind".to_string(), json!(error_kind));
    data.insert("message".to_string(), json!(message));
    data.extend(extra);
    let status = if error_kind == kind::INVALID_INPUT {
        OpStatus::Failed
    } else {
        OpStatus::Error
    };
    Response {
        status,
        summary: message,
        data: Value::Object(data).to_string(),
        metadata: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(response: &Response) -> Value {
        serde_json::from_str(&response.data).unwrap()
    }

    fn validation_failed(errors: Value) -> Response {
        upstream_error(
            422,
            &json!({"message": "Validation Failed", "errors": errors}),
        )
    }

    #[test]
    fn the_observed_422_names_the_refused_field() {
        let response = validation_failed(
            json!([{"resource": "PullRequest", "field": "head", "code": "invalid"}]),
        );
        assert_eq!(
            response.summary,
            "GitHub answered HTTP 422: Validation Failed (head: invalid)"
        );
        assert_eq!(response.status, OpStatus::Error);
        assert!(response.metadata.is_empty());
        let value = data(&response);
        assert_eq!(value["ok"], json!(false));
        assert_eq!(value["error_kind"], json!("upstream_error"));
        assert_eq!(value["http_status"], json!(422));
        assert_eq!(value["message"], json!(response.summary));
        assert_eq!(
            value["errors"],
            json!([{"resource": "PullRequest", "field": "head", "code": "invalid"}])
        );
        assert!(value.get("errors_omitted").is_none());
    }

    #[test]
    fn no_surviving_error_list_gives_the_plain_text() {
        let cases = [
            (
                500,
                json!({"message": "Server Error"}),
                "GitHub answered HTTP 500: Server Error",
            ),
            (
                422,
                json!({"message": "Validation Failed"}),
                "GitHub answered HTTP 422: Validation Failed",
            ),
            (
                422,
                json!({"message": "Validation Failed", "errors": []}),
                "GitHub answered HTTP 422: Validation Failed",
            ),
            (
                422,
                json!({"message": "Validation Failed", "errors": "nope"}),
                "GitHub answered HTTP 422: Validation Failed",
            ),
            (
                422,
                json!({"message": "Validation Failed", "errors": [42, null, {"value": "x"}]}),
                "GitHub answered HTTP 422: Validation Failed",
            ),
            (502, Value::Null, "GitHub answered HTTP 502: <no message>"),
        ];
        for (code, body, expected) in cases {
            let response = upstream_error(code, &body);
            assert_eq!(response.summary, expected, "{body}");
            let value = data(&response);
            assert_eq!(value["message"], json!(expected));
            assert_eq!(value["http_status"], json!(code));
            assert!(value.get("errors").is_none(), "{body}");
            assert!(value.get("errors_omitted").is_none(), "{body}");
        }
    }

    #[test]
    fn each_entry_renders_by_the_label_and_detail_rules() {
        let cases = [
            (
                json!([{"resource": "PullRequest", "code": "custom",
                        "message": "A pull request already exists for acme:feature-x."}]),
                "(PullRequest: A pull request already exists for acme:feature-x.)",
            ),
            (
                json!([{"resource": "Issue", "field": "title", "code": "missing_field"},
                       {"resource": "Issue", "field": "base", "code": "invalid"}]),
                "(title: missing_field; base: invalid)",
            ),
            (
                json!([{"field": "head", "code": "invalid", "message": "head sha can't be blank"}]),
                "(head: invalid (head sha can't be blank))",
            ),
            (
                json!(["Head ref must be a branch"]),
                "(Head ref must be a branch)",
            ),
            (json!([{"code": "invalid"}]), "(invalid)"),
            (
                json!([{"resource": "PullRequest", "code": "custom"}]),
                "(PullRequest)",
            ),
            (json!([{"code": "custom"}]), "(custom)"),
        ];
        for (errors, suffix) in cases {
            let response = validation_failed(errors.clone());
            assert!(
                response
                    .summary
                    .ends_with(&format!("Validation Failed {suffix}")),
                "{errors} gave {:?}",
                response.summary
            );
        }
    }

    #[test]
    fn a_string_entry_is_kept_as_that_string() {
        let value = data(&validation_failed(json!(["Head ref must be a branch"])));
        assert_eq!(value["errors"], json!(["Head ref must be a branch"]));
    }

    #[test]
    fn only_the_four_string_keys_survive_an_object_entry() {
        let value = data(&validation_failed(json!([
            {"resource": "PullRequest", "field": "title", "code": "invalid",
             "value": "submitted", "documentation_url": "https://example.invalid/x"},
            {"resource": 7, "field": null, "code": ["invalid"], "message": "kept"},
            {"value": "submitted"},
        ])));
        assert_eq!(
            value["errors"],
            json!([
                {"resource": "PullRequest", "field": "title", "code": "invalid"},
                {"message": "kept"},
            ])
        );
        assert!(!value.to_string().contains("submitted"));
        assert!(!value.to_string().contains("example.invalid"));
    }

    #[test]
    fn more_than_ten_entries_keep_ten_and_count_the_rest() {
        let errors: Vec<Value> = (0..13)
            .map(|i| json!({"field": format!("f{i}"), "code": "invalid"}))
            .collect();
        let response = validation_failed(Value::Array(errors));
        assert!(
            response.summary.ends_with("; f9: invalid; +3 more)"),
            "{:?}",
            response.summary
        );
        assert!(response
            .summary
            .contains("Validation Failed (f0: invalid; f1: invalid;"));
        let value = data(&response);
        let expected: Vec<Value> = (0..10)
            .map(|i| json!({"field": format!("f{i}"), "code": "invalid"}))
            .collect();
        assert_eq!(value["errors"], Value::Array(expected));
        assert_eq!(value["errors_omitted"], json!(3));
    }

    #[test]
    fn dropped_entries_do_not_count_toward_the_cap_or_the_omitted_count() {
        let mut errors: Vec<Value> = vec![json!(42), json!({"value": "x"})];
        errors.extend((0..11).map(|i| json!({"field": format!("f{i}"), "code": "invalid"})));
        let value = data(&validation_failed(Value::Array(errors)));
        assert_eq!(value["errors"].as_array().unwrap().len(), 10);
        assert_eq!(value["errors"][0]["field"], json!("f0"));
        assert_eq!(value["errors_omitted"], json!(1));
    }

    #[test]
    fn a_long_string_is_cut_to_two_hundred_chars_with_a_marker() {
        let response = validation_failed(json!([{"code": "custom", "message": "x".repeat(500)}]));
        let kept = format!("{}…", "x".repeat(200));
        assert_eq!(
            response.summary,
            format!("GitHub answered HTTP 422: Validation Failed ({kept})")
        );
        assert_eq!(
            data(&response)["errors"],
            json!([{"code": "custom", "message": kept}])
        );
    }

    #[test]
    fn the_cut_counts_chars_and_never_splits_a_multibyte_char() {
        // 199 ASCII chars, then multi-byte chars straddling the 200-char boundary.
        let text = format!("{}é€😀tail", "a".repeat(199));
        let kept = format!("{}é…", "a".repeat(199));
        let value = data(&validation_failed(json!([text])));
        assert_eq!(value["errors"], json!([kept]));
        assert_eq!(clip(&text).chars().count(), 201);

        let exact = format!("{}é", "a".repeat(199));
        assert_eq!(clip(&exact), exact);
    }

    #[test]
    fn the_error_list_never_changes_the_error_kind() {
        let rate = upstream_error(
            403,
            &json!({"message": "API rate limit exceeded for user ID 1.",
                    "errors": [{"code": "invalid"}]}),
        );
        assert_eq!(data(&rate)["error_kind"], json!("rate_limited"));
        assert!(rate.summary.ends_with(" (invalid)"), "{:?}", rate.summary);

        let unauthorized = upstream_error(
            401,
            &json!({"message": "Bad credentials", "errors": [{"code": "invalid"}]}),
        );
        assert_eq!(
            data(&unauthorized)["error_kind"],
            json!("upstream_unauthorized")
        );
        assert!(
            unauthorized.summary.ends_with(" (invalid)"),
            "{:?}",
            unauthorized.summary
        );
    }

    #[test]
    fn a_secret_and_a_route_never_format_the_value() {
        let secret = Secret::new("ghp_fakeGlobexValue0123456789");
        assert_eq!(format!("{secret:?}"), "Secret(<redacted>)");
        let route = Route::Direct {
            base_url: "http://127.0.0.1:2",
            secret: &secret,
        };
        let shown = format!("{route:?}");
        assert!(!shown.contains("ghp_fakeGlobexValue0123456789"), "{shown}");
        assert_eq!(secret.expose(), "ghp_fakeGlobexValue0123456789");
    }

    #[test]
    fn redaction_reaches_keys_values_and_metadata() {
        let secret = "ghp_fakeGlobexValue0123456789";
        let response = Response {
            status: OpStatus::Error,
            summary: format!("a {secret} b"),
            data: json!({"k": [format!("x{secret}")], format!("key{secret}"): 1}).to_string(),
            metadata: vec![(format!("m{secret}"), format!("v{secret}"))],
        };
        let redacted = redact_response(response, secret);
        assert_eq!(redacted.summary, "a [redacted] b");
        assert_eq!(
            data(&redacted),
            json!({"k": ["x[redacted]"], "key[redacted]": 1})
        );
        assert_eq!(
            redacted.metadata,
            vec![("m[redacted]".to_string(), "v[redacted]".to_string())]
        );
    }

    #[test]
    fn the_body_cut_lands_on_a_character_boundary() {
        assert_eq!(cut_at_char_boundary("abc", 4096), "abc");
        let text = format!("{}€", "a".repeat(4095));
        assert_eq!(cut_at_char_boundary(&text, 4096), "a".repeat(4095));
        let text = format!("{}é", "a".repeat(4094));
        assert_eq!(cut_at_char_boundary(&text, 4096), text);
    }

    #[test]
    fn first_difference_is_the_offset_or_the_shorter_length() {
        assert_eq!(first_difference(b"abc", b"abd"), 2);
        assert_eq!(first_difference(b"abc", b"ab"), 2);
        assert_eq!(first_difference(b"ab", b"abc"), 2);
        assert_eq!(first_difference(b"abc", b""), 0);
        assert_eq!(first_difference(b"xbc", b"abc"), 0);
    }
}
