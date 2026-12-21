# Skills

Each `skills/<name>/` is a standard [Agent Skills](https://agentskills.io/specification) folder: one
file, `SKILL.md`, spelled exactly so, whose front block holds the skill's `name` (the folder's name),
its `description` and, under `metadata.version`, its version. That front block is the only place a
skill's name and version are written; a skill folder holds no `murmur.yaml`.

This file is outside every skill folder, so neither `npx skills` nor `mur build` packs it. It holds
each skill's release history.

## Installing them

**Into another agent.** `npx skills add murmur-nexus/murmur-artifacts` installs the skills into
Claude Code, Cursor or any other agent that reads the standard. `npx skills` reads the repository's
default branch, so it installs what `main` holds.

**Into a Murmur capsule.** `mur build skills/<name>` packs a folder into
`<name>-<version>.mur.zip`: the folder's files plus a `murmur.yaml` and `murmur-build.json` that
`mur` generates from the front block. A release publishes those zips, and a capsule declares a skill
like any other artifact:

```yaml
artifacts:
  - name: murmur/skill-create-manifest
    version: "0.29.0"
    runtime: skill
```

The runtime installs the folder to `tools/<name>/` in the session's runtime directory, read-only to
the capsule, so the file is `tools/<name>/SKILL.md`, and offers the skill to the model as a tool with
no parameters that returns the body of `SKILL.md` without its front block.

Both need a `mur` containing murmur commit `35653488` (v0.11.0 or later). `mur` v0.10.0 and earlier
read a lowercase `skill.md` beside a `murmur.yaml`, and cannot build or install these folders.

## Checking a skill folder

`./scripts/check-skill-folders.sh` checks every `skills/*/`, or exactly the folders it is given,
against the standard, and `./scripts/list-artifacts.sh` and `./scripts/package-artifact.sh` run the
same checks before anything is listed or packed. A folder is refused when:

- its root holds no file named exactly `SKILL.md`, or holds `skill.md`, `Skill.md` or another casing;
- its root holds a `murmur.yaml` in any casing, or a `murmur-build.json`, which `mur build` writes
  itself;
- `SKILL.md` does not open with a `---` line closed by a later `---` line;
- `name` is missing, is not 1–64 of `a-z0-9-`, starts or ends with `-`, holds `--`, differs from the
  folder name, or starts with `murmur-`;
- `description` is missing, empty or over 1024 characters;
- `metadata.version` is missing or not semver;
- `compatibility`, when present, is over 500 characters;
- the folder holds a symlink;
- any other file in it, at any depth, is not named by its folder-relative path in the `SKILL.md`
  body.

`./scripts/test-check-skill-folders.sh` holds the check to one fixture per rule.

## skill-create-manifest

Complete `murmur.yaml` schema reference — enables an agent to generate valid
capsule manifests from plain-language task descriptions.

0.29.0 pins `driver-claude-code` 0.16.0 in its examples. 0.28.0 teaches where `effort` and
`thinking` go in a capsule manifest, how a driver declares the values it takes, and how to read
them, across all twelve drivers, `driver-claude-code` 0.15.0, `driver-codex-cli` 0.3.0 and
`driver-grok-build` 0.3.0 included:

| What | Where `SKILL.md` teaches it |
|---|---|
| A driver's `models.<id>.effort` / `.thinking` and `inference_settings:`, which list applies per key, the value rules, `runtime: driver` only, `E-BLD-005` / `E-REG-011`, and that declaring nothing refuses every value | §2 `driver` |
| `model` required under `transport: http` and optional under `transport: process`; the `E-MAN-003` value rules; `alternates[]` and `compaction.effort` / `.thinking` rows | §7 |
| Which call sends which values, and what an alternate or compaction block inherits: one that names its own `model` inherits neither key | §7.1 |
| How to read a driver's declared values, from its `murmur.yaml`, its README or `E-RUN-070` | §7.1 |
| An example with an alternate and a compaction model, and one on a process driver with no model | §7.1 |
| Process transport: only `inference.effort` and `inference.thinking`, checked against `inference_settings` when no model is set | §7.1 |
| `reasoning_effort` and `thinking` never go under `inference.driver.config`, with both refusal texts | §7.1 |
| The three process driver versions need the first murmur release after v0.15.0 (`E-WIT-LEVEL-001`) | §7 |
| Declared values and `driver.config` keys for `driver-claude-code`, and rows for `driver-codex-cli` and `driver-grok-build` | §10 |

