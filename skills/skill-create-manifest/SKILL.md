---
name: skill-create-manifest
description: "Write, review or fix a murmur.yaml for a Murmur capsule or for a Murmur tool, driver or hook artifact, from a plain-language description: the complete manifest schema (artifacts, capabilities, lifecycle, context, inference, observability, deploy), the auth: block that declares the credential an artifact needs and the build lints that check it, worked examples, least-privilege guidance, and how to find published artifacts in MAP with what each entry needs beyond it. Use when creating or editing a murmur.yaml, declaring how an artifact authenticates, choosing artifacts or capability grants for a capsule, or fixing a manifest that mur refuses."
metadata:
  version: "0.27.0"
---
# Murmur Manifest (`murmur.yaml`) — Complete Schema Reference

This skill is for any agent asked to write, review or fix a Murmur `murmur.yaml`: Claude Code,
Cursor, an agent inside a Murmur capsule, or any other agent that reads Agent Skills. It teaches
you to generate a valid `murmur.yaml` for a Murmur capsule, or for a Murmur tool, driver or hook
artifact, from a plain-language task description.

`murmur.yaml` has two contexts:

- **Artifact manifest** — used by `mur build` to package a tool, driver or hook into a `.mur.zip`
  artifact. Requires `name`, `version`, and `runtime` at the top level. A skill artifact has no
  `murmur.yaml`: its name, description and version are in its `SKILL.md` front block (§2).
- **Capsule manifest** — used by `mur run` to launch an agent session. Requires only `name` and
  `version`; the `runtime` field is optional at the capsule level but include `runtime: tool` so
  that `mur build` can also validate the manifest.

**Always include `runtime: tool` at the top level of a capsule manifest.** This lets the manifest
pass `mur build` for syntax validation while remaining fully functional with `mur run`.

---

## 1. Top-Level Fields

| Field | Type | Required | Default | Description |
|---|---|---|---|---|
| `name` | string | yes | — | Unique artifact/capsule identifier, kebab-case |
| `version` | string | yes | — | Semver string, quoted: `"0.1.0"` |
| `runtime` | string | yes* | — | Artifact runtime type (see §2). Use `tool` for capsules. |
| `description` | string | no | — | Human-readable description of purpose |

*Required by `mur build`. `mur run` does not require it at the capsule level.

A top-level `mur_version` key is refused with `E-MAN-003`. To pin the `mur` release a deployment
installs, write it as `deploy.mur_version` (§7b).

---

## 2. Runtime Values

The `runtime:` field declares how the artifact behaves at runtime.

### `tool`

Agent-callable tool. Appears in the model's tool inventory. Every tool is a WASM component; the artifact's own `murmur.yaml` declares
`implementation: wasm`.

In the **capsule `artifacts:` block**, always use `runtime: tool` for tools. Any other value is
refused:

```
murmur.yaml: use 'runtime: tool'; implementation is declared in the artifact's own manifest
```

### `driver`

Inference driver, implemented as a WASM component. The runtime calls it to process LLM requests.
Hidden from the agent tool list. Referenced in the `inference.driver.artifact` field.

### `hook`

Event-triggered observer, implemented as a WASM component. The runtime calls it at lifecycle
points (session start/end, after each inference turn, after each tool call, etc.). Hidden from
the agent. Declared in the capsule `artifacts:` block with `runtime: hook`.

### `skill`

Documentation artifact — no binary or WASM component. A skill follows the Agent Skills standard
(agentskills.io): a folder named for the skill, holding a file named exactly `SKILL.md` that opens
with a front block, then the body the agent receives:

```markdown
---
name: code-review-conventions
description: "Project PR review conventions: what to check and how to report it. Use when reviewing a pull request."
metadata:
  version: "1.0.0"
---
# Code Review Conventions

Group findings by severity — see references/severity-levels.md.
```

| Front block key | Rule | Used for |
|---|---|---|
| `name` | 1–64 lowercase letters, digits and `-`; no `-` at the start or end, no `--`; equal to the folder's name | The artifact name |
| `description` | Non-empty, at most 1024 characters | The skill's summary to the model |
| `metadata.version` | A semver string, quoted: `"1.0.0"` | The artifact version; needed by `mur build` only |

Every other key (`license`, `compatibility`, `allowed-tools`, other `metadata` entries) is left
untouched. The front block is YAML: quote a value that holds `: `, or the build refuses the block
as invalid YAML. Files beside `SKILL.md`, such as `references/severity-levels.md`, are packed at
their path relative to the folder. **A skill folder holds no `murmur.yaml`**: the front block is
where the skill's name, description and version live.

`mur build <folder>` packs the folder. The artifact holds the folder's files plus a `murmur.yaml`
generated from the front block (`name`, `version`, `runtime: skill`, `description`) and
`murmur-build.json`. A root `skill.md`, `Skill.md` or any other casing of `SKILL.md`, a
`murmur.yaml` beside `SKILL.md`, or a broken front block rule is refused with `E-BLD-009`, and no
artifact is written. A skill artifact built by an earlier `mur`, holding a lowercase `skill.md`, is
refused by `mur install`, `mur publish` and a launch with `E-REG-017`; rebuild it from a `SKILL.md`
folder.

Every skill is also offered to the model as a tool with no input parameters: calling it by name
returns the body of its `SKILL.md`, without the front block. The one exception is the skill named
in `inference.system_prompt_artifact` (§7): its body is read once at launch, bound as the system
prompt, and not offered as a tool. No other skill content enters the system prompt.

