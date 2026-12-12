# tool-request-input

Human-in-the-loop pause gate — suspends the agent loop and requests external
input via A2A. The runtime transitions the task to `TASK_STATE_INPUT_REQUIRED`
and blocks until a follow-up `SendMessage` delivers an answer, which is returned
as the tool result.

**Credential:** none — the tool needs no key or token (declared as `auth: { requirement: none }` in `murmur.yaml`). The runtime never reads the declaration; `mur` v0.15.0 and earlier pack it without checking it, and a later `mur` checks it at build.

WASM tool component (`runtime: tool`, `implementation: wasm`, world `tool`,
exports `murmur:tool/run`).

See [murmur.yaml](./murmur.yaml) for the full manifest.