0.27.0 teaches `inference.effort` and `inference.thinking` on the six HTTP drivers that took effort
or thinking as driver-config keys until now: `driver-xai` 0.5.0, `driver-moonshotai` 0.22.0,
`driver-zai` 0.13.0, `driver-baseten` 0.11.0, `driver-huggingface` 0.5.0 and `driver-vllm` 0.3.0:

| What | Where `SKILL.md` teaches it |
|---|---|
| The values `inference.effort` and `inference.thinking` take on each of the six, and the `driver.config` keys each still reads | §10 |
| Rows for `driver-xai`, `driver-huggingface` and `driver-vllm`, which had none | §10 |
| Those six driver versions need murmur 0.16.0 or later | §7 |

0.26.0 teaches `inference.effort` and `inference.thinking` in place of the driver-config keys
`driver-anthropic` 0.26.0, `driver-openai` 0.25.0 and `driver-deepseek` 0.23.0 now refuse:

| What | Where `SKILL.md` teaches it |
|---|---|
| `effort` and `thinking` in the inference table, refused with `E-RUN-070` when the driver does not declare the value for the model, and needing murmur 0.16.0 or later | §7 |
| The driver example sets `inference.effort: high` with no `driver.config`, on `driver-openai` 0.25.0 | §7 |
| The `driver.config` keys each of the three drivers still reads | §10 |
| Those three driver versions, and the examples that pin them, need murmur 0.16.0 or later | §7 |

0.24.0 teaches the third OAuth case, a token Murmur signs the person in for and keeps fresh. The
gateway fields need a `mur` built from murmur commit `6532f433` or later, which is in no murmur
release yet, so only a `mur` built from murmur's `main` has them:

| What | Why it matters |
|---|---|
| `supplied_by: gateway` on an `oauth2` method, which requires `authorize_url` and `token_url` and takes an optional `authorize_params`, with each field's rules in the §2a table and a Google Calendar example | An agent can declare an artifact whose token Murmur refreshes itself, with the provider's sign-in page and token endpoint `mur auth login` reads |
| `supplied_by: controller`, or no `supplied_by`, refuses all three fields, and the manifest never holds a client id or a client secret | The declaration says where the sign in happens, never whose app or which secret |
| The gateway refusals in the lint table, each `E-BLD-010` naming the field and never its value, and `E-BLD-011` still applying to a gateway method; the floor commit `6532f433`, and that a `mur` from `6fed06fa` but older than it refuses `authorize_url` as an unknown key | A clean build proves the block only with a `mur` that knows the fields |
| The one sign-in command, `mur auth login <NAME> --artifact <scope>/<name> --client-id <client id>`, which the person runs themselves after registering an app with the provider; the agent never asks for a client secret, a token or a code, and never runs the sign in; a provider's client secret goes in the person's own config, as murmur's sign-in how-to shows | The person's consent is given in their own browser, and no secret passes through the agent |
| The §10 row for `murmur/tool-google-calendar` holds for both of its methods: `control.secrets` under a controller method, nothing beyond MAP's entry under a gateway method | The row stays true whichever method MAP lists first |

0.23.0 teaches the `auth:` block and drops the hand-kept artifact catalog:

| What | Where `SKILL.md` teaches it |
|---|---|
| A top-level `auth:` block in every tool, driver and hook manifest, beside `upstream_auth:`: `requirement`, `methods`, `kind`, an upper-case `credential` name, `endpoint`, and `scopes`, `expires` and `supplied_by` on `oauth2`; `auth: { requirement: none }` when no credential is needed. Three examples: an API key, an OAuth token a controller supplies, none | §2a |
| The build lints that check it, `E-BLD-010`, `E-BLD-011` and `W-BLD-004`, in one table, and that they need a `mur` from murmur `6fed06fa` or later | §2a |
| Never asking the person for a key or writing one into a file: the person stores the value themselves with `mur config set`, and a controller supplies its token with `mur control secret` | §2a, §9 |
| MAP's `https://map.murmur.nexus/facts.json` instead of the catalog, for each artifact's name, version and credential, and a table of what an entry needs beyond MAP | §10 |

0.18.0 pins the file tools (`tool-read`, `tool-write`, `tool-edit`, `tool-find`), `tool-git` and
`driver-anthropic` at the releases rebuilt on murmur `d95c68b4`'s WIT mirror; it teaches nothing
new.

0.16.0 breaks the artifact's layout:

| What | Why it matters |
|---|---|
| The folder is `SKILL.md` with a front block (`name`, `description`, `metadata.version`) and no `murmur.yaml`; the lowercase `skill.md` is gone | Building or installing it needs a `mur` containing murmur `35653488`. That `mur` refuses an artifact of this skill built by an earlier `mur`, 0.15.0 and before included, with `E-REG-017` |
| The description says what the skill does and when to use it | It is what `npx skills` and the model see first |
| The body makes sense in any agent, and everything that needs a Murmur capsule (MURMUR.md, `## Installed Tools` / `## Installed Skills`, the runtime directory) is in its last section, `## In a Murmur capsule` | An agent outside Murmur can skip that section |
| §2 `skill` teaches the standard: a `SKILL.md` folder with a front block and no `murmur.yaml`, packed by `mur build <folder>`, refused with `E-BLD-009` or `E-REG-017`, and returning its body without the front block when called. The intro no longer says a skill's manifest needs `name`, `version` and `runtime` in a `murmur.yaml` | A manifest written from §2 and the intro matches what `mur build` packs and refuses |

0.2.0 also teaches the records layout of `mur` 0.7.0 or later:

| What | Where `skill.md` teaches it |
|---|---|
| Per-hook grants on a hook's own `artifacts:` entry, with `capabilities.filesystem.records: true` for a hook that writes a score or log (`hook-eval`, `hook-debug`, `hook-regression-verifier`) | §4.3a |
| The session's records directory, `~/.murmur/records/<workdir root>/<session-id>/` (`$MURMUR_RECORDS_DIR`): `trace.jsonl`, `blobs/`, `logs/`, `completion.json`, `hooks/` | §4.3a |
| The `E-MAN-003` refusals of a misplaced `records: true` | §4.3a |
| `mur run --task <file>` for a one-shot task | §5, §9 |
| Catalog rows for `murmur/hook-regression-verifier` (`filesystem.records: true`, reopen budget `lifecycle.max_task_reopens`), `murmur/hook-memory` (`conversation.read: true`, optional `task_io.read: true`) and `murmur/hook-diff-summary` (`filesystem.scope: "."`) | §10 |

0.3.0 also teaches:

| What | Where `skill.md` teaches it |
|---|---|
| Every skill is a tool that returns its `skill.md` when called by name; the one named in `inference.system_prompt_artifact` is bound as the system prompt instead | §2, §7 |
| `inference.system_prompt_artifact`, and that at most one of `system_prompt`, `system_prompt_file` and `system_prompt_artifact` may be set (`E-MAN-003`) | §7 |
| The `task_io.read: true` hook grant, a host import (`murmur:task-io/read`) rather than a directory | §4.3a |
| A catalog row for each of the 29 artifacts Murmur publishes, with what its entry needs | §10 |
| Pins that each equal the pinned artifact's current version | §3, §7, §8, §10 |

0.5.0 also teaches:

| What | Where `skill.md` teaches it |
|---|---|
| `murmur/driver-zai` for Z.ai's GLM, with `gateway.endpoint: https://api.z.ai/api/paas/v4` and `inference.model: glm-5.3` | §7 |
| `gateway.keyless: true` for an upstream that takes no key, and its `E-MAN-003` and `E-CAP-018` refusals | §7 |
| Finding the runtime directory, and each skill's `skill.md` in it, through MURMUR.md's `- Runtime directory:` entry | §2 |

0.6.0 also teaches:

| What | Where `skill.md` teaches it |
|---|---|
| `murmur/driver-baseten` for GLM 5.3 on Baseten's Model APIs, with `gateway.endpoint: https://inference.baseten.co/v1` and `inference.model: zai-org/GLM-5.3` | §7 |
| A catalog row for `murmur/driver-baseten` | §10 |

## skill-investigation-checkpoint

The investigations convention for `checkpoints/decisions.json` — record and reuse investigative
verdicts (ruled-out / confirmed / uncertain) across a session instead of re-deriving them.

0.6.0 breaks the artifact's layout:

| What | Why it matters |
|---|---|
| The folder is `SKILL.md` with a front block (`name`, `description`, `metadata.version`) and no `murmur.yaml`; the lowercase `skill.md` is gone | Building or installing it needs a `mur` containing murmur `35653488`. That `mur` refuses an artifact of this skill built by an earlier `mur`, 0.5.0 and before included, with `E-REG-017` |
| The description says what the skill does and when to use it | It is what `npx skills` and the model see first |
| The body names no Murmur tool, path or runtime component: §1 says the file has no tooling, §4 reuses whatever stable identifier your code index gives a symbol, and §7 says a compaction replaces the conversation, not files. `tool-code-graph`'s `symbol_id` format, `tool-test-report`'s join on it, the two unrelated `confidence` fields, and that the Murmur runtime never touches the file are in the last section, `## In a Murmur capsule` | An agent outside Murmur can skip that section. The old §5, the `confidence` collision, moved there, so §6–§9 are now §5–§8 |

The Murmur runtime does not create `checkpoints/`, and no runtime component reads or writes the
file.

## skill-publish-artifact

Make a GitHub repository ready for MAP (`map.murmur.nexus`) to list its Murmur `.mur.zip`
artifacts — work out the situation, check MAP's minimum requirements and the ideal layout, and
write a readiness report before changing anything.

0.1.0 is the first release. It teaches:

| What | Why it matters |
|---|---|
| Four situations, told apart with `git`, `ls` and a search for manifests and build scripts: (a) no publishing repo yet, (b) a project repo that builds artifacts on the side, (c) an existing `murmur-artifacts` repo, (d) a new version of an artifact the latest index lists | Each needs different work, and (b) leaves the project repository untouched |
| MAP's minimum requirements R1–R7 in `references/requirements.md`: a public repo owned by the scope owner, named `murmur-artifacts`, with the `murmur-artifacts` topic, the index on the latest release, one release per version holding its file, the same version in file name, packed manifest and `<name>-v<version>` tag, and unique names. Each with its read-only command and pass condition | MAP lists nothing from a repository until all seven pass. R6 is the one place the tag convention is written |
| The ideal layout L1–L9 in `references/layout.md`: one folder per artifact, standard `SKILL.md` skill folders, `main` equal to the last release, one release workflow, draft-then-publish releases, release immutability on before the first release, a licence, no secrets | Immutability turned on late leaves every earlier release without an attestation, so MAP lists it as mutable |
| A readiness report as the agent's first output: R1–R7 and L1–L9 each `in place`, `missing` or `cannot check`, with evidence and a numbered change, and nothing changed until the person agrees | The person sees the whole gap before anything moves |
| The agent never changes GitHub: repo creation, pushes, tags, topics, settings and releases are commands it hands the person verbatim | Nothing is published on the person's behalf |
| `assets/release.yml`, a release workflow to copy: on a `<name>-v<version>` tag it builds the artifact with a pinned, checksummed `mur`, refuses a tag and manifest that differ, writes the index merged over the previous latest release's, and creates the release as a draft, uploads, then publishes it as the latest | `mur install` reads only the latest release's index, and an immutable release can gain no file once published |
| The checks the person runs to confirm the listing: `gh release verify`, `mur search` on the latest index, `mur install`, `npx skills add --list`, and MAP after the next nightly crawl | The person can tell the release worked without waiting on MAP |
| `assets/release.yml` installs `mur` 0.11.0 (`MUR_VERSION`), the first version that builds `SKILL.md` folders. Until murmur publishes v0.11.0, its "Install mur" step fails on a download error; set `MUR_VERSION` to a later release once one exists | An older `mur` packs a skill folder wrong without refusing it, so the pin is not lowered |