---

## 2a. Auth Block — How an Artifact Authenticates

A tool, driver or hook manifest declares the credential the artifact needs in a top-level `auth:`
block. `mur build` checks the block and packs it into the `.mur.zip`, where `mur install`, a person
or an agent reads what to supply. The runtime never reads it.

- Write `auth:` whenever the manifest has `upstream_auth:`.
- When the artifact needs no credential, write `auth: { requirement: none }`. Never leave the block
  out because the answer is none: a manifest without `auth:` has declared nothing, and a reader
  cannot tell it from one that needs a key.
- A skill has no `murmur.yaml`, so it has no `auth:`. A capsule manifest never carries `auth:`: it
  binds the credential on the artifact's `artifacts:` entry with `gateway:` (§7).

| Field | Rule |
|---|---|
| `requirement` | `required`; `optional`, for an artifact that works without a credential and does more with one; or `none`. Under `none` the block has no `methods` key, not even `methods: []` |
| `methods` | Under `required` or `optional`, a non-empty list. Any one method satisfies the requirement |
| `kind` | `api_key`, a static key; `oauth2`, an OAuth 2.0 access token; `env_token`, a token the artifact reads from its own environment. `api_key` and `oauth2` need `upstream_auth:` beside `auth:`; `env_token` does not |
| `credential` | The name of the variable that holds the credential, never the credential itself: upper case, digits and `_`, starting with a letter (`^[A-Z][A-Z0-9_]*$`). Required on `api_key` and `oauth2` |
| `endpoint` | The upstream the credential is for, as an `https://` URL (`http://` only to `127.0.0.1`, `[::1]` or `localhost`), with no user info, query or fragment |
| `scopes` | `oauth2` only. The list of scopes the token must grant |
| `expires` | `oauth2` only. `true` when the token expires and has to be replaced while the capsule runs |
| `supplied_by` | `oauth2` only. Who supplies the token: `controller`, or `gateway`, which requires `authorize_url` and `token_url` |
| `authorize_url` | `oauth2` with `supplied_by: gateway` only, and required there. The provider's sign-in page, as an `https://` URL with a host and no user info, query, fragment, whitespace, control character or backslash; `http://`, loopback included, is refused |
| `token_url` | As `authorize_url`: the provider's token endpoint |
| `authorize_params` | `oauth2` with `supplied_by: gateway` only, optional. Extra parameters of the sign-in request, as a mapping. Keys are lower-case letters and `_`, and none of `client_id`, `redirect_uri`, `response_type`, `scope`, `state`, `code_challenge` or `code_challenge_method`. Values are strings with no control character: quote a number or a boolean |

A method may also carry a `note` of at most 200 characters; any other key is refused.

