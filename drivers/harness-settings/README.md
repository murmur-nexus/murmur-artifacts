# Harness settings probe

The evidence behind [`../HARNESS_SETTINGS.md`](../HARNESS_SETTINGS.md): what `claude`, `codex` and
`grok` put in the request for each effort and thinking setting, captured against a loopback mock.
Nothing here runs under `cargo test`, and nothing here is an artifact: there is no `murmur.yaml`,
so `scripts/list-artifacts.sh` and the release scripts skip this directory.

## Files

| File | What it is |
|---|---|
| `probe.sh` | Runs every case for one CLI or all three and writes one capture per case |
| `mock.py` | The loopback endpoint every case talks to: Anthropic Messages, OpenAI Responses and `GET /v1/models`. Standard library only |
| `capture.py` | Trims one run (argv, env, stderr, the mock's request log) into its capture |
| `captures/<cli>-<version>/<case>.json` | The committed captures the reference cites |

## Running it

```bash
drivers/harness-settings/probe.sh <claude|codex|grok|all> /space/scratch/<fresh dir>
```

| Input | Effect |
|---|---|
| first argument | which CLI to probe; `all` runs `claude`, then `codex`, then `grok` |
| second argument | the scratch dir. Refused unless it resolves inside `/space/scratch/`. Each run makes a new `run.XXXXXX` dir there and writes captures to `<scratch>/captures/<cli>-<version>/` |
| `CLAUDE_BIN`, `CODEX_BIN`, `GROK_BIN` | the binary to probe. Default: `command -v <cli>`, symlinks resolved |
| `PROBE_CASES` | an extended regex; only cases whose name matches run. `PROBE_CASES='^flag-low-env-high$'` re-runs one row |
| `PROBE_TIMEOUT` | seconds one case may run. Default 60 |

The first output line names each CLI's version and whether it is the version the reference was
written from (`claude 2.1.346`, `codex 0.177.1`, `grok 1.0.77`). A different version is announced
as `DIFFERS from reference …` and the probe still runs. A full `all` run takes about ten minutes,
most of it `claude`.

`mock.py` stands alone: `python3 -I mock.py <log dir> <port file>` binds a free port on
`127.0.0.1`, writes the port number to `<port file>`, and logs every request to
`<log dir>/NNNN.json`. `MOCK_MODELS` sets what `GET /v1/models` serves: comma-separated ids, or a
JSON array of whole model rows.

## What every case runs

Each case gets its own `HOME`, work dir and mock, and starts the CLI with `env -i`, so no stored
login, settings file or host variable reaches it.

| CLI | Fixed base |
|---|---|
| `claude` | `HOME=<case>/home PATH=<dir of claude>:/usr/bin:/bin ANTHROPIC_BASE_URL=http://127.0.0.1:<port> ANTHROPIC_API_KEY=sk-ant-fake claude --print --setting-sources "" --tools "" [--model <m>] <case flags>`, task `hi` on stdin |
| `codex` | `HOME=<case>/home PATH=… MOCK_KEY=x codex exec` + `driver-codex-cli`'s `BASE_ARGS` (with `--strict-config`) + its `FIXED_OVERRIDES` + `-c model_provider=mock` and the `model_providers.mock.*` overrides pointing at the mock, `-m <m>`, `<case flags>`, task `hi` on stdin (`-`). The mock-served model is `gpt-5.4` unless the case names another |
| `grok` | `HOME=<case>/home PATH=… XAI_API_KEY=xai-test GROK_XAI_API_BASE_URL=http://127.0.0.1:<port>/v1` + `driver-grok-build`'s 18 `ENV_SWITCHES`, `grok --prompt-file <case>/task.md --output-format streaming-messages-json --no-auto-update --disable-web-search --no-subagents [-m <m>] <case flags>`, the task file holding `hi` |

## Capture shape

```json
{
  "cli": "claude",
  "version": "2.1.346",
  "case": "flag-low-env-high",
  "argv": ["--print", "--setting-sources", "", "--tools", "", "--model", "claude-opus-5-5", "--effort", "low"],
  "env": {"CLAUDE_CODE_EFFORT_LEVEL": "high"},
  "exit": 0,
  "stderr_first_line": null,
  "requests": [
    {"path": "/v1/messages", "model": "claude-opus-5-5", "max_tokens": 128000,
     "output_config": {"effort": "high"}, "thinking": {"type": "adaptive", "display": "omitted"}}
  ]
}
```

| Key | Holds |
|---|---|
| `argv` | every argument after the binary. The case dir is written `<run>` and the mock port `<port>` |
| `env` | only what the case set beyond the fixed base |
| `exit` | the CLI's exit code |
| `stderr_first_line` | the first non-blank stderr line, or `null` |
| `requests` | every inference request, in the order the mock received it. Anthropic: `path` (no query string), `model`, `max_tokens`, `output_config`, `thinking`. Responses: `path`, `model`, `max_output_tokens`, `reasoning`, `include`. A field the body did not carry is the string `"absent"`. A run refused before any request has `[]` |
| `files` | only on cases that wrote a file under `HOME` first: `~/<path>` → its contents |
| `home_from` | only on a case that started from an earlier case's `HOME` |
| `mock_models` | only on a case where the mock's `GET /v1/models` served a list |
| `stdout` | only on a `grok models` case: the listing it printed |

No system prompt, message text or header is kept. `GET` requests (`/v1/models`, grok's
`/v1/api-key`) are not inference requests and are left out.

## What varies run to run

| Field | Why |
|---|---|
| the order of the two `grok` requests | `grok` sends its session-title request (`max_output_tokens: 100`, always on the default model) and its turn request close together; the mock logs them in arrival order |
| nothing else | the case dir and port are normalised in `argv` and `stderr_first_line`, and no captured field holds a session id or a time |

Compare a fresh run with the committed captures:

```bash
diff -r drivers/harness-settings/captures /space/scratch/<fresh dir>/captures
```

## Cases

`<tag>` is the model id without `claude-` (`opus-5-5`), or `no-model` for a run with no `--model`.

### claude

| Case | Set |
|---|---|
| `base-<tag>` | nothing |
| `effort-<low\|medium\|high\|xhigh\|max>-<tag>` | `--effort <v>` |
| `env-effort-low-<tag>` | `CLAUDE_CODE_EFFORT_LEVEL=low` |
| `always-thinking-false-<tag>`, `always-thinking-true-<tag>` | `--settings '{"alwaysThinkingEnabled":false\|true}'` |
| `max-thinking-tokens-0-<tag>`, `max-thinking-tokens-8000-<tag>` | `MAX_THINKING_TOKENS=0\|8000` |
| `disable-thinking-<tag>` | `CLAUDE_CODE_DISABLE_THINKING=1` |
| `disable-adaptive-thinking-<tag>` | `CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING=1` |

Each row above runs for every model in `CLAUDE_MODELS` (`claude-fable-5-2`, `claude-fable-5-1`,
`claude-fable-5`, `claude-opus-5-5`, `claude-sonnet-5-5`, `claude-haiku-5-5`, `claude-opus-5`,
`claude-sonnet-5`, `claude-opus-4-8`, `claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-4-6`,
`claude-opus-4-5`, `claude-sonnet-4-5`, `claude-haiku-4-5`), for the unlisted ids
`claude-opus-9-9` and `mock-model`, and with no `--model`.

| Case | Set |
|---|---|
| `effort-<bogus\|none\|auto\|ultracode\|minimal>-opus-5-5` | `--effort <v>` |
| `effort-ultracode-sonnet-4-6`, `effort-ultracode-haiku-4-5` | `--effort ultracode` |
| `env-effort-bogus-opus-5-5`, `env-effort-auto-opus-5-5` | `CLAUDE_CODE_EFFORT_LEVEL=bogus\|auto` |
| `settings-effort-low-opus-5-5` | `--settings '{"effortLevel":"low"}'` |
| `base-alias-<opus\|sonnet\|haiku\|fable>` | `--model <alias>` |
| `always-enable-effort-<m>` | `CLAUDE_CODE_ALWAYS_ENABLE_EFFORT=1 --effort low` |
| `subagent-effort-low-<m>` | `CLAUDE_CODE_SUBAGENT_EFFORT=low` |
| `max-effort-reminder-<m>` | `CLAUDE_CODE_MAX_EFFORT_REMINDER=1` |
| `disable-ultrathink-<m>` | `CLAUDE_CODE_DISABLE_ULTRATHINK=1` |
| `disable-interleaved-thinking-<m>` | `DISABLE_INTERLEAVED_THINKING=1` |
| `claude-effort-low-<m>` | `CLAUDE_EFFORT=low` |
| `max-effort-level-low-flag-high-<m>` | `--settings '{"maxEffortLevel":"low"}' --effort high` |
| `extra-body-thinking-disabled-<m>` | `CLAUDE_CODE_EXTRA_BODY={"thinking":{"type":"disabled"}}` |
| `extra-body-effort-low-<m>` | `CLAUDE_CODE_EXTRA_BODY={"output_config":{"effort":"low"}}` |

`<m>` is `opus-5-5`, `sonnet-5` and `haiku-4-5`.

| Precedence case | Set |
|---|---|
| `flag-low-env-high`, `flag-high-env-low` | `--effort` with `CLAUDE_CODE_EFFORT_LEVEL` |
| `flag-low-settings-high`, `flag-high-settings-low` | `--effort` with `--settings '{"effortLevel":…}'` |
| `env-low-settings-high`, `env-high-settings-low` | `CLAUDE_CODE_EFFORT_LEVEL` with `--settings '{"effortLevel":…}'` |
| `flag-low-env-bogus`, `flag-low-env-auto`, `flag-low-env-empty` | `--effort low` with `CLAUDE_CODE_EFFORT_LEVEL=bogus\|auto\|` (empty) |
| `flag-low-extra-body-high` | `--effort low` with `CLAUDE_CODE_EXTRA_BODY` effort `high` |
| `extra-body-empty-object-opus-5-5` | `--effort low` with `CLAUDE_CODE_EXTRA_BODY={}` |
| `mtt-0-always-thinking-true-sonnet-5` | `MAX_THINKING_TOKENS=0` with `alwaysThinkingEnabled: true` |
| `mtt-8000-always-thinking-false-sonnet-5` | `MAX_THINKING_TOKENS=8000` with `alwaysThinkingEnabled: false` |
| `mtt-empty-always-thinking-false-sonnet-5` | `MAX_THINKING_TOKENS=` (empty) with `alwaysThinkingEnabled: false` |
| `disable-thinking-always-thinking-true-sonnet-5` | `CLAUDE_CODE_DISABLE_THINKING=1` with `alwaysThinkingEnabled: true` |
| `disable-thinking-mtt-8000-sonnet-5` | `CLAUDE_CODE_DISABLE_THINKING=1` with `MAX_THINKING_TOKENS=8000` |
| `disable-thinking-0-sonnet-5`, `disable-thinking-empty-sonnet-5` | `CLAUDE_CODE_DISABLE_THINKING=0\|` (empty) |
| `disable-adaptive-thinking-0-opus-4-6` | `CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING=0` |
| `flag-low-always-thinking-false-mtt-0-sonnet-5` | `--effort low`, `alwaysThinkingEnabled: false` and `MAX_THINKING_TOKENS=0` together |

### codex

| Case | Set |
|---|---|
| `base` | nothing (`gpt-5.4`) |
| `effort-<v>` | `-c model_reasoning_effort="<v>"` for `none minimal low medium high xhigh max ultra persistent bogus` |
| `summary-<v>` | `-c model_reasoning_summary="<v>"` for `auto concise detailed none bogus` |
| `effort-none-summary-none` | both set to `none` |
| `supports-summaries-false`, `supports-summaries-true` | `-c model_supports_reasoning_summaries=…` |
| `verbosity-low` | `-c model_verbosity="low"` |
| `hide-agent-reasoning-true`, `show-raw-agent-reasoning-true` | `-c hide_agent_reasoning=true`, `-c show_raw_agent_reasoning=true` |
| `plan-mode-effort-low` | `-c plan_mode_reasoning_effort="low"` |
| `summary-format-experimental` | `-c model_reasoning_summary_format="experimental"` |
| `base-<model>`, `effort-high-<model>` | `gpt-4.1` and an id codex has no entry for (`mock-model`, tagged `unknown-model`) |
| `base-<model>`, `effort-<v>-<model>` | every effort value above on `gpt-5.6-luna`, `gpt-5.5` and `gpt-6.2-sol`, three ids from codex's bundled model catalog |
| `summary-<v>-gpt-5.6-luna` | every summary value on `gpt-5.6-luna` |
| `env-effort-low` | `CODEX_REASONING_EFFORT`, `MODEL_REASONING_EFFORT` and `OPENAI_REASONING_EFFORT` set to `low` |
| `config-toml-effort-low`, `config-toml-effort-low-flag-high` | `~/.codex/config.toml` sets effort `low`, with the driver's `--ignore-user-config` |
| `user-config-effort-low`, `user-config-effort-low-flag-high` | the same file without `--ignore-user-config` |

### grok

| Case | Set |
|---|---|
| `models` | `grok models`, the mock serving no model list |
| `models-mock-list` | `grok models`, the mock serving `grok-mock-1` |
| `base-<tag>`, `effort-<v>-<tag>` | `--reasoning-effort <v>` for `none minimal low medium high xhigh max bogus`, on `grok-4.6` (`g46`), `grok-4.5` (`g45`) and with no `-m` |
| `served-list-g45-effort-xhigh` | the mock serves a bare `grok-4.5` row |
| `served-list-mock-effort-low`, `unlisted-model-*` | the mock serves a bare `grok-mock-1` row; the case asks for it, or for `grok-mock-2` |
| `served-menu-base`, `served-menu-effort-<v>` | the mock serves `grok-mock-1` with `reasoning_efforts` `none`, `minimal`, `low` (default) and `max` |
| `grok-config-*` | `GROK_CONFIG={"models":{"default_reasoning_effort":"low"}}`, alone or with `--reasoning-effort high` |
| `config-toml-*` | `~/.grok/config.toml` sets `[models] default_reasoning_effort` or `[model."grok-4.6"] reasoning_effort` to `low`, alone or with `--reasoning-effort high` |
| `after-effort-low-base-g46` | no flag, starting from the `HOME` that `effort-low-g46` left |
| `default-model-env-g45` | `GROK_DEFAULT_MODEL=grok-4.5`, no `-m` |
| `show-thinking-blocks-g46`, `long-reasoning-reminder-off-g46` | `GROK_SHOW_THINKING_BLOCKS=1`, `GROK_LONG_REASONING_REMINDER=0` |
| `env-reasoning-effort-low-g46` | `GROK_REASONING_EFFORT=low GROK_EFFORT=low` |
