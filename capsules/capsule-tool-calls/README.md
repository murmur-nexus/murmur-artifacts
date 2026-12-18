# capsule-tool-calls

A script capsule component that runs a given list of tool calls in order, with no model and no
tokens. The folder it runs from declares the tools, their `config:` and their credentials in its own
`murmur.yaml`; the component adds none of its own, so it can call only what that folder grants.

It is a `runtime: capsule` WASM component exporting `murmur:capsule/run@0.1.0` and importing
`murmur:tool-registry/invoke@0.2.0`. It never reads an environment variable, never adds a scope
prefix, `config` or credential to a call, and makes no network request of its own.

## Requirements

| Needs | Why |
|---|---|
| `mur` at WIT level 9 or higher (murmur v0.16.0 or newer) | The package is built at WIT level 9; an older `mur` refuses to install it. |
| Each tool pinned to a version the release index publishes | `mur install` refuses an unpublished version with `E-REG-001`. The example below pins `tool-github` to the version in this repository, which a release may not have published yet; use the newest version `mur search` lists. |

## Run it

A folder whose `murmur.yaml` has no `inference:` block is a script capsule. `mur run` in it runs the
folder's `capsule.wasm`:

```yaml
name: notes
version: "0.1.0"
artifacts:
  - name: murmur/tool-write
    version: "0.7.0"
    runtime: tool
  - name: murmur/tool-read
    version: "0.7.0"
    runtime: tool
```

```bash
cat > calls.json <<'EOF'
{"calls": [
  {"tool": "tool-write", "input": {"path": "note.txt", "content": "hello\n"}},
  {"tool": "tool-read", "input": {"path": "note.txt"}}
]}
EOF
mur run --workdir ./work --task calls.json
cat ./work/out/result.txt
```

`--task` takes a path or the text itself; `mur run` writes it to `murmur-runtime/task.md`, which the
component reads.

## The task

One JSON object, `{"calls": [...]}`. Any other top-level key, a value that is not an object, or text
that is not JSON refuses the task.

`calls` holds 1 to 256 entries, run in list order. Each entry is an object with these keys and no
others:

| Key | Required | Value |
|---|---|---|
| `tool` | yes | A non-empty string: the bare tool name the folder's `murmur.yaml` declares, `tool-github` and not `murmur/tool-github` |
| `input` | no | Any JSON value. Sent to the tool as its `data`, serialized after references are resolved. Left out, the tool is called with no `data` |
| `id` | no | Matches `^[a-z0-9][a-z0-9_-]{0,63}$` and is unique in the task. Names the call for a later reference |

`log-path` is never set.

### References

A later call can take a value from an earlier call's result. Anywhere in `input`, an object whose
only key is `"$ref"` is a reference:

```json
{"calls": [
  {"id": "find", "tool": "tool-find", "input": {"pattern": "TOKEN-[0-9]+", "dir": "."}},
  {"tool": "tool-read", "input": {"path": {"$ref": "find#/matches/0/path"}}}
]}
```

The value is `"<id>#<pointer>"`:

- `<id>` is the `id` of an earlier call in the list.
- `<pointer>` is an [RFC 6901](https://www.rfc-editor.org/rfc/rfc6901) JSON Pointer starting with
  `/`, or empty for the whole value: `find#` is all of `find`'s data.

The reference is resolved against the referenced call's `data`, parsed as JSON, and replaces the
whole `{"$ref": ...}` object with the value found, keeping its JSON type: a number stays a number,
an object stays an object. Above, call 1 is sent `{"path":"a/needle.txt"}`.

Before any call runs, the whole task is refused for a reference:

- with no `#`;
- whose `<id>` is unknown, or is not an earlier call's;
- whose pointer is not empty and does not start with `/`;
- whose `$ref` value is not a string;
- whose `$ref` key sits beside other keys in the same object.

While the calls run, a reference that cannot be resolved marks its call `invalid` and stops the run,
without calling the tool: the referenced call returned no `data`, its `data` is not JSON, or the
pointer finds nothing.

## The result file

`out/result.txt` in the work folder. It is written before the first call, with outcome `running` and
every call `not_run`; again after every call; and a last time when the outcome is decided. Each
write replaces the whole file, so a reader never sees half a report, and a run cut off by a
deadline leaves `running` and the results so far.

```json
{
  "outcome": "failed",
  "failed_call": 1,
  "error": "call 1 (tool-write) error: 'path' must be relative to the work folder: …",
  "calls": [
    {
      "index": 0,
      "id": null,
      "tool": "tool-read",
      "status": "passed",
      "input": {"path": "note.txt"},
      "summary": "7 bytes",
      "data": "{\"content\":\"seeded\\n\",\"total_lines\":1}",
      "data_path": null,
      "truncated": false,
      "metadata": {"state_effect": "read"},
      "attachments": [],
      "error": null
    },
    …
  ]
}
```

| Field | Value |
|---|---|
| `outcome` | `running`, `passed` or `failed` |
| `failed_call` | The index of the call that stopped the run, or `null` |
| `error` | `call <i> (<tool>) <status>: <detail>` or `task refused: <reason>`, or `null` |
| `calls[].index`, `id`, `tool` | The call as the task gives it |
| `calls[].status` | See below |
| `calls[].input` | The input as sent, references resolved; `null` for a call not made, an `invalid` call and a call with no input |
| `calls[].summary`, `data`, `data_path`, `truncated`, `attachments` | The tool's result. `data` is the tool's string verbatim, not parsed |
| `calls[].metadata` | The tool's metadata as an object; a repeated key keeps its first value |
| `calls[].error` | A `refused` call's message from the runtime, or an `invalid` call's reason |

| `status` | Meaning |
|---|---|
| `passed` | The tool returned `passed` |
| `failed` | The tool returned `failed` |
| `error` | The tool returned `error`; its `summary` says why |
| `refused` | The runtime refused the call, such as a tool the folder's `murmur.yaml` does not declare; `error` holds the message verbatim |
| `invalid` | A reference in `input` did not resolve; the tool was not called |
| `not_run` | Not reached: an earlier call did not pass |

A refused task writes `outcome: "failed"`, `failed_call: null`, an `error` naming the fault and
`calls: []`, and calls nothing.

## How the run ends

Calls run one at a time. The first call whose status is not `passed` stops the run, and no later
call is made.

| Ending | `mur run` prints | Exit |
|---|---|---|
| Every call passed | `status:  ok` | 0 |
| A call `failed`, `error`, `refused` or `invalid` | `status:  trapped` and `error[E-RUN-001]: capsule execution trapped: …` | non-zero |
| The task is refused | `status:  trapped` and `error[E-RUN-001]` | non-zero |

On every non-zero ending the component writes the result file first, then prints one line to
stderr and traps with the same text:

```text
capsule-tool-calls: call <i> (<tool>) <status>: <summary or error>
capsule-tool-calls: task refused: <reason>
```

`mur run --output <file>` copies `out/result.txt` only when the run ends `ok`; on a failure, read
the work folder's `out/result.txt`. The runtime writes one `tool_call` line per call made, refused
ones included, to the session's trace, which `mur trace show --workdir <work>` lists.

## Example: GitHub

The folder's `murmur.yaml` grants `murmur/tool-github` on one repo, without merging:

```yaml
name: pr-checks
version: "0.1.0"
artifacts:
  - name: murmur/tool-github
    version: "0.17.0"
    runtime: tool
    gateway:
      endpoint: https://api.github.com
      api_key: ${GITHUB_TOKEN}
    capabilities:
      network:
        allow: []
    config:
      config_version: 1
      repo: murmur-nexus/murmur-artifacts
      allow_merge: false
      merge_methods: [squash]
```

```json
{"calls": [
  {"id": "list", "tool": "tool-github", "input": {"op": "pr_list", "state": "closed"}},
  {"id": "view", "tool": "tool-github", "input": {"op": "pr_view", "number": {"$ref": "list#/prs/0/number"}}},
  {"tool": "tool-github", "input": {"op": "pr_merge",
    "number": {"$ref": "view#/number"}, "expected_head_sha": {"$ref": "view#/head_sha"}}}
]}
```

The first two calls pass. The third is refused by the tool itself, status `error` with
`operation_not_allowed` in its `data`, because the entry's `config:` does not set
`allow_merge: true`; the run ends `trapped`.

## Pin it in a preset

A preset that runs scripts pins this component by version and places its bytes in its own script
capsule folder:

1. The folder's `murmur.yaml` has no `inference:` block. Its `artifacts:` pins each tool the scripts
   call by `version:`, with its `gateway:` and `config:`. This folder, not the component, decides
   what the scripts may do: a board's script folder can grant `allow_merge: true` while its agent
   capsules grant no merge.
2. Install the component at a version:

   ```bash
   mur install -g murmur/capsule-tool-calls@0.1.0
   ```

   This stores
   `~/.murmur/artifacts/murmur/capsule-tool-calls/0.1.0/capsule-tool-calls-0.1.0.mur.zip`, with
   `capsule-tool-calls-0.1.0.sha256` beside it holding the zip's sha256.
3. Copy the zip's one root `.wasm` entry, `capsule_tool_calls.wasm`, into the folder as
   `capsule.wasm`. `mur run` loads `capsule.wasm` first.

   ```bash
   unzip -p ~/.murmur/artifacts/murmur/capsule-tool-calls/0.1.0/capsule-tool-calls-0.1.0.mur.zip \
     capsule_tool_calls.wasm > <folder>/capsule.wasm
   ```

4. From that folder, run `mur run --workdir <dir> --task <calls.json>`, read `<dir>/out/result.txt`,
   and treat a non-zero exit as a failed call.

From a checkout of this repository, `./scripts/local-install.sh capsule-tool-calls <folder>` builds
the component, validates and packs it, and writes the same `capsule.wasm` into the folder.

### Why not `mur run --capsule`

`mur run --capsule murmur/capsule-tool-calls` runs an installed package with that package's own
`murmur.yaml` as the capsule manifest. This component's `murmur.yaml` declares no `artifacts:` and
no `capabilities:`, so run that way it can call nothing: every call is `refused`. Making it useful
that way would mean this repository granting the tools, their config and their credentials, and the
component grants nothing by design. A preset therefore runs the component from its own folder,
under its own manifest.

## References or a second run

A reference replaces one whole input value with one value from an earlier call that passed. That is
all the logic the task holds. A loop, a condition, a choice between calls, or a string built from
several values (a branch name from a PR number, say) is done by running the capsule again: the
caller reads the first run's `out/result.txt`, builds the next task from it, and runs it.

## Limits

- At most 256 calls in one task.
- The component's working directory is the work folder; `out/result.txt` and the task file are
  read and written there and nowhere else.
- Each tool's own limits still apply. A run the runtime stops partway, such as at a deadline,
  leaves `outcome: "running"` in the result file.