`upstream_auth:` sits beside `auth:` and says how the key is attached: a `header` and a `value`
template holding `{key}`, such as `Authorization` and `"Bearer {key}"`. See
[`upstream_auth:`](https://docs.murmur.nexus/reference/manifest/#upstream-auth).

Each block below goes in the artifact's own `murmur.yaml`, after `name`, `version` and `runtime`
(and, for a tool, `implementation: wasm` and `requires_files:`, a list naming its `.wasm` file, such
as `[tool.wasm]`).

An API key:

```yaml
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
auth:
  requirement: required
  methods:
    - kind: api_key
      credential: TAVILY_API_KEY
      endpoint: https://api.tavily.com
```

An OAuth token a controller supplies while the capsule runs:

```yaml
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
auth:
  requirement: required
  methods:
    - kind: oauth2
      credential: GOOGLE_CALENDAR_TOKEN
      endpoint: https://www.googleapis.com
      scopes: [https://www.googleapis.com/auth/calendar.readonly]
      expires: true
      supplied_by: controller
```

With `supplied_by: gateway`, Murmur keeps the token fresh: the person signs in once with
`mur auth login`, and the credential gateway refreshes the token itself. The method says where the
provider's sign in happens, in `authorize_url`, `token_url` and, if the provider needs them,
`authorize_params`. `supplied_by: controller`, or no `supplied_by`, refuses all three fields.
`scopes` must hold no space for `mur auth login` to adopt the method. The manifest never holds a
client id or a client secret: the person supplies the client id when they sign in.

An OAuth token Murmur's gateway supplies, after the person signs in once:

```yaml
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
auth:
  requirement: required
  methods:
    - kind: oauth2
      credential: GOOGLE_CALENDAR_TOKEN
      endpoint: https://www.googleapis.com
      scopes: [https://www.googleapis.com/auth/calendar.readonly]
      expires: true
      supplied_by: gateway
      authorize_url: https://accounts.google.com/o/oauth2/v2/auth
      token_url: https://oauth2.googleapis.com/token
      authorize_params: { access_type: offline, prompt: consent }
```

No credential:

```yaml
auth:
  requirement: none
```

`mur build` checks the block and its pairing with `upstream_auth:`. A correct block adds nothing to
the build's output:

| Code | When | Fix |
|---|---|---|
| [`E-BLD-010`](https://docs.murmur.nexus/reference/diagnostics/#e-bld-010) | The block is malformed; the message names the field. Nothing is written | Correct the named field |
| [`E-BLD-010`](https://docs.murmur.nexus/reference/diagnostics/#e-bld-010) | A `supplied_by: gateway` method without `authorize_url` or `token_url`; any of `authorize_url`, `token_url` or `authorize_params` on a `supplied_by: controller` method or one with no `supplied_by`; a URL that is not `https://` with a host, loopback included, or holds user info, a query, a fragment, whitespace, a control character or a backslash; an `authorize_params` key that is not lower-case letters and `_`, or is one of the reserved keys; a value that is not a string, or holds a control character. The message names the field and never echoes its value. Nothing is written | Correct the named field |
| [`E-BLD-011`](https://docs.murmur.nexus/reference/diagnostics/#e-bld-011) | An `api_key` or `oauth2` method, a `supplied_by: gateway` one included, under `required` or `optional`, and no `upstream_auth:`. Nothing is written | Add `upstream_auth:`, or use `kind: env_token` if the artifact reads the token from its own environment |
| [`W-BLD-004`](https://docs.murmur.nexus/reference/diagnostics/#w-bld-004) | `upstream_auth:` and no `auth:`. The build completes | Add the `auth:` block |

These checks are in a `mur` built from murmur commit `6fed06fa` or later. An older `mur` builds
every one of these cases without a word, so a clean build with it proves nothing about the block.
`mur install` prints the declared credential from commit `6f881a1b` on. The gateway fields,
`authorize_url`, `token_url` and `authorize_params`, and the `mur auth login` command need a `mur`
built from murmur commit `6532f433` or later. That commit is in no murmur release yet, so only a
`mur` built from murmur's `main` has them. A `mur` from `6fed06fa` but older than `6532f433` refuses
`authorize_url` as an unknown key of the method, with `E-BLD-010`.

**Never handle the credential itself.** Do not ask the person for a key or token, and never write
one into any file: not the manifest, a config file, a task or a chat log. The block names a
variable; the person stores the value themselves. Tell them the exact command, with `<key>` left
for them to fill in:

```bash
mur config set -g credentials.TAVILY_API_KEY <key>
```

A token a controller supplies (`supplied_by: controller`) is not stored that way: the controller
hands it to the running capsule with `mur control secret <NAME>`, and the capsule's manifest lists
the name in its top-level `control.secrets`.

A token Murmur's gateway supplies (`supplied_by: gateway`) is not stored that way either. The
person registers an app with the provider, then signs in once, themselves, in their own terminal,
with `<client id>` left for them to fill in:

```bash
mur auth login <NAME> --artifact <scope>/<name> --client-id <client id>
```

`mur install` prints the same command for the artifact. The person runs it in the folder where the
artifact was installed, such as the capsule's: `--artifact` looks in that folder's
`.murmur/artifacts/` and in the global store only, and anywhere else stops with `E-AUTH-006`. Never ask for the client secret, a token or
an authorization code, and never run the sign in for the person: it is their consent, given at the
provider in their own browser. A provider that also requires a client secret, as Google does, has
the person store it in their own config as a `${NAME}` reference, as
[How to sign in to an OAuth credential](https://docs.murmur.nexus/how-to/sign-in-to-an-oauth-credential/)
shows. A capsule using this method lists no `control.secrets`.

The full field list, and what the operator of a capsule writes for each case, are in
[How to declare how an artifact authenticates](https://docs.murmur.nexus/how-to/declare-artifact-auth/).

---

## 3. Artifacts Block

Declares the dependencies a capsule needs. Each entry names an artifact by its full name, gives
its version on a separate `version:` key, and states its runtime type. `mur install` fetches every
entry into the project store.

```yaml
artifacts:
  - name: murmur/tool-read
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-write
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-edit
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-find
    version: "0.7.0"
    runtime: tool

  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver

  - name: murmur/hook-debug
    version: "0.10.0"
    runtime: hook
    capabilities:
      filesystem:
        records: true          # hook-debug.jsonl goes in the records directory (§4.3a)

  - name: murmur/skill-create-manifest
    version: "0.27.0"
    runtime: skill
```

**Names are `<scope>/<name>`.** The scope says where the artifact comes from:

| Scope | Artifacts | Example |
|---|---|---|
| `murmur` | The artifacts Murmur publishes, from `murmur-nexus/murmur-artifacts`; MAP lists them (§10) | `murmur/tool-read` |
| `local` | An artifact installed from a `.mur.zip` file (`mur install ./x.mur.zip`) or by `mur publish` | `local/my-tool` |

A bare name such as `tool-read` is refused with `E-MAN-003`, with a hint naming the scoped
forms. The bare part is the tool name the model calls, so two entries may not share one. An entry
that declares `source:` is the one exception: it takes the bare name.

**Version pinning:** Always specify an exact version string on `version:`, never inside the name.
Semver ranges are not supported. The runtime resolves the exact version or fails with a clear
error.

**Valid `runtime` values in the artifacts block:** `tool`, `driver`, `hook`, `skill`.
Any other value is rejected; a tool uses `tool`.

---

## 4. Capabilities Block

Capabilities control what the capsule agent is allowed to do. Omit a capability entirely to deny
it — the runtime does not grant it if it is not declared.

### 4.1 Shell Capabilities

Grants the agent access to named binaries via the `murmur:shell/execute` interface.
The `allow` list must be non-empty if the `shell:` block is present.

```yaml
capabilities:
  shell:
    allow:
      - bash
      - git
      - make
```

Optional sub-fields:

```yaml
capabilities:
  shell:
    allow:
      - bash
    strip_env:
      - "*_TOKEN"        # glob pattern — strip matching env vars from subprocess env
      - SECRET_KEY
    baseline_env:
      - SSH_AUTH_SOCK    # names of env vars to pass through to subprocesses
      - GOPATH
```

### 4.2 Network Capabilities

Grants the agent (and tool artifacts) outbound network access to listed hosts/URLs.
Exact string matching — prefix the entry with `https://` or `http://` as appropriate.

```yaml
capabilities:
  network:
    allow:
      - https://github.com
      - https://pypi.org
      - http://127.0.0.1:8080
```

**Do not list the inference endpoint in `network.allow`.** The provider's URL goes on the driver's
`gateway.endpoint` (§7), which is the grant for the driver's requests; an allow-list entry naming
it warns `W-SEC-025`.

### 4.3 Filesystem Capabilities

Declares the path scope accessible to the capsule's filesystem operations.
`scope` is resolved relative to the capsule workdir at runtime.

```yaml
capabilities:
  filesystem:
    scope: ./sandbox     # restrict to workdir/sandbox/
```

Omit `filesystem:` to use the default workdir scope. Use `.` to allow the full workdir.
This block does not reach hooks — see §4.3a.

### 4.3a Hook Capabilities

A hook gets no filesystem and no network by default, and the capsule-wide `capabilities:` block
does not reach it. Grant each hook what it needs under `capabilities:` on **that hook's own
`artifacts:` entry**. A `capabilities:` key inside a hook artifact's bundled `murmur.yaml` is
ignored.

| Grant | For | Murmur artifacts |
|---|---|---|
| `filesystem.records: true` | A hook that writes a score or log. Its current directory becomes the session records directory's `hooks/`, read-write. | `murmur/hook-eval`, `murmur/hook-debug`, `murmur/hook-regression-verifier` |
| `filesystem.scope` | A hook that reads project files. The named workdir directory becomes its current directory. | `murmur/hook-diff-summary` |
| `conversation.read: true` | A hook that reads the capsule's conversation record. | `murmur/hook-memory` |
| `task_io.read: true` | A hook that reads the task's input text and the agent's result text. It grants a host import, `murmur:task-io/read`, not a directory. An ungranted hook still loads and runs, and every read returns `not-granted`. Recognized only on a `runtime: hook` entry. | `murmur/hook-memory`, optionally, for relevance selection instead of recency |
| `network.allow` | A hook that exports to an endpoint. List the same host as `observability.otel_endpoint`. | `murmur/hook-grafana`, `murmur/hook-eval`'s OTel export |

```yaml
artifacts:
  - name: murmur/hook-eval
    version: "0.11.0"
    runtime: hook
    capabilities:
      filesystem:
        records: true          # eval.jsonl goes beside the session's trace
      network:
        allow:
          - http://localhost:4318   # only for OTel export

  - name: murmur/hook-debug
    version: "0.10.0"
    runtime: hook
    capabilities:
      filesystem:
        records: true
```

`murmur/hook-diff-summary` snapshots every file `tool-write` and `tool-edit` touch, so its entry is granted
`filesystem.scope: "."`. Do not give a scoring or logging hook `scope` instead of `records`: it
would write into the work folder, where the capsule's commands can edit the file and `mur eval`
does not look.

`filesystem.records: true` fails with `E-MAN-003` when it is declared beside `filesystem.scope`
on the same entry, on an entry that is not `runtime: hook`, or in the capsule-wide
`capabilities:` block.

**The records directory.** Every record the runtime keeps about a session is in
`~/.murmur/records/<workdir root>/<session-id>/`, where `<workdir root>` is the `--workdir`
directory, otherwise `<manifest-dir>/workdir`. A shell command sees it as `$MURMUR_RECORDS_DIR`.
This is the layout of `mur` 0.7.0 or later. The directory is read-only to the capsule's own
commands and kept after the session ends.

| Path | Holds |
|---|---|
| `trace.jsonl` | The session's trace |
| `blobs/` | Large trace payloads, by content hash |
| `logs/` | `bootstrap.log`, `otel.log`, and `hook-<name>.log` for errors the runtime catches from a hook |
| `completion.json` | A delegated child's outcome |
| `hooks/` | The current directory of every hook granted `filesystem.records: true` |

`mur eval` reads `hooks/eval.jsonl` from each session's records directory.

### 4.4 Mur Capabilities (planned — post-MVP)

Grants the agent access to the `mur` CLI for registry and capsule management operations.
Not yet parsed from the manifest; will be declared as:

```yaml
capabilities:
  mur:
    - list
    - pull
    - run
```

### 4.5 Spawn Capabilities (requires mur-roost)

Grants the capsule permission to spawn named sub-capsules via the mur-roost daemon.
`allow` lists the full names, `<scope>/<name>`, of the capsules it may spawn, and it is the only
key in this block. A bare name is refused with `E-MAN-003`.

```yaml
capabilities:
  spawn:
    allow:
      - local/worker-capsule-a
      - local/worker-capsule-b
```

**Note:** `mur run` parses this block and reports it under `spawn allow` in
`mur run --explain-scope`, but the spawning itself goes through the mur-roost daemon: roost reads
the parent capsule's own `capabilities.spawn.allow` as the per-job allowlist, so a capsule can
only spawn names its own manifest lists. Whether each spawned worker gets an isolated job root is
a roost daemon setting (`--scoped`), not a manifest key.

---

## 5. Lifecycle Block

Controls how the capsule accepts and processes tasks.

| Field | Type | Default | Description |
|---|---|---|---|
| `task_acceptance` | `none` \| `single` \| `queue` | `single` | `none`: reject all tasks. `single`: accept one task, block until done. `queue`: accept tasks into a queue; process one at a time. |
| `after_task` | `exit` \| `sleep` | `exit` | `exit`: terminate after task completes. `sleep`: stay alive waiting for the next task. |
| `queue_depth` | integer | `1` | Max queued tasks when `task_acceptance: queue`. |
| `input_timeout_secs` | integer | — (wait forever) | Seconds to wait for HITL input before failing the task with `input-timeout`. |

```yaml
lifecycle:
  task_acceptance: single
  after_task: exit

# Persistent agent that queues work:
lifecycle:
  task_acceptance: queue
  after_task: sleep
  queue_depth: 5
  input_timeout_secs: 300
```

**Match `task_acceptance` to the actual usage pattern:**
- `single` for one-shot CLI-driven tasks (`mur run --task task.md`)
- `queue` for long-running agents that receive tasks from an orchestrator or API

---

## 6. Context Block

Controls context budget and output truncation.

```yaml
context:
  max_tokens: 100000     # context window; compaction fires at the threshold fraction of the input budget cut from it
```

| Field | Type | Default | Description |
|---|---|---|---|
| `max_tokens` | integer > 0 | the `context_window` the driver's `models:` table declares for the model; with neither, there is no window, compaction does not run and no seed budget applies | The context window. Compaction fires when usage reaches `inference.compaction.threshold` × the input budget, `min(max_input_tokens, window − output cap)`, where `max_input_tokens` is the driver's input ceiling for the model, when it declares one. |

**Runtime-enforced truncation limits** (set by the runtime, not yet manifest fields):
- `context.max_tool_output`: max tokens for a tool-result `data` field before truncation
  (runtime default: 8192 tokens). Truncated output is written to the session log.
- `context.max_shell_output`: max tokens for shell stdout/stderr before truncation
  (runtime default: 4096 tokens).

---

## 7. Inference Block

Configures the LLM inference connection. Required for any capsule that runs an agent loop.

The provider's URL and key are not written here. They go on the driver's own `artifacts:` entry as
a `gateway:` block: the runtime holds the key and attaches it to every request the driver makes,
so the driver never sees it.

```yaml
artifacts:
  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver
    gateway:
      endpoint: https://api.anthropic.com
      api_key: ${ANTHROPIC_API_KEY}

inference:
  model: claude-opus-4-8
  driver:
    artifact: murmur/driver-anthropic
```

| Field | Type | Required | Description |
|---|---|---|---|
| `model` | string | yes | Model identifier string passed to the driver |
| `effort` | string | no | The provider's own effort word, sent unchanged to the driver. `mur run` refuses a value the driver's `murmur.yaml` does not declare for the model (`E-RUN-070`). Needs murmur 0.16.0 or later |
| `thinking` | `enabled` / `disabled` | no | Whether the model thinks, sent to the driver; refused like `effort` when the driver does not declare the value for the model |
| `driver.artifact` | string | yes | Full name, `<scope>/<name>`, of an `artifacts:` entry with `runtime: driver`, e.g. `murmur/driver-anthropic`. That entry must carry `gateway:` |
| `driver.config` | mapping | no | Driver-specific configuration passed as JSON. Each driver reads its own keys, and most refuse any other (§10) |
| `system_prompt` | string | no | Inline system prompt. |
| `system_prompt_file` | string | no | Path to a `.md` file loaded as the system prompt. |
| `system_prompt_artifact` | string | no | The `name`, as written, of a declared `artifacts:` entry whose content is read once at launch and bound as the system prompt. That entry is a skill by default; any other entry must declare `prompt_payload: true`, or the launch fails with `E-MAN-003`. The bound skill is not offered as a tool. |
| `compaction.threshold` | float (0,1] | no | Fraction of the input budget at which compaction fires. Default: 0.98. |
| `compaction.model` | string | no | Model for compaction inference. Defaults to the primary model. |

At most one of `system_prompt`, `system_prompt_file` and `system_prompt_artifact` may be set; a
second one fails with `E-MAN-003`.

The compaction hook is not named in this block: declare an `artifacts:` entry with
`runtime: hook` whose artifact binds `on-compaction`, such as `murmur/hook-compact`.

On the driver's `artifacts:` entry:

| Field | Type | Required | Description |
|---|---|---|---|
| `gateway.endpoint` | string | yes | Base URL for the inference API. The driver appends its own request path (e.g. `driver-anthropic` appends `/v1/messages`; `driver-openai` appends `/responses` or `/chat/completions`, by model) — include any version segment the provider requires (e.g. `/v1`) in `endpoint` itself. |
| `gateway.api_key` | string | yes, unless `keyless: true` | The key, as a `${NAME}` credential reference. Never inline a literal key. |
| `gateway.keyless` | boolean | no | `true` declares an upstream that takes no key, such as a local server: requests go out with no credential header. Writing it with `api_key` fails with `E-MAN-003`. A gateway with neither a non-blank `api_key` nor `keyless: true` fails with `E-CAP-018`. |

**`${NAME}` references:** only `${UPPER_SNAKE_CASE}` is a reference; anything else is a literal
value. `mur run` resolves it before the session starts, and fails naming the variable when it
cannot.

**Example with effort:**

```yaml
artifacts:
  - name: murmur/driver-openai
    version: "0.25.0"
    runtime: driver
    gateway:
      endpoint: https://api.openai.com/v1
      api_key: ${OPENAI_API_KEY}

inference:
  model: gpt-5.6-luna
  effort: high
  driver:
    artifact: murmur/driver-openai
```

`driver-openai` accepts only the OpenAI models its README lists, and refuses any other id,
including an OpenAI-compatible provider's. For Z.ai's GLM, use `murmur/driver-zai` with
`gateway.endpoint: https://api.z.ai/api/paas/v4` and `inference.model: glm-5.3`. For GLM 5.3 on
Baseten's Model APIs, use `murmur/driver-baseten` with
`gateway.endpoint: https://inference.baseten.co/v1` and `inference.model: zai-org/GLM-5.3`. Each
driver's `driver.config` keys are in its row in §10.

`murmur/driver-anthropic` 0.26.0, `murmur/driver-openai` 0.25.0, `murmur/driver-deepseek` 0.23.0,
`murmur/driver-xai` 0.5.0, `murmur/driver-moonshotai` 0.22.0, `murmur/driver-zai` 0.13.0,
`murmur/driver-baseten` 0.11.0, `murmur/driver-huggingface` 0.5.0 and `murmur/driver-vllm` 0.3.0,
and so the examples here that use them, need murmur 0.16.0 or later, the first release after v0.15.0:
an older `mur` refuses their manifests. `driver-vllm` is the exception: an older `mur` installs and
runs it, and silently drops `inference.effort` and `inference.thinking`.

---

## 7a. Observability Block

Optional. Enables OTel telemetry emission and eval scoring.

```yaml
observability:
  otel_endpoint: https://tempo.example.com:4318   # OTLP/HTTP endpoint for OTel spans
  eval:
    scorers:
      - type: exit_ok
        name: completed
      - type: max_turns
        name: concise
        max: 20
```

| Field | Type | Required | Description |
|---|---|---|---|
| `otel_endpoint` | string | no | OTLP/HTTP endpoint for span emission. Required when using `hook-grafana`. |
| `eval.scorers` | list | no | Evaluation scorers run by `hook-eval` at session end. |

`murmur/hook-eval`'s `artifacts:` entry needs `capabilities.filesystem.records: true` (§4.3a).

**Eval scorer types:**

| `type` | Fields | Description |
|---|---|---|
| `exit_ok` | `name` | Passes if the task completed without error |
| `max_turns` | `name`, `max` (integer) | Passes if total inference turns ≤ `max` |
| `max_tokens` | `name`, `max` (integer) | Passes if total tokens used ≤ `max` |

Omit `observability:` entirely for capsules that do not emit telemetry or run evaluations.

---

## 7b. Deploy Block

Optional. Settings read by `mur deploy run` alone; `mur run` and `mur doctor` read nothing in it.

```yaml
deploy:
  mur_version: "1.0.0"
```

| Field | Type | Required | Description |
|---|---|---|---|
| `deploy.mur_version` | string | no | The `mur` release `mur deploy run` installs on the target. Default: the version of the `mur` running `mur deploy run`. |

This is the only place a manifest pins a `mur` version. A top-level `mur_version` key is refused
with `E-MAN-003`, whatever its value.

---

## 8. Worked Examples

### Example 1: Minimal Single-Tool Capsule

A capsule that edits files using the four file tools and exits when done.

```yaml
name: notes-editor
version: "0.1.0"
runtime: tool
description: "Simple file editing capsule — reads and writes files, exits on completion"

artifacts:
  - name: murmur/tool-read
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-write
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-edit
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-find
    version: "0.7.0"
    runtime: tool
  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver
    gateway:
      endpoint: https://api.anthropic.com
      api_key: ${ANTHROPIC_API_KEY}

inference:
  model: claude-sonnet-4-6
  driver:
    artifact: murmur/driver-anthropic

lifecycle:
  task_acceptance: single
  after_task: exit

deploy:
  mur_version: "1.0.0"
```

### Example 2: Shell-Capable Coding Capsule

A capsule with shell, git, and the file tools for coding tasks. Grants only the binaries actually needed.

```yaml
name: coding-agent
version: "0.1.0"
runtime: tool
description: "Coding agent with shell, git operations, and file editing"

artifacts:
  - name: murmur/tool-git
    version: "0.10.0"
    runtime: tool
  - name: murmur/tool-read
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-write
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-edit
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-find
    version: "0.7.0"
    runtime: tool
  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver
    gateway:
      endpoint: https://api.anthropic.com
      api_key: ${ANTHROPIC_API_KEY}

capabilities:
  shell:
    allow:
      - bash
      - git                    # tool-git runs git through murmur:process
  network:
    allow:
      - https://github.com

inference:
  model: claude-opus-4-8
  driver:
    artifact: murmur/driver-anthropic

lifecycle:
  task_acceptance: single
  after_task: exit

context:
  max_tokens: 200000
```

### Example 3: Orchestrator Capsule

A capsule that decomposes tasks into parallel sub-capsules using mur-roost.
`spawn.allow` names every sub-capsule it may spawn. It only reads the work folder to plan, so it
takes `tool-read` and `tool-find`; the sub-capsules do the editing.

```yaml
name: orchestrator
version: "0.1.0"
runtime: tool
description: "Orchestrator that spawns sub-capsules for parallel task execution"

artifacts:
  - name: murmur/tool-read
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-find
    version: "0.7.0"
    runtime: tool
  - name: murmur/driver-anthropic
    version: "0.26.0"
    runtime: driver
    gateway:
      endpoint: https://api.anthropic.com
      api_key: ${ANTHROPIC_API_KEY}

capabilities:
  spawn:
    allow:
      - local/worker-capsule

inference:
  model: claude-opus-4-8
  driver:
    artifact: murmur/driver-anthropic

lifecycle:
  task_acceptance: queue
  after_task: sleep
  queue_depth: 10
```

---

## 9. Least-Privilege Guidance

**Do not grant `bash` when only `git` or file access is needed.**
`tool-git` covers git operations as typed tool calls; it needs `git` in `shell.allow`, not `bash`.
`tool-read`, `tool-write`, `tool-edit` and `tool-find` cover reading, writing, editing and
searching files without shell access.
Add `capabilities.shell.allow: [bash]` only when the task genuinely requires arbitrary shell
commands that no structured tool can handle.

**Do not declare network access for local-only workloads.**
Omit `capabilities.network` entirely for capsules that operate only on local files.
For capsules that call external APIs, list only the specific hostnames needed — not `*` or broad ranges.

**Do not over-declare spawn allowlists.**
`capabilities.spawn.allow` must list only the full names (`<scope>/<name>`) of the capsules this
capsule needs to spawn. An empty list or absent block means no spawning is allowed.

**Match `task_acceptance` to the actual usage pattern.**
- `single` (default): one-shot task; capsule exits when done. Correct for `mur run --task task.md`.
- `queue`: persistent agent that accepts tasks from an orchestrator. Requires `after_task: sleep`.
  Do not use `queue` for one-shot tasks — the capsule will not exit and will block the caller.

**Use `${NAME}` references for all secrets, and never handle the value (§2a).**
Never write a key literal in a manifest, a config file, a task or a chat log, and never ask the
person for one. Use `gateway.api_key: ${ANTHROPIC_API_KEY}` on the driver's entry; the person
stores the value themselves with
`mur config set -g credentials.<NAME> <key>`.
A manifest with a literal secret will trigger a build warning.

**Omit optional blocks entirely when not needed.**
`capabilities`, `context`, `lifecycle`, and `observability` are all optional. Omit any block
whose defaults are acceptable — fewer declared capabilities is always safer.

---

## 10. Finding Murmur Artifacts

MAP, the Murmur Artifact Proxy, lists every published artifact in one index,
`https://map.murmur.nexus/facts.json`, generated nightly from the artifact sources. Each entry has
the artifact's scope, name, kind, a one-sentence description, its latest version and earlier
versions, and the `auth` block it declares (§2a) with `snippets`: for each method, the `artifacts:`
entry with its `gateway:`, and the commands that set the credential. Its `grants` lists what the
artifact's own manifest says a capsule must grant. Read it instead of any list written down
elsewhere, which goes stale. `https://map.murmur.nexus/llms.txt` is MAP's guide for agents, and
`mur search <keyword>` searches the same index; a `mur` built from murmur commit `8c187532` or
later also shows each artifact's requirement in an `AUTH` column.

- **The credential.** Read it from the entry's `auth`. An entry with no `auth` has declared
  nothing; never read that as "no credential needed". Hand the person the snippet's command with
  `<key>` left in place, for them to run (§2a).
- **The version.** Pin the exact version `facts.json` lists, or the one `mur list` shows installed.

**What an entry needs beyond MAP.** MAP's `grants` is empty for most artifacts, those that need a
grant included, and MAP does not hold `config:` blocks, the `inference:` settings a driver needs,
observability settings, `control.secrets`, the `mur` WIT level a tool needs, or which artifacts work
together. For the artifacts below, add this to the artifact's entry: MAP's snippet where it has one,
otherwise its `name`, `version` and `runtime`. For an artifact not in this table, read its `grants`
and its own README.

| Artifact | Beyond MAP |
|---|---|
| `murmur/driver-baseten` | `inference.model: zai-org/GLM-5.3` only. `inference.effort` takes `low`, `high` or `max` and `inference.thinking` only `enabled`; `driver.config` takes `replay_reasoning`, and refuses any other key |
| `murmur/driver-claude-code` | `inference.transport: process` and `capabilities.env.allow: [HOME, PATH]`; its entry takes no `gateway:`, as the `claude` CLI authenticates itself |
| `murmur/driver-anthropic` | `inference.effort` and `inference.thinking` take the values its `models:` entry for the model declares, and none on an unlisted model; `driver.config` takes `thinking_budget_tokens` and `beta_features`, and refuses any other key |
| `murmur/driver-deepseek` | `inference.model`: `deepseek-flash` or `deepseek-v4-pro`; any other model is refused. `inference.effort` takes `low`, `high` or `max` and `inference.thinking` `enabled` or `disabled`; `driver.config` takes no key |
| `murmur/driver-huggingface` | `inference.model`: `openai/gpt-oss-120b:groq` or `Qwen/Qwen3.8-27B:cerebras`; any other id is refused. `inference.effort` takes `low`, `medium` or `high`, and `inference.thinking` `enabled`, or also `disabled` on the Qwen model, which refuses `disabled` together with an effort; `driver.config` takes `replay_reasoning` (refused on the Groq model), and refuses any other key |
| `murmur/driver-moonshotai` | `inference.model`: `kimi-k3.1-pro`, `kimi-k3.1-pro-highspeed` or `kimi-k3`, whose `inference.effort` takes `low`, `high` or `max`, or `kimi-k2.7-code`, `kimi-k2.7-code-highspeed` or `kimi-k2.6`, which take no effort (Moonshot retires K2 by the end of December 2026). `inference.thinking` takes `enabled`, and also `disabled` on `kimi-k2.6`; `driver.config` takes `response_format`, and refuses any other key |
| `murmur/driver-openai` | `inference.model`: only an OpenAI model its README lists; any other id, an OpenAI-compatible provider's included, is refused. `inference.effort` and `inference.thinking` take the values its `models:` entry for the model declares; `driver.config` takes `store` and `verbosity`, and refuses any other key |
| `murmur/driver-vllm` | Any `inference.model` the server serves. `inference.effort` takes `minimal`, `low`, `medium`, `high`, `xhigh` or `max` and `inference.thinking` `enabled` or `disabled`, declared for every model under `inference_settings:`; `disabled` with an effort is refused, and so is either setting with `surface: completions`. `driver.config` takes `surface`, `structured_outputs` and `temperature`, and refuses any other key |
| `murmur/driver-xai` | `inference.model`: `grok-4.7`, `grok-4.6` or `grok-build-0.1`; any other model is refused. `inference.effort` takes `low`, `medium`, `high` or `xhigh` on `grok-4.7` and `grok-4.6` and none on `grok-build-0.1`, and `inference.thinking` only `enabled`; `driver.config` takes `response_format`, and refuses any other key |
| `murmur/driver-zai` | `inference.model: glm-5.3` only. `inference.effort` takes `low`, `high` or `max` and `inference.thinking` only `enabled`; `driver.config` takes `replay_reasoning`, and refuses any other key |
| `murmur/hook-compact` | No grants. Declared as a `runtime: hook` entry; it binds `on-compaction`, so `inference:` does not name it (§7) |
| `murmur/hook-debug` | `capabilities.filesystem.records: true` (§4.3a) |
| `murmur/hook-diff-summary` | `capabilities.filesystem.scope: "."`. Pairs with `murmur/tool-write` and `murmur/tool-edit` 0.1.0 or later, whose writes it snapshots |
| `murmur/hook-eval` | `capabilities.filesystem.records: true`; the scorers in `observability.eval.scorers` (§7a); for OTel export, the collector's host in `capabilities.network.allow` |
| `murmur/hook-grafana` | `observability.otel_endpoint` in the capsule manifest, and the same host in its entry's `capabilities.network.allow` |
| `murmur/hook-memory` | `capabilities.conversation.read: true`, and a context window: `context.max_tokens`, or the driver's `models:` entry for the model. `capabilities.task_io.read: true` is optional and selects by relevance instead of recency |
| `murmur/hook-regression-verifier` | `capabilities.filesystem.records: true`; the reopen budget is `lifecycle.max_task_reopens` |
| `murmur/tool-code-coverage` | A repository `murmur/tool-code-graph` has already indexed. `repo_path` and `coverage_dir` are relative to the work folder, or absolute inside a host folder the session opened (read-write for `repo_path`) |
| `murmur/tool-code-graph` | `repo_path` is relative to the work folder, or absolute inside a host folder the session opened; `index_repository` needs that folder read-write |
| `murmur/tool-corpus` | `capabilities.state: {}` on its entry, and a `config:` block (`config_version: 1`) declaring each record type and the JSON Schema its body must satisfy |
| `murmur/tool-git` | A `mur` at WIT level 7 or higher, and `git` in `capabilities.shell.allow`. `fetch`, `pull`, `push` and `clone` also need `sh` there for a remote that is a local path, or, over the network, the remote's host in `capabilities.network.allow` and a `capabilities.shell.interpreter_runtime` grant for `git` naming its remote-helper directory |
| `murmur/tool-github` | A `config:` block with `config_version: 1` and `repo: owner/name`; merging also needs `allow_merge: true` and `merge_methods` there |
| `murmur/tool-google-calendar` | Under a `supplied_by: controller` method: the credential name from its MAP `auth`, listed in the capsule's top-level `control.secrets`, which needs an `inference:` block; a controller supplies the token while the capsule runs (§2a). Under a `supplied_by: gateway` method: nothing beyond MAP's entry, and the person runs MAP's `mur auth login` command themselves (§2a) |
| `murmur/tool-registry-search` | `https://github.com` and `https://release-assets.githubusercontent.com` in `capabilities.network.allow` for the default index; an absolute `index` path opens only inside a host folder the session opened |
| `murmur/tool-report` | `capabilities.state: {}` on its entry; an optional `config:` block closes the deliverable kinds and note stages |
| `murmur/tool-request-input` | `lifecycle.input_timeout_secs`, so the capsule does not wait for a reply forever |

**Using artifacts in a capsule manifest:**

```yaml
artifacts:
  - name: murmur/tool-git
    version: "0.10.0"
    runtime: tool
  - name: murmur/hook-debug
    version: "0.10.0"
    runtime: hook
    capabilities:
      filesystem:
        records: true
```

Always specify an exact `version`. Run `mur list` to see which versions are installed locally, or
`mur install -g murmur/<name>@<version>` to fetch a specific version.

---

## In a Murmur capsule

This section applies only when this skill runs inside a Murmur capsule; an agent anywhere else can
skip it.

Before the agent loop starts, the runtime installs each skill folder to `tools/<name>/` in the
session's runtime directory, with its `SKILL.md` inside. That directory is read-only: the agent
can read the files there and cannot change them. MURMUR.md is in the same directory. MURMUR.md's
`- Runtime directory:` entry gives the directory's path and the name each of the session's tools
opens it by. Its `## Installed Tools` section lists each tool artifact (§2 `tool`), and its
`## Installed Skills` section lists each skill (§2 `skill`).