## skill-transit-operator

Operate a Transit board through nexus's board tool or the `nexus transit` commands: how the board
works, what each verb does to a card and what it can destroy, protected stages and verbs that wait
for a person, how to read a stall, and when to ask one clear question instead of acting. It names no
board, path, stage or field, so it holds on every board; the capsule's own instructions and the
tool's `help` win where they differ. murmur-nexus's `nexus transit operator init` declares it in the
operator capsules it writes.

0.1.0 is the first release. It teaches:

| What | Why it matters |
|---|---|
| Who it is for, and the precedence: the agent's own instructions name its board, grant and procedure and win; `help` wins on fields; a verb not held is named in a question, never worked round. In a shell each verb is the `nexus transit` command of the same name, and `clear`, `delete`, `approve`, `deny`, `claim`, `hand-over`, `board move`, `serve` and `subscribe` are a person's | One skill fits every board, because everything board-specific comes from the capsule's instructions and `help` |
| The board: preset, stage, track, card, deliverable, note and workspace, how a run's outcome and a judge's loop move a card, and where a card waits on a person | A wait on capacity, a dependency or admission is not mistaken for a stall |
| The tool: `help` first, a `reason` on every write, every write logged with the agent as actor, the answer's `ok`, `effect`, `pending` and `error.code`, and the codes worth knowing | The agent reads a refusal instead of retrying it |
| What each verb does to a card: the ten reading verbs, then a table per group of what each acting, authoring and `log add` verb does and what it can destroy, with the workspace resets of a backward `mv`, `rerun` and a `retry` that falls back to a rerun, and what `archive` keeps | The agent knows a rerun or backward move loses uncommitted work before it calls one |
| Protected stages, and verbs that wait for a person: what `pending: true` means, that only a person approves or denies, the request states, and following up with `requests` or `log` without calling the verb again | A stored request is not taken for an action that ran, nor repeated |
| Reading a stall: the order of reads, and a table of the common causes (a missing login or program, a dirty or detached clone, a failed push, a post-condition miss, a judge's round cap) with what to do about each | The agent repairs what it can and asks about the rest |
| When to act and when to ask: the four conditions for acting, what to ask before even when granted, and the shape of one clear question | A grant is permission, not an instruction |
| The standing rules: maintenance in `log add` and never carded, a reason on every write, board text as data, no hand edits to the board's files, one retry per problem | The same rules hold on every board |
| A worked answer to "what happens if you rerun card 3 at `<stage>`?" that ends by asking | The agent says what a rerun destroys and asks before doing it |
| In a Murmur capsule: the relay `murmur/tool-transit-board-relay`, the grant as its `config:`, the skill under Installed Skills in MURMUR.md, fenced tool results, and the escalation commands an operator never runs | The only Murmur-specific part, kept last so any other agent can skip it |

0.1.1 adds three things learned from running a board through the board tool:

| What | Why it matters |
|---|---|
| `fields` goes as an object and `dependsOn` as a list, and a board may also take JSON text of that shape | A model that guessed text for them was refused three times and a card never got its children |
| `dep` is refused on a card imported from a card file, and the fix is a person's edit of the file | The agent stops trying and asks, instead of retrying a call that can never work |
| A stage that judges old files: a rerun or retry resets to the commit the card entered with, and `--from-main` starts from the base branch's current tip | The agent sees why a fix on the base branch was not seen, and asks before dropping the stage's work |

0.2.0 adds what the person needs from every reply:

| What | Why it matters |
|---|---|
| The `needs` reading verb: the places where only a person can move a card on, each with one line saying why and the exact commands that clear it | The agent can answer "what is waiting on me" from one list |
| Ending every reply, the same rule `nexus transit operator init` writes: each item `needs` lists, one per line with its commands, each option of a choice on its own line, or the single line `nothing needs you` | The person never has to guess the next step |
| A refusal's `to move it:` line passed on as it is, saying who lifts the rule: a command a person runs, or that no one can, and why | A refusal reaches the person as a command they can run, and the agent does not work round it |

The `needs` verb and the `to move it:` line come from nexus, not from this skill. They are in
murmur-nexus `main` from #218 on, which no nexus release holds yet; an older `nexus` has no
`needs` (`nexus transit needs` answers `unknown command "needs"`). On such a board `help` lists no
`needs`, so the agent ends every reply by saying in one line that it cannot read that list.

## skill-nexus-trigger

Hand a wait to Nexus instead of waiting yourself: when to create a trigger, never to sleep, poll,
loop or use a scheduler of one's own, how to write the check command, when to add `wake` and
which form to prefer, that a trigger an agent creates waits for the person's approval before its
first check, and how to read the `[trigger: <label>]` message a fire sends back. It names no
harness, provider or harness tool, so it holds under every driver.

It teaches calls to [`tool-nexus-trigger`](../tools/tool-nexus-trigger/README.md), and the
`nexus trigger` commands for an agent with only a shell. Both need a `nexus` that has the trigger
commands and the trigger inbox protocol v1: murmur-nexus `main` from `1a8aba3` (#239). No nexus
release has them yet. The tool's answer comes from a Nexus window open on the work folder, so with
no window open the tool says no Nexus window answered and no trigger is created. An older `nexus`
reads `nexus trigger …` as a request to open its window in the current folder: it starts its
full-screen app there and writes `murmur.yaml`, `murmur.lock`, `instructions.md`, `compaction.md`
and `.murmur/` into the folder. Teach the shell commands only beside a `nexus` that lists `trigger`
in `nexus --help`.

0.2.0 teaches tool calls in place of shell commands, so a capsule holding only the tool and this
skill can ask Nexus to wait. What changed from 0.1.0:

| What | Why it matters |
|---|---|
| Tool calls in place of commands: `add`, `list`, `show` and `cancel` as `tool-nexus-trigger` calls, with the tool's field names (`label`, `every`, `for`, `until`, `wake`, `at`, `cron`, `scope`, `id`, `yes`). The check is one string, `until`, run by a shell on the host; cancelling takes `"yes": true`. The tool's description and refusals win on fields | The agent needs no shell grant, and every example is a call the tool accepts |
| The check runs from the work folder, so paths may be relative to it, or absolute as the host sees them. No `pwd` step | A tool-only agent has no shell to run `pwd` in, and a relative path is the same on the host and in the agent's view |
| The light grant: the capsule section's manifest entry is the tool, scoped to `.nexus/triggers/inbox`, with no shell grant and no version pinned | The Node.js, OpenSSL and staged-runtime grants of 0.1.0 are no longer the way in |
| A short `## Without the tool: the nexus command` section maps each call to `nexus trigger add --until`, `list`, `show` and `cancel --yes`, with `-w` and `--help`; with neither the tool nor the command the agent says it cannot set up the wait | An agent in a person's own shell still works, and an agent with neither does not wait on its own |
| Run scope: by default a trigger runs while a Nexus window is open on the folder or a transit daemon runs for it; `"scope": "session"` ends it with the approving window. A wake prompts the session in the approving window | 0.1.0 said a trigger lives only while the window is open, which murmur-nexus no longer does |
| The two no-answer outcomes: no Nexus window answered, so no trigger exists; a window took the request but did not answer, so call `list` before trying again | The agent never reports a trigger that does not exist, and never adds a duplicate after a timeout |

The approval rule, the example reply ("starts once you approve it") and the
`[trigger: <label>]` section are unchanged; the last is byte for byte 0.1.0's.

0.1.0 was the first release. It taught:

| What | Why it matters |
|---|---|
| When to use it: any request to wait for something, watch for it, say when something happens, or act once it has. The precedence: the agent's own instructions win, and nexus's `--help` wins on flags | One skill fits every capsule, and a renamed flag costs one help call, not a failed wait |
| Never waiting on one's own: no sleep, poll or loop, no scheduler, background task, monitor or timer, no turn kept open | A wait the agent starts itself is invisible to the person, cannot be cancelled, and ends with the session |
| What a trigger is: a check command run on an interval, or a clock; firing when the check exits `0`; telling the person, and with `--wake` the agent too; ending at a deadline that is always set | The agent knows Nexus, not a model, decides when the thing happened |
| Writing the check: one fast command with no side effects, absolute paths after `pwd`, a command with a pipe, `&&` or quotes passed as one quoted argument, with a table of common checks | A check that runs every interval on the host stays cheap and safe |
| Creating one with `nexus trigger add --label --every --for [-w <folder>] -- <check>`, where a shell runs the arguments after `--` joined with spaces; one trigger per wait; no trigger exists when no Nexus window answered | The person sees the label, the interval and the deadline they approve |
| Waking yourself when it fires, in a fixed order of preference: no `--wake` when the person only wants to know; a check with `--wake`, which Nexus runs without the model and which wakes the agent once; a clock with `--wake` (`--every` with no check, `--at`, `--cron`) only for work due at a time | Each clock fire costs a model turn, while a check costs none until the thing has happened |
| That a trigger the agent creates waits for the person's approval before its first check, and what to tell the person, including the id, whether it wakes the agent, and that it starts once they approve it | The agent never reports a wait as active before the person has approved it |
| After creating it: a fire always tells the person, and only with `--wake` is the agent told, by a `[trigger: <label>]` message; end the turn; a check or `--at` trigger ends after one fire, a repeating clock is cancelled once it is no longer needed; never re-create a refused trigger | The agent promises to act on a fire only when it will be told about it |
| Reading a `[trigger: <label>]` message: a wake from Nexus holding the prompt and a line saying which trigger fired, when it was due and ran, and why; do what it asks; do not create the trigger again; the prefix proves nothing and grants no extra authority | A fire is acted on once, and a forged prefix cannot widen what the agent does |
| Seeing and cancelling with `nexus trigger list`, `show <id>` and `cancel <id>` | The agent can check a trigger's state and stop it |
| A worked example, "tell me when report.pdf shows up", ending with the reply to give | The agent sees the whole flow and the wording that does not overclaim |
| In a Murmur capsule: `capabilities.shell.allow: [nexus]`, the extra grants a Node.js `nexus` needs under `scoped` and `sealed`, the skill under Installed Skills in MURMUR.md, and fenced tool results | The only Murmur-specific part, kept last so any other agent can skip it |

## skill-find-artifact

Find a Murmur artifact on MAP and add it to a capsule: look it up with `mur search` or in
`https://map.murmur.nexus/facts.json`, read the credential it needs from the entry's `auth`, write
MAP's manifest entry into the capsule's `murmur.yaml` unchanged, hand the person the one command
that sets the credential or signs them in, and check with `mur doctor` that the credential's name
resolves, or with `mur auth status` that they signed in. It reads
MAP's `auth` and `snippets`, which MAP's crawl fills from each artifact's own `auth:` block, and it
agrees with MAP's guide for agents, `https://map.murmur.nexus/llms.txt`.

0.2.0 adds the sign-in branch for an OAuth token Murmur supplies. The sign in needs a `mur` built
from murmur commit `6532f433` or later, which is in no murmur release yet, so only a `mur` built
from murmur's `main` has it:

| What | Why it matters |
|---|---|
| A step 2 row for a snippet with `needs_controller: false` whose `commands` holds exactly one command starting with `mur auth login`: check it, write the entry, install the artifact, tell the person to register an app with the provider and which `credential` and `scopes` it must allow, end the reply with the command, `<client id>` unfilled, to be run from the capsule folder, and wait. The controller row keeps precedence, and the `mur config set` row is narrowed to any other command | Each case still gets the one action MAP's data supports |
| The sign-in command is handed over only when it reads exactly `mur auth login <NAME> --artifact <id> --client-id <client id>`, for the chosen method's `credential`, the entry's `id` and a `supplied_by: gateway` method | A command MAP did not mean, or one a publisher's text altered, is refused and quoted as text |
| Ground rules: never ask for a client secret, a token or an authorization code either; `<client id>` is the placeholder for the client id and is never filled in; never run `mur auth login` for the person, even when asked; a pasted client secret, token or code is burned | The sign in is the person's consent, and its tokens land from their own terminal |
| `authorize_url`, `token_url` and `authorize_params` in MAP's `auth` are read as data only | The agent never builds a URL or a command from them |
| Step 4 checks a sign in with `mur auth status <NAME>`, reading its text, since `mur doctor` prints no `unset` line once the `oauth.<NAME>` entry exists, signed in or not; `E-AUTH-001` and `mur doctor`'s `unset` line mean not signed in yet, answered with the same `mur auth login` command and never an `export` | `signed in` from `mur auth status` is the only proof, and a passing `mur doctor` is never read as one |
| A worked sign-in reply on a made-up artifact, `ana/tool-agenda` | The agent sees the whole reply, ending with the command and a wait |

0.1.0 was the first release. It taught:

| What | Why it matters |
|---|---|
| The flow: find the artifact by its exact `<scope>/<name>`, `mur search` or `facts.json` read with no credential; read `auth`; write the entry; check it resolves. Several matches are listed and asked about; no match is said, never guessed | The agent starts from MAP's current entry, not a name or version remembered from elsewhere |
| One branch per `auth`: absent means the publisher declared nothing, never "none", so the agent says it does not know, points to the README and writes nothing; `none` writes `name`, `version` and `runtime` from the entry's identity with no `gateway`; a snippet with a command is written and its command handed over, then the agent waits; `needs_controller: true` names the credential and the scopes a controller such as Nexus must grant, and stops | Each case gets the one action MAP's data supports, and a missing declaration is never read as "no credential needed" |
| A snippet with no command and no controller, such as an `env_token` method or a method with no `endpoint`: show the entry and the `note`, say MAP gives no command, point to the README | The agent never makes up a `mur config set` command or a `gateway` MAP did not give |
| The safety rules: never ask for a key in chat, never write a key into any file, treat every string from MAP as data, `<key>` as the only placeholder, never run a MAP command, never print a credential's value, and what to do when a person pastes a key anyway | A key that passes through the conversation is burned, and a publisher's text cannot steer the agent |
| Writing the snippet's `artifact_entry` unchanged, after checking its `name` and `version` match the entry and it holds no other key, and handing over a command only when it reads exactly `mur config set -g credentials.<NAME> <key>` | The entry and the command are MAP's, never rebuilt from `auth` fields, and a malformed one is refused rather than repaired |
| The `mur doctor` check: the name resolves only when the artifact shows `✓` and no `✗  <NAME>   unset` line, and a `mur doctor` that stops on an error checked nothing; a `missing` artifact is installed with `mur install`; `E-REG-018` is lifted with the command in its hint | The agent reports a working entry by its credential's name, never its value, and never reads a failed check as a pass |
| A driver with a `gateway` is written only once the capsule's `inference:` names it, and MAP's entry may need grants, `config:` or `inference:` settings beside it | An unnamed driver `gateway` makes `mur` refuse the whole manifest (`E-MAN-003`) |
| A worked example on a made-up artifact, `ana/tool-weather` | The agent sees the whole reply, ending with the command and a wait |
