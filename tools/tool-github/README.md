# tool-github

Pushes a local commit range from a capsule's workdir to a pinned GitHub repo, and the remote
branch lands on the identical SHA. It also fetches a branch or a pull request's head back,
reads whether a branch exists, and opens, edits, inspects, lists, merges and closes pull
requests on the pinned repos, adds one to a merge queue, deletes a branch, and watches CI: it
lists a commit's GitHub Actions runs and a run's jobs, reads a job's log and reruns failed jobs.
The operator pins the
repos and binds the
GitHub token on the tool's entry, and the runtime attaches the token to every request. The tool
never holds, reads or builds that token. An owner the operator maps to an environment variable
is the one exception: see [One token per owner](#one-token-per-owner). The tool never spawns
`git`: it reads `.git` from the workdir and talks to GitHub's API.

**Credential:** required — a token in `GITHUB_TOKEN` for `https://api.github.com`, which the credential gateway attaches, or, for a repo owner the `owners` config block maps to an environment variable, the token in that variable (declared in `auth:` in `murmur.yaml`). The runtime never reads the declaration; `mur` v0.15.0 and earlier pack it without checking it, and a later `mur` checks it at build.

WASM component (`wasm32-wasip2`), exporting `murmur:tool/run`. It needs a murmur runtime that
supports per-entry credential gateways: the first murmur release after v0.3.0 (murmur #191).

## Install

```bash
mur install -g murmur/tool-github@0.19.0
```

## Binding the token

Bind the token on the tool's own entry in the capsule manifest, as `gateway.api_key`, and pin the
repo in `config:`:

```yaml
artifacts:
  - name: murmur/tool-github
    version: 0.19.0
    runtime: tool
    gateway:
      endpoint: https://api.github.com
      api_key: ${GITHUB_TOKEN}
    capabilities:
      network:
        allow: []
    config:
      config_version: 1
      repo: owner/name
```

Store the token with:

```bash
mur config set -g credentials.GITHUB_TOKEN <token>
```

The token needs, on the pinned repos, the permissions of the ops the capsule uses: see
[Token permissions](#token-permissions).

An entry with no `gateway:` sends nothing. Every call returns `gateway_missing`:

```text
this tool's entry binds no credential gateway, so there is nowhere to send the request; add
gateway: {endpoint: https://api.github.com, api_key: ${GITHUB_TOKEN}} to the tool-github entry
in the capsule manifest and store the token with mur config set -g credentials.GITHUB_TOKEN <token>
```

## Token permissions

Use a fine-grained token limited to the pinned repos (recommended), or a classic token. Each op
needs only its own permission:

| Op | Fine-grained token permission | Classic token scope |
|---|---|---|
| `push` | Contents: read and write, which a push with `expected_remote_sha` also uses through GraphQL (`updateRefs`). A commit that changes a file under `.github/workflows/` also needs Workflows: read and write | `repo`, plus `workflow` for a commit that changes a file under `.github/workflows/` |
| `fetch` | Contents: read. With `number`, also Pull requests: read | `repo` |
| `branch_view` | Contents: read | `repo` |
| `pr_create` | Pull requests: read and write | `repo` |
| `pr_edit` | Pull requests: read and write | `repo` |
| `pr_view` | Pull requests: read, and optionally Commit statuses: read (see [What pr_view needs from the token](#what-pr_view-needs-from-the-token)) | `repo` |
| `pr_list` | Pull requests: read | `repo` |
| `pr_merge` | Contents: read and write | `repo` |
| `run_list` | Actions: read | `repo` |
| `run_jobs` | Actions: read | `repo` |
| `job_log` | Actions: read | `repo` |
| `run_rerun_failed` | Actions: read and write | `repo` |
| `pr_close` | Pull requests: read and write (the close and the comment are both writes) | `repo` |
| `branch_delete` | Contents: read and write | `repo` |
| `pr_enqueue` | Pull requests: read and write | `repo` |

Every fine-grained token also holds Metadata: read, which `push`, `fetch`, `branch_view` and
`branch_delete` use to read the repo's default branch (and `push` with a lease, its GraphQL ID).
These are the permissions GitHub lists for each endpoint the op calls in
[Permissions required for fine-grained personal access tokens](https://docs.github.com/en/rest/authentication/permissions-required-for-fine-grained-personal-access-tokens).
A classic token needs no scope to read a public repo, and `public_repo` instead of `repo` to
write to one.

A fine-grained token is not always enough for `pr_upstream`. One covers the repos of a single
owner, and GitHub does not support one for contributing to a public repo whose owner or
organization you are not a member of. See
[The token for an upstream](#the-token-for-an-upstream).

## Who holds the token

The tool never holds, reads or builds the gateway token, the one `gateway.api_key` binds. Its
bundled `murmur.yaml` declares only how GitHub takes a token:

```yaml
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
```

The runtime gives the tool one address, `MURMUR_GATEWAY_ENDPOINT`, and that variable carries no
token. The tool sends plain HTTP to that address. The runtime removes any `Authorization` header,
attaches exactly one rendered from the token, and forwards the request over TLS to
`gateway.endpoint`.

| Where a token might be put | Result |
|---|---|
| A literal token in `config:` | Refused, as is any `config:` key whose name contains `key`, `token`, `secret`, `password`, `authoriz`, `bearer` or `credential` (`config_invalid`) |
| An environment variable the tool reads | Only the variable `owners` maps to the call's repo owner, which the tool does hold for that call (see [One token per owner](#one-token-per-owner)). Otherwise the tool reads only `MURMUR_ARTIFACT_CONFIG` and `MURMUR_GATEWAY_ENDPOINT` |
| No `gateway:` on the entry | Every call returns `gateway_missing` and nothing is sent. With `owners` set, a call on an unmapped owner returns `credential_missing` instead |

## Network

Without `owners`, do not list `api.github.com` in any `network.allow`. Gateway requests are not
checked against the allow-list, so such an entry grants only direct, tokenless reach to GitHub,
and murmur warns `W-SEC-025`. `allow: []` on the entry removes all direct egress, leaving the
gateway as the tool's only way out. With `owners`, the direct requests need the `api_url` host in
both the entry's and the capsule's `network.allow` (see [One token per owner](#one-token-per-owner)).

`job_log` is the one op that reaches a host other than GitHub's API: the storage host GitHub
redirects a job log to. Without that host in both lists, `job_log` fails with
`log_host_not_allowed` and every other op works as with `allow: []`. See
[Granting the log host](#granting-the-log-host).

## One token per owner

One entry can work on repos of several owners. murmur brokers one key per artifact entry, and it
replaces any `Authorization` header the tool sets on a gateway request. A second owner's token
therefore cannot go through the gateway. The tool reads it from an environment variable instead,
and sends that owner's calls directly to GitHub.

A call on `pr_upstream` uses the credential of the pinned repo's owner, not the upstream's: that
owner's `owners` variable, or else the gateway. `owners` does not accept the upstream's owner
unless it also owns the pinned repo.

| Call's repo owner | Credential | Where the request goes |
|---|---|---|
| Listed under `owners` | The token in that variable | Directly to `api_url`, with one `Authorization: Bearer <token>` header the tool builds |
| Not listed, entry binds `gateway:` | The gateway token | The gateway, exactly as with `repo:` alone |
| Not listed, no `gateway:` | None | Refused with `credential_missing` before anything is sent |

```yaml
artifacts:
  - name: murmur/tool-github
    version: 0.19.0
    runtime: tool
    gateway:
      endpoint: https://api.github.com
      api_key: ${GITHUB_TOKEN}       # acme's token, brokered
    capabilities:
      network:
        allow: [api.github.com]      # the direct requests for globex
    config:
      config_version: 1
      repos: [acme/widgets, globex/gadgets]
      owners:
        globex: GLOBEX_GITHUB_PAT    # globex's token, read from the environment

capabilities:
  network:
    allow: [api.github.com]          # the capsule ceiling must allow the direct host too
  env:
    allow: [GLOBEX_GITHUB_PAT]
```

Set the variable in the environment `mur run` starts from:

```bash
GLOBEX_GITHUB_PAT=<globex token> mur run --manifest murmur.yaml --task "…"
```

These trade-offs come with it:

| Trade-off | Detail |
|---|---|
| Every WASM component reads the variable | `capabilities.env.allow` is capsule-wide. The entry's own `capabilities.env` has no effect on a WASM tool. Every WASM component in the capsule, drivers included, can read `GLOBEX_GITHUB_PAT`. The gateway token stays brokered, and no component sees it |
| `W-SEC-024` at launch | murmur warns that `capabilities.env.allow` names a credential-shaped variable (`PAT` is a credential-shaped segment) that it does not broker |
| `W-SEC-025` at launch | When the direct host is the gateway's host, as `api.github.com` is above, murmur warns that the allow-list entry grants direct reach to the gateway's upstream. Here that reach is what the direct requests need |
| Names murmur refuses | murmur refuses `GITHUB_TOKEN`, `GH_TOKEN`, `*_API_KEY`, `AWS_*`, `DOCKER_*` and the other backstop names in `env.allow` with `E-CAP-016`. `config:` refuses them in `owners` for the same reason |
| Unmetered | Like the gateway requests, the direct requests count toward no spend ceiling |

Use the gateway for the owner that has it, and map only the owners it cannot cover. A token read
from the environment reaches only the `Authorization` header of that owner's requests. Wherever
else its value would appear, in the summary, `data` or metadata, the tool replaces it with
`[redacted]`.

A direct request murmur's allow-list refuses is refused before it connects, so a missing
`network.allow` entry shows up as `transport_error`. That message names `api_url` and the entry's
`capabilities.network.allow`.

For GitHub Enterprise Server, set `api_url: https://ghe.example.com/api/v3`.

## Cost

murmur brokers the requests but **does not meter** them. Every launch warns `W-SEC-030`: the
requests count toward neither `inference.max_session_tokens` nor
`spend.machine_tokens_per_day`. GitHub's own API rate limit applies, and a refusal under it is
`rate_limited`. One push sends one request per uploaded object, plus one lookup per commit on the
walk back to history GitHub already has; with `expected_remote_sha`, its ref update is one
GraphQL request, and a refused one adds a second read of the branch. One fetch sends one GraphQL
request per 100 commits its walk needs, usually one, plus one per 100 commits of a shallow
clone's history below its boundary that has to be read past an older side branch, and one
request per tree and blob the local repository lacks, up to 16 at a time; with `depth`, only
within it. `number` adds one read of the pull request. `branch_view` sends one request, two
without `branch`.

## Pinning the repo

`config:` pins either one repo, as `repo`, or several, as `repos`. Every request goes to the
repo the call names, and only a pinned repo can be named. With several pinned, each call names
its repo in `repo`. A `pr_create` whose `head` names another owner's fork (`someone:branch`) is
refused with `repo_not_allowed` before anything is sent.

`pr_upstream` adds one repo that a call may name without its being pinned, for a few ops only:
see [Pull requests on an upstream](#pull-requests-on-an-upstream).

## Configuration

`config:` is required, because `repo` or `repos` has no default. An entry with no `config:` block
is refused with `config_invalid`.

| Key | Type | Default | Effect |
|---|---|---|---|
| `config_version` | integer | required | Must be `1` |
| `repo` | string | required, unless `repos` is set | The one repo this entry may touch, as `owner/name`. Never together with `repos` |
| `repos` | non-empty list of `owner/name` | required, unless `repo` is set | The repos this entry may touch. No two may differ only in case. Never together with `repo` |
| `pr_upstream` | string | unset | The repo the pinned fork was forked from, as `owner/name`. A call that names it may open, edit and read pull requests from the pinned repo and their runs (see [Pull requests on an upstream](#pull-requests-on-an-upstream)). Needs `repo`, not `repos`, and may not name the pinned repo in any case |
| `owners` | mapping of owner → variable name | unset | The environment variable holding each listed owner's token (see [One token per owner](#one-token-per-owner)). Each owner must own a pinned repo; two owners that differ only in case are refused. Each value is a variable name matching `^[A-Z_][A-Z0-9_]*$`, never a token. A name murmur refuses with `E-CAP-016` is refused. Unset sends every call through the gateway |
| `api_url` | string | `https://api.github.com` | Where an owner-mapped call goes: `https://` with a host and optional port and path, or `http://` to `localhost`, `127.0.0.1` or `[::1]`. Userinfo, a query and a fragment are refused. Only allowed with `owners` |
| `allow_merge` | boolean | `false` | `pr_merge` and `pr_enqueue` are refused with `operation_not_allowed`, before anything is sent, unless `true`. `pr_enqueue` needs only this key: it does not read `merge_methods` |
| `allow_rerun` | boolean | `false` | `run_rerun_failed` is refused with `operation_not_allowed`, before anything is sent, unless `true` |
| `allow_close_pr` | boolean | `false` | `pr_close` is refused with `operation_not_allowed`, before anything is sent, unless `true` |
| `allow_delete_branch` | boolean | `false` | `branch_delete` is refused with `operation_not_allowed`, before anything is sent, unless `true`. It never allows deleting the repo's default branch (see [Branches](#branches)) |
| `merge_methods` | list of `merge`, `squash`, `rebase` | `[]` | The methods `pr_merge` may use. The first is the default when the call names none |
| `allow_force_push` | boolean | `false` | A `push` with `force: true` is refused with `operation_not_allowed` unless `true` |
| `allow_push_default_branch` | boolean | `false` | A `push` to the repo's default branch is refused with `operation_not_allowed` unless `true` |
| `pr_footer` | string or `false` | unset | One line appended to every PR body this tool opens or edits (`pr_create`, and `pr_edit` when it sends a body). Unset or `false` sends the body untouched |
| `merge_trailer` | string or `false` | unset | One `Key: value` trailer line appended to every merge or squash commit message. Unset or `false` sends none |
| `commit_identity` | mapping `{name, email}` or `false` | unset | The author and committer of every `merge` or `squash` commit `pr_merge` makes, which the tool then builds itself (see [Commit identity](#commit-identity)). Unset or `false` leaves those commits to GitHub's merge endpoint |

`pr_footer` applies these rules:

| Body the agent gave (`body`, or the bytes of `body_file`) | Body sent |
|---|---|
| none, or empty (`pr_create` only; a `pr_edit` without a body sends no body) | exactly the line |
| a body whose last line is already the line | the body, unchanged |
| any other body | the body, a blank line, then the line |

A `draft: true` pull request gets the footer too. `pr_footer: true` is refused, and so are an
empty or blank string, a string with a line break, and any non-string value. Each refusal is
`config_invalid` and names `pr_footer`. Set the line to append instead, for example
`pr_footer: "Opened by our release bot"`.

`merge_trailer` is appended to the caller's `message` if it gave one. Otherwise it is appended to
the PR body for a squash, or to the PR title for a merge. It joins a trailing trailer block with
no blank line, it is the whole message when the base text is empty, and it is never duplicated.
A rebase never carries a message or a trailer, because GitHub's merge endpoint takes neither for
that method. `merge_trailer: true` is refused, and so are a string that is not one `Key: value`
line (the key letters, digits and `-`) and any non-string value. Each refusal is
`config_invalid` and names `merge_trailer`. For example:
`merge_trailer: "Co-authored-by: Release Bot <bot@example.com>"`.

`commit_identity` is a mapping with exactly two string keys, `name` and `email`, both stored
verbatim:

```yaml
commit_identity:
  name: Release Bot
  email: bot@example.com
```

Each of these is refused with `config_invalid`, with a message naming `commit_identity`:

- `commit_identity: true`, with a message showing the `{name: …, email: …}` mapping to set
- a value that is neither a mapping nor `false`
- a mapping missing `name` or `email`, or with any other key
- a `name` or `email` that is not a string
- a `name` that is blank, or contains `<`, `>`, a line break or NUL
- an `email` that contains whitespace, `<`, `>` or NUL, or has no `@` with at least one
  character on each side

`config_version` stays `1`. Nothing in a call can set or change the identity: an `author`,
`committer` or `commit_identity` input field is `invalid_input`.

## Push

`push` takes a commit SHA (`head_sha`), not a branch name, and points `remote_branch` at it. It
reads the repository at `repo_path` (relative to the workdir, `.` by default): `<repo_path>/.git`,
or `<repo_path>` itself when it is a bare repository.

- **It byte-reproduces each commit**, through GitHub's Git Data API, so the remote branch lands
  on the identical SHA. Every object GitHub creates is checked against the local SHA. A mismatch
  is `response_invalid`, and the branch is not moved.
- **It uploads only what GitHub lacks.** The walk back from `head_sha` stops at the first commit
  GitHub already has. Trees and blobs under that commit are not re-sent, and neither is history
  GitHub already holds, a signed merge commit GitHub made included.
- **It reads loose objects and packs**, including delta-compressed objects whose base is in
  another pack.
- **Shallow clones work** (`git clone --depth 1`), provided GitHub already has the history behind
  the shallow boundary. A commit made on top of a shallow clone of a branch GitHub has pushes
  normally. Pushing a shallow clone's own tip to a repo that lacks its parent is
  `repo_unreadable`, and the message names the parent.
- **A partial clone** (`git clone --filter=…`) lacks blobs. Any object in neither the loose store
  nor a pack is `repo_unreadable`.
- **A pack set over 256 MiB** (`.pack` plus `.idx`, by file size) is refused with
  `repo_unreadable` before any byte is read. For scale, a `git clone --depth 1` of murmur is one
  pack of 7.6 MB (7,591,251 bytes, 2.8% of the ceiling), while its full clone's packs are 1.7 GiB.
  Use a shallow clone as the workspace.
- **Alternates** (`git clone --shared` or `--reference`) are refused with `repo_unreadable`, and
  so is a `.pack` with no matching `.idx`.

| Refusal | `error_kind` |
|---|---|
| A signed commit GitHub does not have yet (GitHub's API cannot create one) | `invalid_input` |
| A tree with a gitlink (a submodule) | `invalid_input` |
| A non-fast-forward push without `force: true` | `conflict` |
| `force: true` without `allow_force_push: true` | `operation_not_allowed` |
| The repo's default branch without `allow_push_default_branch: true` | `operation_not_allowed` |
| GitHub refuses the ref update because the branch moved meanwhile | `conflict` |
| `expected_remote_sha` names a commit the branch does not hold (or forty zeros, and the branch exists) | `remote_moved` |

Every refusal in this table happens before the first upload, except the last `conflict`. A
signed commit or a gitlink refusal names the object.

### Pushing with a lease

`expected_remote_sha` is `git push --force-with-lease=refs/heads/<branch>:<sha>`: the push lands
only while `remote_branch` holds that commit. Forty zeros
(`0000000000000000000000000000000000000000`) mean the branch must not exist yet; an empty string
counts as absent, like every empty field.

- **Checked at the read.** A branch that already holds something else is `remote_moved` before
  any object is uploaded, and the branch does not move.
- **Checked again by GitHub, atomically.** The ref update is GraphQL `updateRefs` with
  `beforeOid` set to the lease, a compare-and-swap, instead of the REST `PATCH` or `POST`. A
  branch that moves between the tool's read and its write is refused by GitHub; the tool reads
  the branch again and returns `remote_moved`. Objects uploaded before that stay on GitHub,
  unreferenced, and do no harm. A refused update while the branch still holds the lease is
  `upstream_error` with GitHub's message.
- **It never grants force.** A non-fast-forward still needs `force: true` and
  `allow_force_push: true`, and the default branch still needs `allow_push_default_branch: true`.

`remote_moved` adds `remote_sha` (where the branch is, `null` when it does not exist) and
`expected_remote_sha`. Read the branch again with `branch_view` before retrying. A push without
`expected_remote_sha` sends exactly the requests it did before. Every successful push reports
`previous_sha`: the branch's tip before the push, `null` when the push created it.

## Fetch

`fetch` is `git fetch` for one branch, the repo's default branch when `branch` is omitted, into
the repository at `repo_path`, found as `push` finds it. It writes the commits the branch gained
since the local history, and the trees and blobs under them that the local repository lacks, as
loose objects. Each object is verified to hash to the SHA
GitHub named. A mismatch is `response_invalid`, and nothing is written. It then points
`refs/remotes/<remote>/<branch>` (`remote` defaults to `origin`) at the branch tip, only after
every object is written. It never touches a local branch, the index or the work tree: merge or
reset onto the remote-tracking ref afterwards as usual.

The walk back from the tip follows every parent of a merge commit and stops at:

- any commit the local repository holds
- a shallow clone's boundary: the parents of the commits `.git/shallow` lists
- any commit that, in the history GitHub returned, is an ancestor of either

The branch tip itself is never skipped this way. A tip the local repository lacks is fetched even
when it lies at or below the boundary, as a stale or already merged branch can, and becomes a new
edge of the shallow clone.

So a `git clone --depth 1` a few commits behind fetches only those commits, never the history
below its boundary. When a fetched commit is older than the part of the boundary's history GitHub
has returned, such as the first commit of a side branch that forked long ago, the boundary's
history is read further back, past that commit's date, before the fetch decides whether the
commit lies below the boundary.

A fetched commit whose parents are all cut off that way, such as the first commit of a merged side
branch that forked below the boundary, is added to `.git/shallow` after the trees and blobs are
written and before the first commit is, so `git fsck` stays clean even when a write fails part way,
and a retry completes the fetch. A `.git/shallow` line naming a commit the repository lacks, which
such a failure can leave, is ignored, as git ignores it. git ignores every parent of a commit
`.git/shallow` lists, so a merge with one parent fetched or held and another below the boundary is
never listed there: that parent is fetched too and listed in its place, and the clone's history
stays connected to the fetched tip. A fetch that cuts no parent leaves `.git/shallow` as it was.

A blob over about 6 MB exceeds the 8 MiB response size the tool reads. A branch more than 10,000
commits ahead of the local repository is refused with `operation_not_allowed`.

- **`number`** fetches a pull request's head commit instead of a branch, a fork's included:
  GitHub serves a pull request's head objects from the base repository, so every request names
  the pinned repo. The ref is `refs/remotes/<remote>/pull/<number>/head`, and the output carries
  `number` instead of `branch`. `branch` and `number` together are `invalid_input`; a pull
  request that does not exist is `not_found`.
- **`depth: N`** keeps at most N generations from the tip, as `git clone --depth N`: a commit
  is fetched when its shortest distance from the tip is below N. The walk still stops at commits
  the repository holds and at its shallow boundary. A fetched commit with a parent cut by the
  depth is added to `.git/shallow`, even when its other parent is fetched, as git does; lines
  already there are kept. git also lists last-generation commits whose parents it fetched
  anyway; the tool does not, and fetches the same commits. No history, tree or blob of a commit
  outside the depth is requested.
- **`depth` never deepens.** It only limits what a fetch takes. A repository that already holds
  the tip gets nothing older from a larger `depth`, and history below its `.git/shallow` stays
  cut, unlike `git fetch --depth`.
- **Write order.** Nothing is written unless every object verifies. Then the trees and blobs,
  then the new `.git/shallow` lines (through `.git/shallow.lock` renamed into place), then the
  commits, then the remote-tracking ref. `.git/shallow` comes before the commits so that no
  written commit ever lacks its `shallow` line, as above.

### Cloning without a clone op

There is no clone op. A working copy needs an index and checked-out files, which git's local
`checkout` makes without a login; only the object transfer reaches GitHub. To clone branch
`<branch>` into `<dir>`:

```bash
git init -q -b <branch> <dir>
# tool-github: {"op": "fetch", "repo_path": "<dir>", "branch": "<branch>", "depth": 1}
git -C <dir> checkout -q -B <branch> refs/remotes/origin/<branch>
```

Leave out `depth` for the full history. The result passes `git fsck --connectivity-only`. A
`fetch` into a folder that holds no repository is `repo_unreadable` before anything is sent, and
its message gives this recipe; the tool never creates a repository.

## Replacing host git calls

Every git call a board makes against GitHub has a `tool-github` call, so no host `git` command
needs a GitHub login. The commands that stay on the host (`git init`, `git checkout`, `git commit`,
`git cat-file`) are local.

| Host command | `tool-github` call | Output to read |
|---|---|---|
| `git ls-remote origin refs/heads/<branch>` | `{"op": "branch_view", "branch": "<branch>"}` | `exists`, `head_sha` (`null` when absent) |
| `git ls-remote https://github.com/<repo>.git HEAD` | `{"op": "branch_view"}` (the default branch), with `repo` when several are pinned | `branch`, `head_sha` |
| `git fetch origin +refs/heads/<branch>:refs/remotes/origin/<branch>` | `{"op": "fetch", "branch": "<branch>"}` | `head_sha`, `remote_ref` |
| `git fetch origin refs/pull/<n>/head` | `{"op": "fetch", "number": <n>}` | `head_sha`; the commit is then local, under `refs/remotes/origin/pull/<n>/head` |
| `git push --force-with-lease=refs/heads/<branch>:<cur> origin HEAD:refs/heads/<branch>` | `{"op": "push", "head_sha": "<sha>", "remote_branch": "<branch>", "expected_remote_sha": "<cur>", "force": true}` (`<cur>` from `branch_view`, forty zeros when `exists` is `false`) | `ok`, `previous_sha`; `error_kind: remote_moved` with `remote_sha` |
| `git push origin HEAD:refs/heads/<branch>` | `{"op": "push", "head_sha": "<sha>", "remote_branch": "<branch>"}` | `ok`, `created` |
| `git clone --branch <branch> [--depth <n>] <url> <dir>` | `git init -q -b <branch> <dir>`, then `{"op": "fetch", "repo_path": "<dir>", "branch": "<branch>", "depth": <n>}`, then `git -C <dir> checkout -q -B <branch> refs/remotes/origin/<branch>` | `head_sha` |

`force: true` needs `allow_force_push: true` in `config:`, and pushing the default branch needs
`allow_push_default_branch: true`.

A board that signs its commits (`commit.gpgsign = true`) cannot push them through this tool:
GitHub's API cannot create a signed commit, so a push of a signed commit GitHub does not have yet
is refused with `invalid_input`.

## Pull requests

| Op | Does |
|---|---|
| `pr_create` | Opens a pull request from `head` into `base`. `draft: true` opens it as a draft; `false` or no `draft` opens it ready for review |
| `pr_edit` | Changes an existing pull request's title, body or both with one `PATCH /repos/{repo}/pulls/{n}` carrying only the fields given |
| `pr_view` | Reads one pull request: its title, body, branches, draft flag, mergeability, head SHA, whether and when it was merged, reviews, check runs and commit statuses, conversation comments, and how many of its commits are unsigned. A part that cannot be read is left out and listed in `missing` (see [What pr_view needs from the token](#what-pr_view-needs-from-the-token)) |
| `pr_list` | Lists pull requests, filtered by `state`, `head` and `base`, with one request. Each item carries its `head_sha`, `url`, `merged` and `merged_at`. A merged pull request is `state: closed` with `merged: true`; one closed without merging is `state: closed` with `merged: false`. GitHub has no `merged` filter: list with `state: closed` and read `merged`. Give `head` as `owner:branch`: GitHub ignores a bare branch name and lists every pull request |
| `pr_merge` | Merges one pull request, if `allow_merge` and `merge_methods` allow it |
| `pr_close` | Closes one pull request without merging it, after posting `comment` on it when given, if `allow_close_pr` allows it |
| `pr_enqueue` | Adds one pull request to its base branch's merge queue, pinned to the head the caller last saw, if `allow_merge` allows it |

With `pr_upstream` set, `pr_create`, `pr_view`, `pr_edit` and `pr_list` also work on the repo the
pinned one was forked from: see [Pull requests on an upstream](#pull-requests-on-an-upstream).

### Body from a file

`body_file` on `pr_create` or `pr_edit` names a file in the tool's folder (the work folder, or the
entry's `capabilities.filesystem.scope`). The tool reads it once, before its first request, and
sends its bytes as the body, so the body never passes through the model. Everything is kept: a
byte-order mark, CRLF line endings, trailing spaces, and the final newline whether present or
absent. The only change ever made is the operator's `pr_footer`. `pr_edit` needs the same token
permission as `pr_create` (Pull requests: write), and no capability beyond the entry's existing
folder.

| `body_file` refusal | `error_kind` | When |
|---|---|---|
| An absolute path, such as `/etc/passwd` | `invalid_input` | Before anything is read or sent |
| A `..` component anywhere, such as `../x.md` or `a/../b.md` | `invalid_input` | Before anything is read or sent |
| `body_file` together with a non-empty `body` | `invalid_input` | Before anything is read or sent |
| A missing file, or one that is not a regular file | `invalid_input` | Before anything is sent |
| A file over 1 MiB (1,048,576 bytes), checked from its size before it is read | `invalid_input` | Before anything is sent |
| An empty file | `invalid_input` | Before anything is sent |
| A file that is not valid UTF-8; the message gives the byte offset of the first invalid sequence | `invalid_input` | Before anything is sent |

The tool does not check GitHub's 65,536-character body limit itself: GitHub's HTTP 422 comes back
as `upstream_error` with its `errors` list.

When the body came from `body_file`, the tool compares the body GitHub's reply holds (`null` read
as empty) with the bytes it sent. A byte-exact match adds `body_file` (the path as given),
`body_bytes` (the length of the body sent, footer included) and `body_verified: true` to the
output. Any difference is `body_mismatch`: the pull request exists, but its body is not the file.
The failure names the PR (`number`, `url`), the `body_file`, `sent_bytes`, `stored_bytes` and
`first_difference` (the first differing byte offset, or the shorter length when one body is a
prefix of the other). Its message says to retry with `pr_edit` and not to merge the pull request
until a retry returns `body_verified: true`. An inline `body` is sent as before and never verified.

`pr_edit` needs `number` and at least one of `title`, `body` and `body_file`. A 404 is
`not_found`.

`pr_merge` requires `expected_head_sha`, the PR head the caller last saw in `pr_view`. The tool
sends it to GitHub, and if the PR has moved since, GitHub refuses the merge and the tool returns
`head_moved`, whose message says to read the current head with `pr_view` and pass it as
`expected_head_sha`. A PR GitHub cannot merge is `not_mergeable`.

`method` defaults to the first of `merge_methods`. The commit message of a `merge` or `squash` is
the caller's `message` when given, and GitHub's own otherwise. With `merge_trailer` set, the
trailer is joined onto that `message`, or, without one, onto the PR body for a squash and the PR
title for a merge. A `rebase` takes no `message`. With `commit_identity` set, a `merge`
or `squash` commit is built by the tool instead, as described in
[Commit identity](#commit-identity).

### Closing a pull request

`pr_close` reads the pull request first. A pull request already closed without merging comes back
`already_closed: true`, and nothing is written. A merged one is refused with `conflict`. Otherwise
the tool posts `comment`, when given, as a conversation comment (`POST
/repos/{repo}/issues/{n}/comments`, the text sent as given, without `pr_footer`), then closes the
pull request with `PATCH /repos/{repo}/pulls/{n}` and `{"state": "closed"}`. A comment GitHub
refuses stops the call before the close. A close GitHub refuses after the comment was posted adds
`comment_url` to the failure, so the caller knows the comment is there.

### Joining a merge queue

`pr_enqueue` reads the pull request, then sends one GraphQL `enqueuePullRequest` mutation with the
pull request's `node_id` and `expected_head_sha` as `expectedHeadOid`. A closed or merged pull
request is `conflict`, and a head other than `expected_head_sha` is `head_moved`, naming both
SHAs; neither sends the mutation. The merge queue's own ruleset picks the merge method, so
`merge_methods` is not read. GitHub answers a refused mutation with HTTP 200 and an `errors` list:

| GraphQL `errors` entry `type` | `error_kind` |
|---|---|
| `FORBIDDEN` | `upstream_forbidden` |
| `NOT_FOUND` | `not_found` |
| any other, such as a base branch with no merge queue | `not_mergeable`. The message holds GitHub's text and says that `pr_merge` merges such a pull request directly |

A reply with no `errors` and no merge queue entry is `response_invalid`.

### What pr_view needs from the token

`pr_view` sends six kinds of request, in this order. Each answers some of its output fields:

| Fields | Request | Fine-grained | Classic |
|---|---|---|---|
| `number`, `state`, `merged`, `merged_at`, `mergeable`, `mergeable_state`, `draft`, `head_sha`, `head_ref`, `base_ref`, `title`, `body`, `url` | `GET /repos/{repo}/pulls/{n}` | Pull requests: read (Contents: read also suffices) | `repo` |
| `reviews` | `GET /repos/{repo}/pulls/{n}/reviews` | Pull requests: read | `repo` |
| `checks`, its check runs | `GET /repos/{repo}/commits/{head_sha}/check-runs` | Checks: read, which a fine-grained token cannot hold (see below) | `repo` |
| `checks`, its commit statuses | `GET /repos/{repo}/commits/{head_sha}/status?per_page=100` | Commit statuses: read | `repo` |
| `comments` | `GET /repos/{repo}/issues/{n}/comments?per_page=100&page=N` | Pull requests: read (Issues: read also suffices) | `repo` |
| `unverified_commits` | `GET /repos/{repo}/pulls/{n}/commits?per_page=100&page=N` | Pull requests: read | `repo` |

Only the pull request itself is essential. If its request fails, the call fails with that
request's `error_kind`, and nothing further is sent. Any other request that fails for any reason
(a 403, a 404, a rate limit, a 5xx, a redirect, a transport error or an unparsable body) leaves
its part out. The call still passes, and an entry naming the field is added to `missing`, which
is always present and `[]` when every part was read:

| Key | Holds |
|---|---|
| `field` | `reviews`, `checks`, `comments` or `unverified_commits` |
| `error_kind` | The kind the call would have failed with had the part been essential |
| `message` | That failure's message, GitHub's `errors` list included |
| `http_status` | GitHub's HTTP status; absent for a transport error, a redirect or an unparsable body |
| `needs` | The permission the part's request needs: `Pull requests: read`, `Checks: read` or `Commit statuses: read` |

```json
{"field": "checks", "error_kind": "upstream_forbidden", "http_status": 403,
 "message": "GitHub answered HTTP 403: Resource not accessible by personal access token",
 "needs": "Checks: read"}
```

The summary names each missing part, as in
`PR #1 is open; missing checks (HTTP 403, needs Checks: read)`. A merged pull request reads
`PR #1 is merged` in place of `PR #1 is closed`.

| Field | When its request fails |
|---|---|
| `reviews` | `null` |
| `checks` | Holds whichever of check runs and commit statuses was read; `null` only when neither was |
| `comments` | `null` |
| `unverified_commits` | `null` |

`checks` comes from two requests, and each adds its own `checks` entry to `missing` when it
fails. A `checks` list can therefore be incomplete: `missing`, not `checks: null`, says whether
it is. Check runs come first, as `kind: "check_run"`, then commit statuses, as `kind: "status"`:

| Commit status `state` | `checks` entry |
|---|---|
| `pending` | `{name: <context>, kind: "status", status: "pending", conclusion: null}` |
| `success`, `failure` or `error` | `{name: <context>, kind: "status", status: "completed", conclusion: <state>}` |

Checks: read is GitHub's own name for the permission the check-runs request needs. GitHub grants
it to GitHub App tokens, but a fine-grained personal access token has no Checks permission to
grant. With the recommended token, check runs are therefore never read on a private repo, and
are read on a public one. Add Commit statuses: read to that token and `checks` holds the head
commit's commit statuses, still with a `checks` entry in `missing` for the check runs. GitHub
Actions reports through check runs, not commit statuses. A classic token with `repo` reads both.

`comments` holds the pull request's conversation comments, oldest first, as
`[{user, body, created_at}]`: the comments `gh pr comment` and `gh pr close --comment` write.
Inline review comments are not included. `unverified_commits` counts the pull request's commits
whose `commit.verification.verified` is not `true`, a commit with no verification included.

| Limit | Value |
|---|---|
| Comments read | 1,000: ten pages of 100; a further page is read only after a full one |
| Commits counted | 250, GitHub's own limit for this list: three pages of 100 |
| Check runs read | The first 30, GitHub's default page |
| Commit statuses read | The first 100 contexts, from one page |

If any page of comments or commits fails, the whole part is missing. A page that answers 200 with
something other than a list counts as an empty page.

`mergeable_state` needs no extra permission and summarises what the checks mean for merging:

| `mergeable_state` | Means |
|---|---|
| `clean` | Mergeable, and its checks pass |
| `unstable` | Mergeable, but a check is not passing |
| `blocked` | The merge is blocked, for example by a required check or review |
| `dirty` | The merge commit cannot be created cleanly |
| `behind` | The head branch is out of date with the base |
| `draft` | The pull request is a draft |
| `has_hooks` | Mergeable, its checks pass, and the repo has pre-receive hooks |
| `unknown` | GitHub has not determined it yet; ask again shortly |

## Pull requests on an upstream

A capsule that works on a fork can open a pull request on the repository it forked from, and
follow it. Pin the fork as `repo` and name the other repository in `pr_upstream`:

```yaml
config:
  config_version: 1
  repo: forker/widgets           # the fork: every op, as the other config: keys allow
  pr_upstream: acme/widgets      # the upstream: the ops below, and nothing else
```

A call targets the upstream with `repo: "acme/widgets"`, in any case. A call without `repo` is for
the pinned repo.

A pull request or workflow run is **ours** when its head repo is the pinned repo, ignoring case.
One with no head repo, as from a deleted fork, is not ours.

| Op with `repo` = upstream | Behaviour |
|---|---|
| `pr_create` | Allowed, only from a branch of the pinned repo |
| `pr_view` | Allowed for ours, check results included |
| `pr_edit` | Allowed for ours |
| `pr_list` | Allowed, returns only ours |
| `run_list` | Allowed, returns only runs that are ours |
| `run_jobs`, `job_log` | Allowed only for a run that is ours |
| Every other op | Refused with `operation_not_allowed` before anything is sent |

`allow_merge`, `allow_close_pr`, `allow_delete_branch` and `allow_rerun` apply to the pinned repo
only. No `config:` key and no input field changes what the upstream allows. The tool sends two
kinds of write there: `POST /pulls`, and `PATCH /pulls/{n}` after it read that pull request and
found it ours. It never merges, closes or comments on a pull request of the upstream. It does not
bring the fork up to date with the upstream: `fetch` is refused there.

### Publishing to the upstream

`title`, `body` and `body_file` publish text to a repository you may not own, and `body_file`
publishes a file from the work folder byte for byte. `pr_footer` applies there too.

### The head branch

`head` is a branch of the pinned repo, as `<branch>` or `<pinned owner>:<branch>`. Anything else
is refused before anything is sent: another owner or `owner/name` before the colon is
`repo_not_allowed`, and a branch name git would refuse is `invalid_input`. The `head` filter of
`pr_list` takes the same two forms.

The tool sends `head` as `<pinned owner>:<branch>`. When one owner holds both repos it also sends
`head_repo`, as `owner/name`: without it GitHub takes the upstream's own branch of that name, and
a bare repo name, as GitHub's documentation describes, is answered with HTTP 422 (checked against
GitHub on 2026-12-27). The tool then checks the head repo of the pull request GitHub opened. If it
is not the pinned repo, the call fails with `head_mismatch`, naming the pull request: it exists,
and a person has to close it.

When one owner holds both repos, GitHub's `head` filter does not find the pinned repo's branches,
so `pr_list` sends no `head` there and matches the branch name itself, case included, within the
pages it reads.

### What the upstream ops send and return

| Op | Requests, under `/repos/{upstream}` | Difference from a pinned-repo call |
|---|---|---|
| `pr_create` | `POST /pulls` | `head_mismatch` when the pull request's head is elsewhere |
| `pr_view` | `GET /pulls/{n}`, then the same five kinds of request | A pull request that is not ours is refused after the first |
| `pr_edit` | `GET /pulls/{n}`, then `PATCH /pulls/{n}` | One more read; a `body_file` is read before it |
| `pr_list` | `GET /pulls?…&per_page=100&page={page}`, with no `head` when one owner holds both repos | Reads until a page is not full, at most 10 pages. `complete` is `false` when page 10 was full. A failed page fails the call |
| `run_list` | `GET /actions/runs?head_sha={sha}&per_page=100` | `total_count` counts our runs only, and the summary says how many others were left out. `complete` is `false` when GitHub holds more runs for the commit than it sent |
| `run_jobs` | `GET /actions/runs/{run_id}`, then `GET /actions/runs/{run_id}/jobs?filter=latest&per_page=100` | One more read |
| `job_log` | `GET /actions/jobs/{job_id}`, `GET /actions/runs/{run_id}`, `GET /actions/jobs/{job_id}/logs`, then the log download | Two more reads |

A refusal of a pull request or run that is not ours holds only the number or id the call gave and
the two repo names. Nothing read from it reaches a result, except the count `run_list` gives.

### Runs of a pull request

`run_list` shows a run only when GitHub reports the pinned repo as its head repo. A `pull_request`
run and a `pull_request_target` run of a fork's pull request both report the fork (checked on
2026-12-27, where GitHub had blocked the `pull_request_target` run before it started a job). A run
GitHub reports with another head repo is not listed: an `issue_comment` run reports the upstream
itself. `pr_view`'s `checks` is read from the head
commit and is not filtered by head repo.

A run with `status: completed` and `conclusion: action_required` is waiting for a maintainer of
the upstream to approve it. It has no jobs until then.

### The token for an upstream

The credential is the pinned owner's (see [One token per owner](#one-token-per-owner)), and it has
to work on both repos.

| Upstream | Token |
|---|---|
| Owned by the pinned repo's owner | A fine-grained token that covers both repos |
| A public repo of an owner or organization you are not a member of | GitHub does not support a fine-grained token for this. A classic token with `public_repo` is likely to be needed |
| A private repo of another owner | A fine-grained token covers one owner only. A classic token with `repo` is likely to be needed |

A classic token reaches every repo its account can write to, so the tool's own checks are the main
limit on what a capsule can do with it.

## Branches

| Op | Does |
|---|---|
| `branch_view` | Reads one branch's tip: `git ls-remote origin refs/heads/<branch>`, the repo's default branch when `branch` is omitted |
| `branch_delete` | Deletes one branch of the pinned repo, if `allow_delete_branch` allows it, and reports the SHA it held |

`branch_view` returns `{branch, exists, head_sha}`. A branch that does not exist is
`exists: false` with `head_sha: null`, not a failure. `branch_view`, `branch_delete`, `push` and
`fetch` read a branch the same way, by exactly its name: GitHub answers
`GET /repos/{repo}/git/refs/heads/feat` with every branch `feat` is a prefix of (`feature`,
`feature-x`) when `feat` itself does not exist, and that answer reads as absent.

`branch_delete` never deletes the repo's default branch, whatever `config:` says:
`allow_delete_branch` and `allow_push_default_branch` together do not allow it. The tool reads the
repo first (`GET /repos/{repo}`), compares the branch with its default branch ignoring case, and
refuses a match with `operation_not_allowed` before it reads or deletes anything. It then reads
the branch (`GET /repos/{repo}/git/refs/heads/{branch}`). A branch that does not exist is
`deleted: false` with `head_sha: null`, not an error. Otherwise the tool sends `DELETE
/repos/{repo}/git/refs/heads/{branch}` with no body. A branch deleted between the read and the
`DELETE` (GitHub's 422 "Reference does not exist") is `deleted: false` with the SHA read.

## Commit identity

With `commit_identity` set, a `pr_merge` using `merge` or `squash` no longer asks GitHub's merge
endpoint to make the commit. The tool builds the commit itself through GitHub's Git Data API:
its author and committer are the configured identity, its message carries the `merge_trailer`,
and its tree is the merge GitHub already computed for the pull request. The tool then
fast-forwards the base branch to that commit, and GitHub records the pull request as merged. A
`rebase`, and every merge when `commit_identity` is unset, goes to GitHub's merge endpoint with
the same requests and the same result as without the key.

| What GitHub records | `commit_identity` unset | `commit_identity` set |
|---|---|---|
| The `merge` or `squash` commit `pr_merge` makes | Made by GitHub's merge endpoint: GitHub picks the author (the merging account or the PR's author), GitHub is the committer and signs it | Author and committer are the configured identity. The commit is unsigned |
| The `merge_trailer` co-author line | On a GitHub-made merge or squash commit | On the tool-built commit |
| Commits from a `rebase` merge | GitHub's rebase: the authors are kept and GitHub is the committer | Unchanged: the identity does not apply |
| Commits `push` uploads | Byte-identical to the local commits, with whoever made them as author and committer | Unchanged: `push` never rewrites a commit |
| The pull request's opener (`pr_create`) | Token owner | Token owner |
| Who merged the pull request, and who pushed each ref update | Token owner | Token owner |

Why the identity covers exactly those commits:

- **GitHub's REST merge endpoint** takes only `commit_title`, `commit_message`, `sha` and
  `merge_method`, with no author or committer, so through it only the trailer can be set. It
  stays the path when `commit_identity` is unset.
- **GraphQL `mergePullRequest`'s `authorEmail`** picks among the merging account's own verified
  addresses. It cannot credit another account and sets neither a name nor a committer.
- **Rewriting commits on `push`** would change every SHA and break `push`'s promise that the
  remote branch lands on the identical local SHA. A push-time check refusing other authors'
  commits creates no commit and would refuse branches carrying other people's work.
- **A tool-built Git Data commit** (`POST /git/commits` accepts any author and committer),
  placed on the base by a fast-forward, is what the tool does. GitHub marks a pull request
  merged once its head is reachable from its base.

The requests, after the `allow_merge` and `merge_methods` gates:

| Step | `merge` | `squash` |
|---|---|---|
| 1 | `GET /repos/{repo}/pulls/{n}` | same |
| 2 | `GET /repos/{repo}/git/commits/{merge_commit_sha}`: GitHub's test merge, whose parents must be the base tip and the PR head | same |
| 3 | `POST /repos/{repo}/git/commits` `{message, tree, parents: [base tip, head], author, committer}` | same, with `parents: [base tip]` |
| 4 | `PATCH /repos/{repo}/git/refs/heads/{base}` `{sha, force: false}` | `GET /repos/{repo}/git/refs/heads/{head}`: must still be the PR head |
| 5 | | `PATCH /repos/{repo}/git/refs/heads/{head}` `{sha, force: true}`: the head branch now holds the squashed commit, so it stays reachable and GitHub shows the PR merged, not closed |
| 6 | | `PATCH /repos/{repo}/git/refs/heads/{base}` `{sha, force: false}` |

`author` and `committer` are both `{name, email}` with no `date`, so GitHub stamps the current
time. The message is the caller's `message` when it gave one. Otherwise a merge reads
`Merge pull request #{n} from {owner}/{head}`, a blank line and the PR title, and a squash reads
`{title} (#{n})`, a blank line and the PR body (left out when blank). The `merge_trailer` joins
it by the rules above.

| Failure | `error_kind` | Sent |
|---|---|---|
| The PR is not open | `not_mergeable` | 1 |
| The PR's head branch is not in the pinned repo | `repo_not_allowed` | 1 |
| The PR's head is not `expected_head_sha` | `head_moved` | 1 |
| GitHub is still computing mergeability (run `pr_merge` again in a few seconds) | `not_mergeable` | 1 |
| GitHub reports the PR not mergeable | `not_mergeable` | 1 |
| The PR has no `merge_commit_sha`, or a squash's PR has no `base.repo.default_branch` | `response_invalid` | 1 |
| A squash whose head branch is the repo's default branch | `operation_not_allowed` | 1 |
| GitHub's test merge is out of date: not exactly two parents, or the second is not the head (run `pr_merge` again) | `conflict` | 2 |
| The commit or ref read fails, or GitHub refuses to create the commit | by HTTP status | 2, 3 or 4 |
| A squash's head branch no longer holds the PR head | `head_moved` | 4 |
| GitHub refuses the head branch update; the base is not touched | by HTTP status | 5 |
| The base moved since GitHub computed the merge (HTTP 422, "not a fast forward"); nothing was merged | `conflict` | 4 or 6 |
| Any other refused base update, such as branch protection. The message ends `; a protected base branch refuses a commit this tool builds itself — unset commit_identity to let GitHub merge as the token owner` | by HTTP status, with `http_status` and `errors` | 4 or 6 |

No ref is written until the commit exists. A squash failure after step 5 adds `head_sha`, the
squashed commit the PR's head branch now holds, with the same change as before. A squash
`conflict` says so and says to retry with `expected_head_sha` set to it.

## CI runs and logs

Four ops read the pinned repo's GitHub Actions and rerun its failed jobs. Each sends one request
through the call's route, the gateway or `api_url`. `job_log` then follows one redirect to
GitHub's log storage.

| Op | Request | Output (`data`, besides `ok: true`) |
|---|---|---|
| `run_list` | `GET /repos/{repo}/actions/runs?head_sha={head_sha}&per_page=100` | `head_sha`, `total_count` (GitHub's count of every run for the commit), and `runs`, newest first and at most 100: `[{id, name, workflow_id, event, status, conclusion, head_sha, head_branch, run_attempt, url, created_at, updated_at}]`. `conclusion` is `null` until a run completes, and `url` is the run's page on GitHub |
| `run_jobs` | `GET /repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100` | `run_id`, `total_count`, and `jobs`, the jobs of the run's latest attempt, at most 100: `[{id, name, status, conclusion, started_at, completed_at, url, failed_steps}]`. `failed_steps` is `[{number, name, conclusion}]` for each step that ended `failure`, `timed_out` or `cancelled`, and `[]` when none did |
| `job_log` | `GET /repos/{repo}/actions/jobs/{job_id}/logs`, then one `GET` of the log host GitHub redirects to | `job_id`, `log`, `truncated`, `lines_total`, `lines_returned`, `bytes_total`, `log_host` |
| `run_rerun_failed` | `POST /repos/{repo}/actions/runs/{run_id}/rerun-failed-jobs` with the body `{}` | `run_id`, `rerun_requested: true`. GitHub reruns the run's failed jobs and the jobs that depend on them, as a new attempt of the same run. Refused with `operation_not_allowed`, before anything is sent, unless `config:` sets `allow_rerun: true` |

On [`pr_upstream`](#pull-requests-on-an-upstream), `run_list` lists only our runs, `run_jobs`
first reads `GET /repos/{repo}/actions/runs/{run_id}`, `job_log` first reads
`GET /repos/{repo}/actions/jobs/{job_id}` and then that job's run, and `run_rerun_failed` is
refused.

A typical loop: `run_list` with the pushed commit's SHA until every run's `status` is
`completed`, `run_jobs` on a run whose `conclusion` is `failure`, `job_log` on a job with
`failed_steps`, then `run_rerun_failed` once the cause is fixed or found to be a flake.

### How job_log cuts a log

| Limit | Value |
|---|---|
| `tail_lines` default | 500 |
| `tail_lines` range | 1 to 5000; any other value is `invalid_input` (`0`, like every empty value, reads as absent) |
| `log` size | At most 65536 bytes, its marker line included |
| Bytes held from a download | The last 1048576 (1 MiB). A longer log is still read to its end, and counted |

The tool removes terminal codes from the log, then cuts it:

1. It splits the log into lines and keeps the last `tail_lines`.
2. It drops lines from the front until the text, marker line included, is at most 65536 bytes.
3. If one line alone is over that size, it keeps the end of that line, cut on a UTF-8 character
   boundary.
4. If anything was cut, `log` starts with one marker line, and `truncated` is `true`.

The marker line reads:

```text
[tool-github: 1500 lines cut, showing the last 500 of 2000 lines]
```

When one line was shortened, it adds `; the first line shown is cut to its last <N> bytes`
before the `]`. `lines_total` counts the whole log, not only the 1 MiB held: one line per
newline, plus one for a last line with no newline after it. `lines_returned` counts the lines in
`log`, the marker not included. `bytes_total` is the whole log's length in bytes. When the
download holds only the end of a longer log, its first, partial line is dropped.

GitHub's runner writes colour codes into its logs. The tool removes:

- a UTF-8 byte order mark at the start of the log
- CSI sequences: `ESC [`, parameter bytes 0x30–0x3F, intermediate bytes 0x20–0x2F, and a final
  byte 0x40–0x7E (colours, bold, cursor moves)
- OSC sequences: `ESC ]` up to BEL or `ESC \` (window titles, hyperlinks), or to the end of
  the line when neither comes first
- any other `ESC` sequence of `ESC`, intermediate bytes 0x20–0x2F, and one byte 0x30–0x7E
- a lone `ESC`

A `\r` before a `\n` is dropped, and bytes that are not valid UTF-8 read as U+FFFD, so
neither stops the log from being read. No newline is ever removed.

### Where the log comes from

GitHub answers the log request with a `302` whose `Location` is a signed URL on its results
storage, valid for about a minute. On 2026-12-17 that was
`https://productionresultssa<N>.blob.core.windows.net/actions-results/…?<signed query>`. murmur's
credential gateway returns the redirect to the tool and never sends the token to its
`Location`. The tool follows that one redirect itself, outside the gateway:

| Rule | Behaviour |
|---|---|
| Headers sent | Only `user-agent: tool-github`. Never the token, an `authorization` header or a GitHub header, on either route |
| Followed | An absolute `https://` `Location`, or `http://` to `127.0.0.1`, `localhost` or `[::1]` |
| Refused with `response_invalid`, nothing downloaded | A missing or relative `Location`, `http://` to any other host, userinfo (`user:password@`), any other scheme, no host, a malformed host or port, or a query or fragment before any path |
| Another redirect | Never followed: a `3xx` from the log host is `upstream_error` |
| In a result | Only `log_host`: the scheme and host, plus the port when it is not the default. The signed URL's path and query never appear in any result, summary or failure |
| A log in GitHub's own reply | Used as the log, stripped and cut the same way, with `log_host: null` and no download |

The download is checked against the entry's `capabilities.network.allow`, as murmur checks every
request that does not go to the gateway.

### Granting the log host

List each storage host in the tool-github entry's `capabilities.network.allow` and in the
capsule-wide `capabilities.network.allow`. The capsule-wide list is the ceiling the entry is
clamped to: an entry host the ceiling lacks is dropped, with `W-SEC-007`.

```yaml
capabilities:
  network:
    allow:
      - https://productionresultssa0.blob.core.windows.net
      - https://productionresultssa1.blob.core.windows.net
      # … one line for each account number
artifacts:
  - name: murmur/tool-github
    version: 0.19.0
    runtime: tool
    gateway:
      endpoint: https://api.github.com
      api_key: ${GITHUB_TOKEN}
    capabilities:
      network:
        allow:
          - https://productionresultssa0.blob.core.windows.net
          - https://productionresultssa1.blob.core.windows.net
          # … the same list
    config:
      config_version: 1
      repo: owner/name
```

murmur matches allow-list hosts exactly: it has no wildcard or suffix form. The account number
`<N>` changes from run to run. On 2026-12-17, 40 runs of one repo used 20 different values
between 0 and 32. This prints a starting list for 0 to 39, which is not a guarantee:

```bash
for n in $(seq 0 39); do echo "      - https://productionresultssa$n.blob.core.windows.net"; done
```

A host that is missing fails with `log_host_not_allowed`, with `log_host` set to that host and a
message that names both lists to add it to:

```text
murmur refused the job log download from https://productionresultssa7.blob.core.windows.net:
GitHub keeps job logs on that host, and it is not in this entry's network allow-list. Add
https://productionresultssa7.blob.core.windows.net to the tool-github entry's
capabilities.network.allow and to the capsule's capabilities.network.allow; murmur matches hosts
exactly, so each log host GitHub redirects to needs its own entry
```

What the grant widens, and what it does not:

| | Effect |
|---|---|
| GitHub API calls | Unchanged: they still go only through the gateway (or, with `owners`, to `api_url`) |
| The storage hosts | Receive no token. Each log can be read only through the signed URL GitHub hands out, which expires in about a minute |
| Other entries | An entry that declares its own `network.allow` gains nothing. A tool entry with none inherits the capsule-wide list, so it can reach the storage hosts too |
| The capsule ceiling | The capsule-wide list now names the storage hosts, so anything the ceiling governs can reach them, capsule shell commands included |

## Input

`{"op": …, …}`. Every op also takes `repo`, the pinned repo the call is for, as `owner/name`. It
matches a pinned repo in any case and resolves to the pinned spelling. It is required when
`config:` pins more than one repo, and optional with one, where a call without it works as in
0.11.0. It also names [`pr_upstream`](#pull-requests-on-an-upstream), in any case, for the ops
allowed there. A `repo` that is neither pinned nor `pr_upstream` is `repo_not_allowed`, and a
missing one with several pinned is `invalid_input`; neither sends anything.

A field set to `""`, `0`, `false` or `null` counts as absent, so a model that
fills every schema property on every call, as OpenAI's strict function calling does, sends the
same request as one that sends only the op's own fields. No field gives one of those values
a meaning of its own: every boolean defaults to `false`, an empty `branch` is the default
branch, an empty `method` is the first of `merge_methods`, `depth: 0` fetches every commit, an
empty `expected_remote_sha` pushes without a lease, and `number: 0` is refused as a missing
`number` (on `fetch`, it is absent). A field that does not belong to the op and holds any other
value is `invalid_input`, and the message names the op and the fields it takes:

```text
'title' is not a field of pr_view; pr_view takes number, repo
```

An unknown `op` is `invalid_input` with a message listing every op. `repo_path`, on `push` and
`fetch`, is the local repository's directory relative to the workdir, `.` by default.

| Op | Fields |
|---|---|
| `push` | `head_sha` (40 hex, required), `remote_branch` (required), `repo_path`, `force`, `expected_remote_sha` (40 hex; forty zeros for a branch that must not exist) |
| `fetch` | `repo_path`, `branch` or `number` (never both), `remote`, `depth` (a positive integer) |
| `branch_view` | `branch` |
| `pr_create` | `title` (required), `head` (required), `base` (required), `body` or `body_file`, `draft` |
| `pr_edit` | `number` (required), and at least one of `title`, `body`, `body_file` (`body` and `body_file` never together) |
| `pr_view` | `number` (required) |
| `pr_list` | `state` (`open`, `closed` or `all`), `head`, `base` |
| `pr_merge` | `number` (required), `expected_head_sha` (40 hex, required), `method`, `message` |
| `run_list` | `head_sha` (40 hex, required) |
| `run_jobs` | `run_id` (required) |
| `job_log` | `job_id` (required), `tail_lines` (1 to 5000, default 500) |
| `run_rerun_failed` | `run_id` (required) |
| `pr_close` | `number` (required), `comment` (posted as given before the close) |
| `branch_delete` | `branch` (required; a valid git branch name) |
| `pr_enqueue` | `number` (required), `expected_head_sha` (40 hex, required) |

## Output

A success returns `data` as compact JSON with `"ok": true`:

| Op | Fields |
|---|---|
| `push` | `remote_branch`, `head_sha`, `created` (the branch was new), `previous_sha` (the branch's tip before the push, or `null` when created), `objects_uploaded` |
| `fetch` | `branch` (or `number` for a pull request), `remote_ref`, `head_sha`, `previous_sha` (the ref's earlier value, or `null`), `objects_written` |
| `branch_view` | `branch`, `exists`, `head_sha` (`null` when the branch does not exist) |
| `pr_create` | `number`, `url`, `head_sha`; with `body_file`, also `body_file`, `body_bytes`, `body_verified: true` |
| `pr_edit` | `number`, `url`, `head_sha`, `state`; with `body_file`, also `body_file`, `body_bytes`, `body_verified: true` |
| `pr_view` | `number`, `state` (GitHub's `open` or `closed`), `merged` (`true` when GitHub records a merge time), `merged_at` (GitHub's timestamp, or `null`), `title`, `body` (`""` when the PR has none), `url`, `head_ref`, `base_ref`, `draft`, `mergeable` (`true`, `false` or `null`), `mergeable_state` (a string, or `null`), `head_sha`, `reviews` (`[{user, state}]`, or `null`), `checks` (`[{name, kind, status, conclusion}]`, `kind` being `check_run` or `status`; `null` only when neither part was read), `comments` (`[{user, body, created_at}]`, oldest first, or `null`), `unverified_commits` (a count, or `null`), `missing` (always present, `[]` when complete) |
| `pr_list` | `prs`: `[{number, state, title, head_ref, base_ref, head_sha, merged, merged_at, url}]` |
| `pr_merge` | `merged`, `merge_sha`, `trailer` (the trailer line sent, or `null`), `identity` (`{name, email}`; present only when `commit_identity` is configured, and `null` for a rebase) |
| `run_list` | `head_sha`, `total_count`, `runs`: `[{id, name, workflow_id, event, status, conclusion, head_sha, head_branch, run_attempt, url, created_at, updated_at}]` |
| `run_jobs` | `run_id`, `total_count`, `jobs`: `[{id, name, status, conclusion, started_at, completed_at, url, failed_steps}]`, each `failed_steps` entry `{number, name, conclusion}` |
| `job_log` | `job_id`, `log` (the log text, cut as in [How job_log cuts a log](#how-job_log-cuts-a-log)), `truncated`, `lines_total`, `lines_returned`, `bytes_total`, `log_host` (the log's origin, or `null` when GitHub's reply held the log) |
| `run_rerun_failed` | `run_id`, `rerun_requested: true` |
| `pr_close` | `number`, `url`, `state`, `head_ref`, `head_sha`, `already_closed` (`true` when the pull request was already closed and nothing was written), `comment_url` (the posted comment's URL, or `null`) |
| `branch_delete` | `branch`, `deleted` (`false` when there was no such branch), `head_sha` (the SHA the branch held, or `null` when there was none) |
| `pr_enqueue` | `number`, `url`, `head_sha`, `queued: true`, `position`, `queue_state` (GitHub's `MergeQueueEntryState`: `QUEUED`, `AWAITING_CHECKS`, `MERGEABLE`, `LOCKED` or `UNMERGEABLE`), `enqueued_at` |

On [`pr_upstream`](#pull-requests-on-an-upstream), two outputs differ:

- `pr_list` adds `complete`: `true` when every page of the upstream's pull requests was read, and
  `false` when the tenth page was full.
- `run_list` adds `complete`: `false` when GitHub's count for the commit is above the number of
  runs in its reply. Its `total_count` is the number of runs listed, ours only, not GitHub's count.

## Errors

A failure returns `data` as compact JSON, `{"ok": false, "error_kind": …, "message": …}`.
`invalid_input` has `status: failed`; every other kind has `status: error`. A failure read from
GitHub's HTTP status (`upstream_*`, `not_found`, `rate_limited`) adds `http_status`, except
`fetch`'s missing-branch `not_found`.

When GitHub explains a refusal with an `errors` list, a failure that carries `http_status` also
carries that list, and `message` and the summary name each entry. A pull request whose `head`
GitHub cannot read reads `GitHub answered HTTP 422: Validation Failed (head: invalid)`, with
`"errors": [{"code": "invalid", "field": "head", "resource": "PullRequest"}]`. The list never
changes `error_kind`. The `conflict`, `head_moved` and `not_mergeable` failures carry no list.

`conflict`, `head_moved` and `not_mergeable` also come from the newer ops: `pr_close` of a merged
pull request is `conflict`; `pr_enqueue` of a closed or merged pull request is `conflict`, of one
whose head moved is `head_moved` (adding `expected_head_sha` and `head_sha`), and of one GitHub
will not queue is `not_mergeable`. Its `upstream_forbidden` and `not_found` read from a GraphQL
`errors` list come with HTTP 200, so they carry no `http_status` or `request` record. A
`pr_close` that fails after its comment was posted adds `comment_url`.

`remote_moved` (a push whose `expected_remote_sha` the branch does not hold) adds `remote_sha`
and `expected_remote_sha`. A `fetch` into a folder with no repository is `repo_unreadable`, and
its message gives the [clone recipe](#cloning-without-a-clone-op).

A `squash` with `commit_identity` set that fails after it rewrote the PR's head branch adds
`head_sha`: the squashed commit the head branch now holds.

`head_mismatch` (`pr_create` on `pr_upstream`) adds `number` and `url`.

`body_mismatch` adds `number`, `url`, `body_file`, `sent_bytes`, `stored_bytes` and
`first_difference`.

A `job_log` failure at the log host (`log_host_not_allowed`, and an `upstream_error` or
`transport_error` from the download) adds `log_host`, and an answer from the log host adds its
`http_status`. None of these carries a `request` record or the log host's body.

### The request record

Every failure caused by a GitHub answer of HTTP 400 or more adds `request`, a record of the
request that answer replied to. That covers the `upstream_*`, `not_found` and `rate_limited`
failures, `conflict`, `head_moved` and `not_mergeable` read from a GitHub status, and a
`response_invalid` whose 400-or-more body is not JSON.

| Key | Type | Value |
|---|---|---|
| `method` | string | `GET`, `POST`, `PATCH` or `PUT` |
| `path` | string | The path and query as sent, starting with `/`. Never the gateway address or `api_url` |
| `credential` | string | `gateway`, or the name of the variable whose token the request carried |
| `status` | integer | GitHub's HTTP status; equal to `http_status` whenever both are present |
| `github_message` | string or `null` | GitHub's top-level `message`, cut to 1,000 characters with `…`; `null` when absent or the body is not JSON |
| `errors` | list | The same sanitized list as the top-level `errors`; absent when there is none |
| `errors_omitted` | integer | Present only when more than 10 entries survived sanitizing |
| `body` | string or `null` | The request body sent, cut to at most 4,096 bytes on a UTF-8 character boundary; `null` for a request with no body |
| `body_bytes` | integer | The full length of the body sent; `0` with none |
| `body_truncated` | boolean | Whether `body` was cut |

The record never holds a header or a token. These carry no record: a success, `pr_view`'s
`missing` entries, failures found before sending (`invalid_input`, `config_invalid`,
`repo_not_allowed`, `operation_not_allowed`, `credential_missing`, `gateway_missing`,
`repo_unreadable`, `body_file` refusals), a redirect, a `transport_error`, a
`response_invalid` on a 2xx or a redirect, and every failure at `job_log`'s log host.

The record reaches the session trace inside the call's `tool_call.output`, which murmur writes
only under `trace.capture: content`. Under the default `meta`, murmur's `network_request` lines
carry the method, host, status and body hashes, but never a path or a body.

| Rule | Behaviour |
|---|---|
| Kept from an object entry | `resource`, `field`, `code` and `message`, each only when its value is a string. Every other key is dropped, including `value`, where GitHub can echo a submitted value |
| Kept from a string entry | The string |
| Dropped | An object with none of the four keys as a string, and any entry that is neither an object nor a string |
| Count | The first 10 kept entries. When more are kept, `errors_omitted` holds the count of the rest and the summary ends `; +<count> more` |
| Length | Each kept string is cut to 200 characters, with `…` appended when cut |
| How an entry reads | `<label>: <detail>`, or whichever of the two exists. The label is `field`, else `resource`. The detail is `code`, followed by ` (<message>)` when there is a `message`; when the code is `custom` or absent, the detail is `message` |
| No list | When `errors` is absent, empty, not a list, or has no kept entry, `message` reads `GitHub answered HTTP <status>: <GitHub's message>` and `data` has no `errors` or `errors_omitted` key |

| `error_kind` | When |
|---|---|
| `invalid_input` | The input breaks a rule above (an unusable `body_file` included), or the push meets a signed commit GitHub lacks or a gitlink |
| `config_invalid` | `config:` is missing or breaks a rule above |
| `gateway_missing` | The entry has no `gateway:`, and `config:` sets no `owners` |
| `credential_missing` | The call's repo owner has no token: `owners` maps it to a variable that is unset, empty or blank in the tool's environment, or `owners` is set, does not list it, and the entry has no `gateway:`. The message names the owner, and the variable when there is one. Nothing is sent |
| `repo_not_allowed` | The call's `repo` is neither pinned nor `pr_upstream`, `pr_create`'s `head` names a fork outside the call's repo, or a `commit_identity` merge's head branch is outside it. On `pr_upstream`: a `head` that is not a branch of the pinned repo, or a pull request, run or job that is not ours |
| `repo_unreadable` | The local repository has no objects directory, uses alternates, has an unpaired pack, a pack set over 256 MiB, or lacks or cannot decode an object the operation needs |
| `repo_unwritable` | `fetch` could not write an object or `.git/shallow`, or update the remote-tracking ref |
| `operation_not_allowed` | A `config:` gate refuses the call, and the message names the key to set: merging or queueing, a merge method, force-pushing, pushing the default branch, rerunning failed jobs, closing a pull request, or deleting a branch. Also deleting the default branch, whatever `config:` says, a fetch over 10,000 commits, and an op `pr_upstream` does not allow, which no `config:` key changes |
| `conflict` | A non-fast-forward push without `force`, GitHub refused the ref update, or a `commit_identity` merge found GitHub's test merge out of date or the base moved |
| `not_mergeable` | GitHub answered the merge with HTTP 405, or a `commit_identity` merge found the PR not open or not (yet) mergeable |
| `head_moved` | GitHub answered the merge with HTTP 409, a `commit_identity` merge found the PR head or head branch no longer at `expected_head_sha`, or `pr_enqueue` found a head other than `expected_head_sha`. The message says to read the current head with `pr_view` and pass it as `expected_head_sha` |
| `upstream_unauthorized` | HTTP 401 |
| `upstream_forbidden` | HTTP 403 that is not a rate limit |
| `not_found` | HTTP 404 where the operation needed the resource, `fetch` of a branch the repo lacks, or HTTP 410 for a job log that expired or was deleted |
| `rate_limited` | HTTP 429, or a 403 whose message names a rate limit. The tool never sleeps or retries |
| `upstream_error` | Any other non-2xx, or any 3xx: the tool never follows a redirect, except `job_log`'s one redirect to the log host. A non-2xx answer from the log host, a redirect from it included |
| `transport_error` | The request could not be sent, including when the runtime denies it, or the log download failed for a reason other than murmur's refusal |
| `response_invalid` | A body that is not JSON or lacks a field, an object whose SHA differs from the one expected, or a job-log redirect whose `Location` the tool does not follow |
| `log_host_not_allowed` | murmur refused `job_log`'s download because the log host is not in the entry's effective `capabilities.network.allow`. `log_host` names the host; add it to the entry's list and the capsule's (see [Granting the log host](#granting-the-log-host)) |
| `body_mismatch` | The pull request was opened or edited from `body_file`, but the body GitHub's reply holds is not byte for byte the body sent. The PR exists; retry with `pr_edit`, and do not merge it until a retry returns `body_verified: true` |
| `head_mismatch` | `pr_create` on `pr_upstream` opened a pull request whose head is not in the pinned repo. It exists; a person has to close it, because the tool cannot |
| `remote_moved` | A push's `expected_remote_sha` is not what the branch holds, at the tool's read or at GitHub's compare-and-swap. Adds `remote_sha` and `expected_remote_sha`; the branch did not move. Read it again with `branch_view` before retrying |

Configuration, input, the call's repo and its credential (the gateway, or the owner's variable)
are checked, in that order, before any request.

## Changes from the predecessor tool 0.2.0

This tool is ported from a predecessor GitHub tool at version 0.2.0. The ops, their input fields, the output fields, the
`config:` key names, the `error_kind` values and the gateway contract are unchanged, so a capsule
moves by changing the artifact name.

| Change | Predecessor 0.2.0 | tool-github |
|---|---|---|
| PR footer | `pr_footer` was a boolean, on by default: every PR body got a fixed product footer | `pr_footer` is the line to append. Unset or `false` sends the body untouched. `true` is `config_invalid` |
| Merge trailer | `merge_trailer` was a boolean, on by default: every merge and squash got a fixed product `Co-authored-by:` trailer, except a squash of a PR the product's own bot account opened | `merge_trailer` is the trailer line to append. Unset or `false` sends none. `true`, or a line that is not `Key: value`, is `config_invalid`. Who opened the PR does not matter |
| Names | The description, error messages and the versioned `User-Agent` named the predecessor product | Every name is `tool-github`. The `gateway_missing` message names "the tool-github entry", and the `User-Agent` is `tool-github` with no version |
| Unknown `op` message | Listed `push, pr_create, pr_view, pr_list, pr_merge` | Also lists `fetch` |
| Empty input fields | Every field outside the op's own list was `invalid_input`, empty or not, so a model that sends every schema property on every call could not make a single call. An empty `branch` was `invalid_input`, `number: 0` was sent to GitHub, and `body: ""` or `message: ""` was sent as an empty string | A field set to `""`, `0`, `false` or `null` counts as absent, for every op. An empty `branch` is the default branch, `number: 0` is `invalid_input` ("\"number\" is required"), and an empty `body` or `message` is not sent. A foreign field with any other value is still `invalid_input` |

Not changed:

- `config_version` stays `1`. A config that sets only `config_version`, `repo`, `allow_merge` and
  `merge_methods` parses unchanged. A config that relied on the old default footer or trailer
  gets neither until it sets the line.
- The pack budget stays 256 MiB.
- Every refusal keeps its kind and fires at the same point, before the first upload: alternates,
  an unmatched pack, an oversized pack set, a signed commit GitHub lacks, a gitlink, a
  non-fast-forward without `force`, `force` without `allow_force_push`, the default branch
  without `allow_push_default_branch`, a fork `head`, the merge gates, `head_moved` (409),
  `not_mergeable` (405), and the HTTP status map.

## Development

| Item | Location |
|---|---|
| Transport | `wasm_tool` in `src/lib.rs`: requests over `wasi:http` to the gateway or `api_url`, one at a time or a batch with up to 16 in flight, `job_log`'s one download, and the crate's only environment reads |
| Direct-route header | `authorization_header` in `src/lib.rs`, the only function that puts a token in a header |
| Everything else | Host-testable modules that take their inputs as parameters: `config`, `input`, `ops`, `github`, `footer`, `trailer`, `log` (the job-log tail buffer, terminal-code stripping and cut), and the object store and push planner under `git/` |

| Suite | Proves |
|---|---|
| unit tests (`src/`) | config, input, footer and trailer rules, the object reader and push planner, and source invariants: environment reads limited to the two `MURMUR_*` variables and the owner lookup, the token header built in one function, no GitHub host outside one constant, no predecessor-product name |
| `tests/ops_scenarios.rs` | every op and `error_kind` against a recording fake, including a fake GitHub that recomputes real git ids |
| `tests/readme_tables.rs` | this README's `## Output` rows, `pr_view` permission table and `missing` table name every key, `field` and `needs` the code emits, taken from running the ops against a fake; `## Token permissions` has a row for every op the parser accepts |
| `tests/definition_budget.rs` | what the model is sent: the `murmur.yaml` description stays within 200 cl100k tokens and names every op in `input::OPS`, the `op` enum is `OPS`, and each property description is one line of at most 100 characters sharing no run of five words with the description. `-- --nocapture` prints the measured chars and tokens |
| `tests/ci_runs.rs` | `run_list`, `run_jobs`, `job_log` and `run_rerun_failed` against a fake that records every request and download: the redirect rules, the cut, `log_host_not_allowed`, and the `allow_rerun` gate |
| `tests/owner_credentials.rs` | per-owner routing and credentials, `credential_missing`, redaction, the `request` record, and repo choice, against a fake that records each request's route |
| `tests/pr_upstream.rs` | `pr_upstream`: its config rules, which ops the upstream allows, the head branch, `head_mismatch`, pull requests and runs that are not ours, the paged `pr_list`, the pinned owner's credential, and pinned-repo calls unchanged, against a fake that records every request and download |
| `tests/fetch.rs` | fetch writes verified loose objects and the remote-tracking ref |
| `tests/fetch_shallow.rs` | fetch into a `git clone --depth` a few commits behind takes exactly what `git rev-list --objects` names, merges, side branches forking below the boundary, a tip below the boundary and a retry after a failed write included, and leaves `git fsck --connectivity-only` clean. Builds its repositories with the system `git` at test time |
| `tests/board_git_calls.rs` | each host git call's replacement against a fake GitHub serving a `git`-built repository: `branch_view` and the exact branch read, `fetch` by `number` (a fork's included), the push lease (`remote_moved` at the read and from GitHub's compare-and-swap, forty zeros, the force and default-branch guards), and `depth` compared against a real `git clone --depth`, with `git fsck` clean |
| `tests/pack_reading.rs` | push reads checked-in, `git`-built packs, including a cross-pack `REF_DELTA` |
| `tests/shallow_clone.rs` | a commit on a `git clone --depth 1` lands the identical SHA, as from a full clone; a shallow tip whose parent GitHub lacks is `repo_unreadable`. Builds its repositories with the system `git` at test time |
| `tests/wasm_component.rs` | the compiled component under Wasmtime: headers, no credential header on gateway requests, `job_log` following a redirect to a second server with no token and streaming a 3 MiB log, a refused log host, `gateway_missing`, the footer, packs read through WASI, `body_file` read through WASI for `pr_create` and `pr_edit`, a `commit_identity` squash's six requests, the upstream's allowed and refused calls, per-owner routing with the request record, a fetch with several requests in flight through a slow fake, `branch_view`, and a push lease that holds and one that is stale. Two `#[ignore]`d tests time a fetch: through the slow fake, and from GitHub itself into a clone named by `TOOL_GITHUB_LIVE_CLONE` with a token in `TOOL_GITHUB_LIVE_TOKEN` |
| `tests/mur_run_gateway.rs` (`#[ignore]`d) | under a real `mur run`, the runtime attaches the token to the tool's requests and it appears nowhere in the session; with `owners`, the env token goes directly to `api_url`, the other owner's through the gateway, and a refusal's record reaches the trace; a granted log host serves `job_log` without the token, and an ungranted one is `log_host_not_allowed` with no connection made |

```bash
cargo test -p tool-github
MUR_BIN=/path/to/mur cargo test -p tool-github --test mur_run_gateway -- --ignored
```
