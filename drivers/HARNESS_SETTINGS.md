# Effort and thinking in the agent CLIs

What `claude`, `codex` and `grok` put in the inference request for each effort and thinking
setting, and the `inference_settings` each process driver declares from it. Every cell cites a
capture made by [`harness-settings/probe.sh`](harness-settings/README.md) against a loopback mock
with a fake key, or says `unknown` and why. A capture field the request did not carry reads
`"absent"`.

| CLI | Version probed | Driver |
|---|---|---|
| `claude` | 2.1.346 | `driver-claude-code` |
| `codex` | 0.177.1 | `driver-codex-cli` |
| `grok` | 1.0.77 | `driver-grok-build` |

The answers to the six questions:

| Question | Answer | Evidence |
|---|---|---|
| `claude`: does `--effort` or `CLAUDE_CODE_EFFORT_LEVEL` win? | `CLAUDE_CODE_EFFORT_LEVEL`, in both directions | [captures/claude-2.1.346/flag-low-env-high.json](harness-settings/captures/claude-2.1.346/flag-low-env-high.json), [captures/claude-2.1.346/flag-high-env-low.json](harness-settings/captures/claude-2.1.346/flag-high-env-low.json) |
| `claude`: how is thinking turned on and off per model? | On by default on every model. `--settings '{"alwaysThinkingEnabled":false}'` or `MAX_THINKING_TOKENS=0` sends `{type: disabled}` on `claude-opus-5`, `claude-sonnet-5`, `claude-opus-4-8`, `claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-4-6`, `claude-opus-4-5`, `claude-sonnet-4-5` and `claude-haiku-4-5` | [Per model](#claude-per-model) |
| `claude`: which models cannot turn it off? | `claude-fable-5-2`, `claude-fable-5-1`, `claude-fable-5`, `claude-opus-5-5`, `claude-sonnet-5-5`, `claude-haiku-5-5`: every off switch still sends `adaptive`, with no warning. On an id `claude` has no entry for, the off switches leave `thinking` out | [captures/claude-2.1.346/always-thinking-false-opus-5-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-5-5.json), [captures/claude-2.1.346/always-thinking-false-opus-9-9.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-9-9.json) |
| `codex`: what does `model_reasoning_effort="none"` do, and is it the only off switch? | It sends `reasoning.effort: none` on every model. It is the only value that asks for no reasoning in the provider's own word; `persistent` sends `reasoning.effort: disabled`. No other key changes `reasoning.effort` | [captures/codex-0.177.1/effort-none.json](harness-settings/captures/codex-0.177.1/effort-none.json), [captures/codex-0.177.1/effort-persistent.json](harness-settings/captures/codex-0.177.1/effort-persistent.json) |
| `codex`: what does `model_reasoning_summary` change? | `reasoning.summary` only: `auto`, `concise` and `detailed` are sent as is, `none` removes the field. `include` stays `[reasoning.encrypted_content]` | [captures/codex-0.177.1/summary-detailed.json](harness-settings/captures/codex-0.177.1/summary-detailed.json), [captures/codex-0.177.1/summary-none.json](harness-settings/captures/codex-0.177.1/summary-none.json) |
| `grok`: is `--reasoning-effort none` an off switch? | With `grok`'s built-in model list, `none` is refused before any request on every model. It reaches the request only when the endpoint's `/v1/models` row for the model lists `none` | [captures/grok-1.0.77/effort-none-g46.json](harness-settings/captures/grok-1.0.77/effort-none-g46.json), [captures/grok-1.0.77/served-menu-effort-none.json](harness-settings/captures/grok-1.0.77/served-menu-effort-none.json) |

## claude 2.1.346

Every case runs `claude --print --setting-sources "" --tools "" [--model <m>]` from an empty
environment with a fresh `HOME`. `--setting-sources ""` keeps every settings file out; a
`--settings` JSON string still applies.

### Effort

| Value | Accepted by `claude` | What reached the request | Models | Evidence |
|---|---|---|---|---|
| `--effort low` | yes | `output_config: {effort: low}` | every model except `claude-sonnet-4-5` and `claude-haiku-4-5`, which get no `output_config` | [captures/claude-2.1.346/effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-low-opus-5-5.json), [captures/claude-2.1.346/effort-low-haiku-4-5.json](harness-settings/captures/claude-2.1.346/effort-low-haiku-4-5.json) |
| `--effort medium` | yes | `output_config: {effort: medium}` | as `low` | [captures/claude-2.1.346/effort-medium-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-medium-opus-5-5.json), [captures/claude-2.1.346/effort-medium-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/effort-medium-sonnet-4-5.json) |
| `--effort high` | yes | `output_config: {effort: high}` | as `low` | [captures/claude-2.1.346/effort-high-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-high-opus-5-5.json), [captures/claude-2.1.346/effort-high-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/effort-high-sonnet-4-5.json) |
| `--effort xhigh` | yes | `{effort: xhigh}`; `{effort: high}` on `claude-opus-4-6`, `claude-sonnet-4-6` and `claude-opus-4-5`, with no warning | every model except the two 4.5 ids without `output_config` | [captures/claude-2.1.346/effort-xhigh-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-5-5.json), [captures/claude-2.1.346/effort-xhigh-opus-4-6.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-4-6.json), [captures/claude-2.1.346/effort-xhigh-opus-4-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-4-5.json) |
| `--effort max` | yes | `{effort: max}`; `{effort: high}` on `claude-opus-4-5`, with no warning | as `xhigh` | [captures/claude-2.1.346/effort-max-opus-4-6.json](harness-settings/captures/claude-2.1.346/effort-max-opus-4-6.json), [captures/claude-2.1.346/effort-max-opus-4-5.json](harness-settings/captures/claude-2.1.346/effort-max-opus-4-5.json) |
| `--effort ultracode` | yes, no warning; not named in `--help` | `{effort: xhigh}` on `claude-opus-5-5`, `{effort: high}` on `claude-sonnet-4-6`, no `output_config` on `claude-haiku-4-5` | probed on those three | [captures/claude-2.1.346/effort-ultracode-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-ultracode-opus-5-5.json), [captures/claude-2.1.346/effort-ultracode-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/effort-ultracode-sonnet-4-6.json), [captures/claude-2.1.346/effort-ultracode-haiku-4-5.json](harness-settings/captures/claude-2.1.346/effort-ultracode-haiku-4-5.json) |
| `--effort bogus` | warned and ignored, exit 0: `Warning: Unknown --effort value 'bogus' — ignoring it and using the default effort. Valid values: low, medium, high, xhigh, max.` | the model's default, `{effort: medium}` | `claude-opus-5-5` | [captures/claude-2.1.346/effort-bogus-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-bogus-opus-5-5.json) |
| `--effort none` | warned and ignored, the same warning | `{effort: medium}` | `claude-opus-5-5` | [captures/claude-2.1.346/effort-none-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-none-opus-5-5.json) |
| `--effort auto` | warned and ignored, the same warning | `{effort: medium}` | `claude-opus-5-5` | [captures/claude-2.1.346/effort-auto-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-auto-opus-5-5.json) |
| `--effort minimal` | warned and ignored, the same warning | `{effort: medium}` | `claude-opus-5-5` | [captures/claude-2.1.346/effort-minimal-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-minimal-opus-5-5.json) |
| `CLAUDE_CODE_EFFORT_LEVEL=low` | yes | `{effort: low}` | as `--effort low` | [captures/claude-2.1.346/env-effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/env-effort-low-opus-5-5.json), [captures/claude-2.1.346/env-effort-low-haiku-4-5.json](harness-settings/captures/claude-2.1.346/env-effort-low-haiku-4-5.json) |
| `CLAUDE_CODE_EFFORT_LEVEL=auto` | yes | no `output_config` | `claude-opus-5-5` | [captures/claude-2.1.346/env-effort-auto-opus-5-5.json](harness-settings/captures/claude-2.1.346/env-effort-auto-opus-5-5.json) |
| `CLAUDE_CODE_EFFORT_LEVEL=bogus` | ignored with no warning | `{effort: medium}` | `claude-opus-5-5` | [captures/claude-2.1.346/env-effort-bogus-opus-5-5.json](harness-settings/captures/claude-2.1.346/env-effort-bogus-opus-5-5.json) |
| `--settings '{"effortLevel":"low"}'` | yes | `{effort: low}` | `claude-opus-5-5` | [captures/claude-2.1.346/settings-effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/settings-effort-low-opus-5-5.json) |
| `--settings '{"maxEffortLevel":"low"}'` with `--effort high` | yes, with `Effort 'high' exceeds the cap for claude-opus-5-5 set by your settings or organization; using 'low'.` | `{effort: low}` | `claude-opus-5-5`, `claude-sonnet-5`; no `output_config` on `claude-haiku-4-5` | [captures/claude-2.1.346/max-effort-level-low-flag-high-opus-5-5.json](harness-settings/captures/claude-2.1.346/max-effort-level-low-flag-high-opus-5-5.json), [captures/claude-2.1.346/max-effort-level-low-flag-high-haiku-4-5.json](harness-settings/captures/claude-2.1.346/max-effort-level-low-flag-high-haiku-4-5.json) |
| `CLAUDE_CODE_EXTRA_BODY={"output_config":{"effort":"low"}}` | yes | `{effort: low}` on `claude-opus-5-5` and `claude-sonnet-5`; no `output_config` on `claude-haiku-4-5` | those three | [captures/claude-2.1.346/extra-body-effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/extra-body-effort-low-opus-5-5.json), [captures/claude-2.1.346/extra-body-effort-low-haiku-4-5.json](harness-settings/captures/claude-2.1.346/extra-body-effort-low-haiku-4-5.json) |
| `CLAUDE_CODE_ALWAYS_ENABLE_EFFORT=1` with `--effort low` | yes | no change: `claude-haiku-4-5` still gets no `output_config` | `claude-opus-5-5`, `claude-sonnet-5`, `claude-haiku-4-5` | [captures/claude-2.1.346/always-enable-effort-haiku-4-5.json](harness-settings/captures/claude-2.1.346/always-enable-effort-haiku-4-5.json), [captures/claude-2.1.346/always-enable-effort-opus-5-5.json](harness-settings/captures/claude-2.1.346/always-enable-effort-opus-5-5.json) |
| `CLAUDE_CODE_SUBAGENT_EFFORT=low` | yes | no change to the main request | as above | [captures/claude-2.1.346/subagent-effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/subagent-effort-low-opus-5-5.json) |
| `CLAUDE_CODE_MAX_EFFORT_REMINDER=1` | yes | no change | as above | [captures/claude-2.1.346/max-effort-reminder-opus-5-5.json](harness-settings/captures/claude-2.1.346/max-effort-reminder-opus-5-5.json) |
| `CLAUDE_EFFORT=low` | yes | no change | as above | [captures/claude-2.1.346/claude-effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/claude-effort-low-opus-5-5.json) |

### Thinking

| Switch | Value | What reached the request | Evidence |
|---|---|---|---|
| `--settings '{"alwaysThinkingEnabled":…}'` | `false` | `{type: disabled}` on `claude-opus-5`, `claude-sonnet-5`, `claude-opus-4-8`, `claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-4-6`, `claude-opus-4-5`, `claude-sonnet-4-5`, `claude-haiku-4-5`. Unchanged `{type: adaptive, display: omitted}` on `claude-fable-5-2`, `claude-fable-5-1`, `claude-fable-5`, `claude-opus-5-5`, `claude-sonnet-5-5`, `claude-haiku-5-5` and with no `--model`, with nothing on stderr. `thinking` left out on the unlisted ids `claude-opus-9-9` and `mock-model` | [captures/claude-2.1.346/always-thinking-false-sonnet-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-sonnet-5.json), [captures/claude-2.1.346/always-thinking-false-haiku-4-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-haiku-4-5.json), [captures/claude-2.1.346/always-thinking-false-opus-5-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-5-5.json), [captures/claude-2.1.346/always-thinking-false-mock-model.json](harness-settings/captures/claude-2.1.346/always-thinking-false-mock-model.json) |
| `--settings '{"alwaysThinkingEnabled":…}'` | `true` | no change on any model: each already sends `adaptive`, or `enabled` with `budget_tokens: 31999` on the three 4.5 ids | [captures/claude-2.1.346/always-thinking-true-opus-5-5.json](harness-settings/captures/claude-2.1.346/always-thinking-true-opus-5-5.json), [captures/claude-2.1.346/always-thinking-true-haiku-4-5.json](harness-settings/captures/claude-2.1.346/always-thinking-true-haiku-4-5.json) |
| `MAX_THINKING_TOKENS` | `0` | the same as `alwaysThinkingEnabled: false` on every model | [captures/claude-2.1.346/max-thinking-tokens-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-sonnet-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-5-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-5-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-9-9.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-9-9.json) |
| `MAX_THINKING_TOKENS` | `8000` | `{type: enabled, budget_tokens: 8000}` on `claude-opus-4-5`, `claude-sonnet-4-5`, `claude-haiku-4-5`; no change on every `adaptive` model | [captures/claude-2.1.346/max-thinking-tokens-8000-haiku-4-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-8000-haiku-4-5.json), [captures/claude-2.1.346/max-thinking-tokens-8000-opus-5-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-8000-opus-5-5.json) |
| `CLAUDE_CODE_DISABLE_THINKING` | `1` | `thinking` left out on every model; `output_config` unchanged | [captures/claude-2.1.346/disable-thinking-opus-5-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-opus-5-5.json), [captures/claude-2.1.346/disable-thinking-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-sonnet-5.json), [captures/claude-2.1.346/disable-thinking-haiku-4-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-haiku-4-5.json) |
| `CLAUDE_CODE_DISABLE_THINKING` | `0`, or empty | no change | [captures/claude-2.1.346/disable-thinking-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-0-sonnet-5.json), [captures/claude-2.1.346/disable-thinking-empty-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-empty-sonnet-5.json) |
| `CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING` | `1` | `{type: enabled, budget_tokens: 63999}` on `claude-opus-4-6` and `budget_tokens: 31999` on `claude-sonnet-4-6`; no change on every other model | [captures/claude-2.1.346/disable-adaptive-thinking-opus-4-6.json](harness-settings/captures/claude-2.1.346/disable-adaptive-thinking-opus-4-6.json), [captures/claude-2.1.346/disable-adaptive-thinking-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/disable-adaptive-thinking-sonnet-4-6.json), [captures/claude-2.1.346/disable-adaptive-thinking-opus-5-5.json](harness-settings/captures/claude-2.1.346/disable-adaptive-thinking-opus-5-5.json) |
| `CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING` | `0` | no change | [captures/claude-2.1.346/disable-adaptive-thinking-0-opus-4-6.json](harness-settings/captures/claude-2.1.346/disable-adaptive-thinking-0-opus-4-6.json) |
| `DISABLE_INTERLEAVED_THINKING` | `1` | no change on `claude-opus-5-5`, `claude-sonnet-5`, `claude-haiku-4-5` | [captures/claude-2.1.346/disable-interleaved-thinking-opus-5-5.json](harness-settings/captures/claude-2.1.346/disable-interleaved-thinking-opus-5-5.json), [captures/claude-2.1.346/disable-interleaved-thinking-haiku-4-5.json](harness-settings/captures/claude-2.1.346/disable-interleaved-thinking-haiku-4-5.json) |
| `CLAUDE_CODE_DISABLE_ULTRATHINK` | `1` | no change on the same three | [captures/claude-2.1.346/disable-ultrathink-opus-5-5.json](harness-settings/captures/claude-2.1.346/disable-ultrathink-opus-5-5.json), [captures/claude-2.1.346/disable-ultrathink-haiku-4-5.json](harness-settings/captures/claude-2.1.346/disable-ultrathink-haiku-4-5.json) |
| `CLAUDE_CODE_EXTRA_BODY` | `{"thinking":{"type":"disabled"}}` | `{type: disabled}` on `claude-opus-5-5`, `claude-sonnet-5` and `claude-haiku-4-5`. The variable merges raw JSON into the body; the Messages API refuses `disabled` on `claude-opus-5-5` | [captures/claude-2.1.346/extra-body-thinking-disabled-opus-5-5.json](harness-settings/captures/claude-2.1.346/extra-body-thinking-disabled-opus-5-5.json), [captures/claude-2.1.346/extra-body-thinking-disabled-haiku-4-5.json](harness-settings/captures/claude-2.1.346/extra-body-thinking-disabled-haiku-4-5.json) |
| `CLAUDE_CODE_EXTRA_BODY` | `{}` | no change | [captures/claude-2.1.346/extra-body-empty-object-opus-5-5.json](harness-settings/captures/claude-2.1.346/extra-body-empty-object-opus-5-5.json) |

<a id="claude-per-model"></a>

### Per model

"Effort values that reach the request" lists the five `--effort` values; `a`→`b` means `claude`
sent `b` for `a`, with no warning. The off switch names a switch only where its capture shows
`{type: disabled}`.

| Model | Default effort sent | Effort values that reach the request | Thinking sent by default | Off switch that works | Evidence |
|---|---|---|---|---|---|
| `claude-fable-5-2` | `medium` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-fable-5-2.json](harness-settings/captures/claude-2.1.346/base-fable-5-2.json), [captures/claude-2.1.346/effort-low-fable-5-2.json](harness-settings/captures/claude-2.1.346/effort-low-fable-5-2.json), [captures/claude-2.1.346/effort-xhigh-fable-5-2.json](harness-settings/captures/claude-2.1.346/effort-xhigh-fable-5-2.json), [captures/claude-2.1.346/effort-max-fable-5-2.json](harness-settings/captures/claude-2.1.346/effort-max-fable-5-2.json), [captures/claude-2.1.346/always-thinking-false-fable-5-2.json](harness-settings/captures/claude-2.1.346/always-thinking-false-fable-5-2.json), [captures/claude-2.1.346/max-thinking-tokens-0-fable-5-2.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-fable-5-2.json) |
| `claude-fable-5-1` | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-fable-5-1.json](harness-settings/captures/claude-2.1.346/base-fable-5-1.json), [captures/claude-2.1.346/effort-low-fable-5-1.json](harness-settings/captures/claude-2.1.346/effort-low-fable-5-1.json), [captures/claude-2.1.346/effort-xhigh-fable-5-1.json](harness-settings/captures/claude-2.1.346/effort-xhigh-fable-5-1.json), [captures/claude-2.1.346/effort-max-fable-5-1.json](harness-settings/captures/claude-2.1.346/effort-max-fable-5-1.json), [captures/claude-2.1.346/always-thinking-false-fable-5-1.json](harness-settings/captures/claude-2.1.346/always-thinking-false-fable-5-1.json), [captures/claude-2.1.346/max-thinking-tokens-0-fable-5-1.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-fable-5-1.json) |
| `claude-fable-5` | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-fable-5.json](harness-settings/captures/claude-2.1.346/base-fable-5.json), [captures/claude-2.1.346/effort-low-fable-5.json](harness-settings/captures/claude-2.1.346/effort-low-fable-5.json), [captures/claude-2.1.346/effort-xhigh-fable-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-fable-5.json), [captures/claude-2.1.346/effort-max-fable-5.json](harness-settings/captures/claude-2.1.346/effort-max-fable-5.json), [captures/claude-2.1.346/always-thinking-false-fable-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-fable-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-fable-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-fable-5.json) |
| `claude-opus-5-5` | `medium` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-opus-5-5.json](harness-settings/captures/claude-2.1.346/base-opus-5-5.json), [captures/claude-2.1.346/effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-low-opus-5-5.json), [captures/claude-2.1.346/effort-xhigh-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-5-5.json), [captures/claude-2.1.346/effort-max-opus-5-5.json](harness-settings/captures/claude-2.1.346/effort-max-opus-5-5.json), [captures/claude-2.1.346/always-thinking-false-opus-5-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-5-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-5-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-5-5.json) |
| `claude-sonnet-5-5` | `medium` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-sonnet-5-5.json](harness-settings/captures/claude-2.1.346/base-sonnet-5-5.json), [captures/claude-2.1.346/effort-low-sonnet-5-5.json](harness-settings/captures/claude-2.1.346/effort-low-sonnet-5-5.json), [captures/claude-2.1.346/effort-xhigh-sonnet-5-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-sonnet-5-5.json), [captures/claude-2.1.346/effort-max-sonnet-5-5.json](harness-settings/captures/claude-2.1.346/effort-max-sonnet-5-5.json), [captures/claude-2.1.346/always-thinking-false-sonnet-5-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-sonnet-5-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-sonnet-5-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-sonnet-5-5.json) |
| `claude-haiku-5-5` | `medium` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-haiku-5-5.json](harness-settings/captures/claude-2.1.346/base-haiku-5-5.json), [captures/claude-2.1.346/effort-low-haiku-5-5.json](harness-settings/captures/claude-2.1.346/effort-low-haiku-5-5.json), [captures/claude-2.1.346/effort-xhigh-haiku-5-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-haiku-5-5.json), [captures/claude-2.1.346/effort-max-haiku-5-5.json](harness-settings/captures/claude-2.1.346/effort-max-haiku-5-5.json), [captures/claude-2.1.346/always-thinking-false-haiku-5-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-haiku-5-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-haiku-5-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-haiku-5-5.json) |
| `claude-opus-5` | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-opus-5.json](harness-settings/captures/claude-2.1.346/base-opus-5.json), [captures/claude-2.1.346/effort-low-opus-5.json](harness-settings/captures/claude-2.1.346/effort-low-opus-5.json), [captures/claude-2.1.346/effort-xhigh-opus-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-5.json), [captures/claude-2.1.346/effort-max-opus-5.json](harness-settings/captures/claude-2.1.346/effort-max-opus-5.json), [captures/claude-2.1.346/always-thinking-false-opus-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-5.json) |
| `claude-sonnet-5` | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-sonnet-5.json](harness-settings/captures/claude-2.1.346/base-sonnet-5.json), [captures/claude-2.1.346/effort-low-sonnet-5.json](harness-settings/captures/claude-2.1.346/effort-low-sonnet-5.json), [captures/claude-2.1.346/effort-xhigh-sonnet-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-sonnet-5.json), [captures/claude-2.1.346/effort-max-sonnet-5.json](harness-settings/captures/claude-2.1.346/effort-max-sonnet-5.json), [captures/claude-2.1.346/always-thinking-false-sonnet-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-sonnet-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-sonnet-5.json) |
| `claude-opus-4-8` | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-opus-4-8.json](harness-settings/captures/claude-2.1.346/base-opus-4-8.json), [captures/claude-2.1.346/effort-low-opus-4-8.json](harness-settings/captures/claude-2.1.346/effort-low-opus-4-8.json), [captures/claude-2.1.346/effort-xhigh-opus-4-8.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-4-8.json), [captures/claude-2.1.346/effort-max-opus-4-8.json](harness-settings/captures/claude-2.1.346/effort-max-opus-4-8.json), [captures/claude-2.1.346/always-thinking-false-opus-4-8.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-4-8.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-4-8.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-4-8.json) |
| `claude-opus-4-7` | `xhigh` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-opus-4-7.json](harness-settings/captures/claude-2.1.346/base-opus-4-7.json), [captures/claude-2.1.346/effort-low-opus-4-7.json](harness-settings/captures/claude-2.1.346/effort-low-opus-4-7.json), [captures/claude-2.1.346/effort-xhigh-opus-4-7.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-4-7.json), [captures/claude-2.1.346/effort-max-opus-4-7.json](harness-settings/captures/claude-2.1.346/effort-max-opus-4-7.json), [captures/claude-2.1.346/always-thinking-false-opus-4-7.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-4-7.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-4-7.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-4-7.json) |
| `claude-opus-4-6` | `high` | `low`, `medium`, `high`, `xhigh`→`high`, `max` | `{type: adaptive, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-opus-4-6.json](harness-settings/captures/claude-2.1.346/base-opus-4-6.json), [captures/claude-2.1.346/effort-low-opus-4-6.json](harness-settings/captures/claude-2.1.346/effort-low-opus-4-6.json), [captures/claude-2.1.346/effort-xhigh-opus-4-6.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-4-6.json), [captures/claude-2.1.346/effort-max-opus-4-6.json](harness-settings/captures/claude-2.1.346/effort-max-opus-4-6.json), [captures/claude-2.1.346/always-thinking-false-opus-4-6.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-4-6.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-4-6.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-4-6.json) |
| `claude-sonnet-4-6` | `high` | `low`, `medium`, `high`, `xhigh`→`high`, `max` | `{type: adaptive, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/base-sonnet-4-6.json), [captures/claude-2.1.346/effort-low-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/effort-low-sonnet-4-6.json), [captures/claude-2.1.346/effort-xhigh-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/effort-xhigh-sonnet-4-6.json), [captures/claude-2.1.346/effort-max-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/effort-max-sonnet-4-6.json), [captures/claude-2.1.346/always-thinking-false-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/always-thinking-false-sonnet-4-6.json), [captures/claude-2.1.346/max-thinking-tokens-0-sonnet-4-6.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-sonnet-4-6.json) |
| `claude-opus-4-5` | `high` | `low`, `medium`, `high`, `xhigh`→`high`, `max`→`high` | `{type: enabled, budget_tokens: 31999, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-opus-4-5.json](harness-settings/captures/claude-2.1.346/base-opus-4-5.json), [captures/claude-2.1.346/effort-low-opus-4-5.json](harness-settings/captures/claude-2.1.346/effort-low-opus-4-5.json), [captures/claude-2.1.346/effort-xhigh-opus-4-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-4-5.json), [captures/claude-2.1.346/effort-max-opus-4-5.json](harness-settings/captures/claude-2.1.346/effort-max-opus-4-5.json), [captures/claude-2.1.346/always-thinking-false-opus-4-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-4-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-4-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-4-5.json) |
| `claude-sonnet-4-5` | none: no `output_config` | none: no `output_config` for any value | `{type: enabled, budget_tokens: 31999, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/base-sonnet-4-5.json), [captures/claude-2.1.346/effort-low-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/effort-low-sonnet-4-5.json), [captures/claude-2.1.346/effort-xhigh-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-sonnet-4-5.json), [captures/claude-2.1.346/effort-max-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/effort-max-sonnet-4-5.json), [captures/claude-2.1.346/always-thinking-false-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-sonnet-4-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-sonnet-4-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-sonnet-4-5.json) |
| `claude-haiku-4-5` | none: no `output_config` | none: no `output_config` for any value | `{type: enabled, budget_tokens: 31999, display: omitted}` | `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | [captures/claude-2.1.346/base-haiku-4-5.json](harness-settings/captures/claude-2.1.346/base-haiku-4-5.json), [captures/claude-2.1.346/effort-low-haiku-4-5.json](harness-settings/captures/claude-2.1.346/effort-low-haiku-4-5.json), [captures/claude-2.1.346/effort-xhigh-haiku-4-5.json](harness-settings/captures/claude-2.1.346/effort-xhigh-haiku-4-5.json), [captures/claude-2.1.346/effort-max-haiku-4-5.json](harness-settings/captures/claude-2.1.346/effort-max-haiku-4-5.json), [captures/claude-2.1.346/always-thinking-false-haiku-4-5.json](harness-settings/captures/claude-2.1.346/always-thinking-false-haiku-4-5.json), [captures/claude-2.1.346/max-thinking-tokens-0-haiku-4-5.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-haiku-4-5.json) |
| `claude-opus-9-9` (unlisted) | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-opus-9-9.json](harness-settings/captures/claude-2.1.346/base-opus-9-9.json), [captures/claude-2.1.346/effort-low-opus-9-9.json](harness-settings/captures/claude-2.1.346/effort-low-opus-9-9.json), [captures/claude-2.1.346/effort-xhigh-opus-9-9.json](harness-settings/captures/claude-2.1.346/effort-xhigh-opus-9-9.json), [captures/claude-2.1.346/effort-max-opus-9-9.json](harness-settings/captures/claude-2.1.346/effort-max-opus-9-9.json), [captures/claude-2.1.346/always-thinking-false-opus-9-9.json](harness-settings/captures/claude-2.1.346/always-thinking-false-opus-9-9.json), [captures/claude-2.1.346/max-thinking-tokens-0-opus-9-9.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-opus-9-9.json) |
| `mock-model` (unlisted) | `high` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-mock-model.json](harness-settings/captures/claude-2.1.346/base-mock-model.json), [captures/claude-2.1.346/effort-low-mock-model.json](harness-settings/captures/claude-2.1.346/effort-low-mock-model.json), [captures/claude-2.1.346/effort-xhigh-mock-model.json](harness-settings/captures/claude-2.1.346/effort-xhigh-mock-model.json), [captures/claude-2.1.346/effort-max-mock-model.json](harness-settings/captures/claude-2.1.346/effort-max-mock-model.json), [captures/claude-2.1.346/always-thinking-false-mock-model.json](harness-settings/captures/claude-2.1.346/always-thinking-false-mock-model.json), [captures/claude-2.1.346/max-thinking-tokens-0-mock-model.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-mock-model.json) |
| no `--model` (sends `claude-opus-5-5`) | `medium` | `low`, `medium`, `high`, `xhigh`, `max` | `{type: adaptive, display: omitted}` | none | [captures/claude-2.1.346/base-no-model.json](harness-settings/captures/claude-2.1.346/base-no-model.json), [captures/claude-2.1.346/effort-low-no-model.json](harness-settings/captures/claude-2.1.346/effort-low-no-model.json), [captures/claude-2.1.346/effort-xhigh-no-model.json](harness-settings/captures/claude-2.1.346/effort-xhigh-no-model.json), [captures/claude-2.1.346/effort-max-no-model.json](harness-settings/captures/claude-2.1.346/effort-max-no-model.json), [captures/claude-2.1.346/always-thinking-false-no-model.json](harness-settings/captures/claude-2.1.346/always-thinking-false-no-model.json), [captures/claude-2.1.346/max-thinking-tokens-0-no-model.json](harness-settings/captures/claude-2.1.346/max-thinking-tokens-0-no-model.json) |

| Model `claude` rewrites | Sent as | Evidence |
|---|---|---|
| `--model opus` | `claude-opus-5-5` | [captures/claude-2.1.346/base-alias-opus.json](harness-settings/captures/claude-2.1.346/base-alias-opus.json) |
| `--model sonnet` | `claude-sonnet-5-5` | [captures/claude-2.1.346/base-alias-sonnet.json](harness-settings/captures/claude-2.1.346/base-alias-sonnet.json) |
| `--model haiku` | `claude-haiku-5-5` | [captures/claude-2.1.346/base-alias-haiku.json](harness-settings/captures/claude-2.1.346/base-alias-haiku.json) |
| `--model fable` | `claude-fable-5-2` | [captures/claude-2.1.346/base-alias-fable.json](harness-settings/captures/claude-2.1.346/base-alias-fable.json) |

`claude` refuses no id. For an id it has no entry for it prints `Claude Code doesn't recognize the
model "claude-opus-9-9", so it assumes a context window of 1m tokens.` and sends the request with
`max_tokens: 32000` ([captures/claude-2.1.346/base-opus-9-9.json](harness-settings/captures/claude-2.1.346/base-opus-9-9.json)).

Where `claude` and the Messages API disagree on turning thinking off (card 4e625029 records which
models the API lets turn it off):

| Model | Messages API | `claude` |
|---|---|---|
| `claude-fable-5-1`, `claude-fable-5`, `claude-opus-5-5` | refuses `disabled` | never sends `disabled`: agrees |
| `claude-sonnet-5-5` | takes `between_tools` in place of `disabled` | sends `adaptive`; no switch sends `between_tools` |
| `claude-haiku-5-5` | accepts `disabled` | sends `adaptive`; no switch sends `disabled` |
| `claude-opus-5`, `claude-sonnet-5`, `claude-opus-4-8`, `claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-4-6` | accept `disabled` | sends `disabled`: agrees |
| `claude-opus-4-5`, `claude-sonnet-4-5`, `claude-haiku-4-5` | use `budget_tokens` | sends `enabled` with `budget_tokens`, and `disabled`: agrees |

### Precedence

| Two settings | Which reached the request | Evidence |
|---|---|---|
| `--effort low`, `CLAUDE_CODE_EFFORT_LEVEL=high` | the variable: `high` | [captures/claude-2.1.346/flag-low-env-high.json](harness-settings/captures/claude-2.1.346/flag-low-env-high.json) |
| `--effort high`, `CLAUDE_CODE_EFFORT_LEVEL=low` | the variable: `low` | [captures/claude-2.1.346/flag-high-env-low.json](harness-settings/captures/claude-2.1.346/flag-high-env-low.json) |
| `--effort low`, `--settings '{"effortLevel":"high"}'` | the flag: `low` | [captures/claude-2.1.346/flag-low-settings-high.json](harness-settings/captures/claude-2.1.346/flag-low-settings-high.json) |
| `--effort high`, `--settings '{"effortLevel":"low"}'` | the flag: `high` | [captures/claude-2.1.346/flag-high-settings-low.json](harness-settings/captures/claude-2.1.346/flag-high-settings-low.json) |
| `CLAUDE_CODE_EFFORT_LEVEL=low`, `--settings '{"effortLevel":"high"}'` | the variable: `low` | [captures/claude-2.1.346/env-low-settings-high.json](harness-settings/captures/claude-2.1.346/env-low-settings-high.json) |
| `CLAUDE_CODE_EFFORT_LEVEL=high`, `--settings '{"effortLevel":"low"}'` | the variable: `high` | [captures/claude-2.1.346/env-high-settings-low.json](harness-settings/captures/claude-2.1.346/env-high-settings-low.json) |
| `--effort low`, `CLAUDE_CODE_EFFORT_LEVEL=auto` | the variable: no `output_config` | [captures/claude-2.1.346/flag-low-env-auto.json](harness-settings/captures/claude-2.1.346/flag-low-env-auto.json) |
| `--effort low`, `CLAUDE_CODE_EFFORT_LEVEL=bogus` | the flag: `low` | [captures/claude-2.1.346/flag-low-env-bogus.json](harness-settings/captures/claude-2.1.346/flag-low-env-bogus.json) |
| `--effort low`, `CLAUDE_CODE_EFFORT_LEVEL=` (empty) | the flag: `low` | [captures/claude-2.1.346/flag-low-env-empty.json](harness-settings/captures/claude-2.1.346/flag-low-env-empty.json) |
| `--effort low`, `CLAUDE_CODE_EXTRA_BODY` effort `high` | the variable: `high` | [captures/claude-2.1.346/flag-low-extra-body-high.json](harness-settings/captures/claude-2.1.346/flag-low-extra-body-high.json) |
| `--effort high`, `--settings '{"maxEffortLevel":"low"}'` | the cap: `low` | [captures/claude-2.1.346/max-effort-level-low-flag-high-opus-5-5.json](harness-settings/captures/claude-2.1.346/max-effort-level-low-flag-high-opus-5-5.json) |
| `MAX_THINKING_TOKENS=0`, `alwaysThinkingEnabled: true` | the variable: `disabled` | [captures/claude-2.1.346/mtt-0-always-thinking-true-sonnet-5.json](harness-settings/captures/claude-2.1.346/mtt-0-always-thinking-true-sonnet-5.json) |
| `MAX_THINKING_TOKENS=8000`, `alwaysThinkingEnabled: false` | the variable: `adaptive` | [captures/claude-2.1.346/mtt-8000-always-thinking-false-sonnet-5.json](harness-settings/captures/claude-2.1.346/mtt-8000-always-thinking-false-sonnet-5.json) |
| `MAX_THINKING_TOKENS=` (empty), `alwaysThinkingEnabled: false` | the setting: `disabled` | [captures/claude-2.1.346/mtt-empty-always-thinking-false-sonnet-5.json](harness-settings/captures/claude-2.1.346/mtt-empty-always-thinking-false-sonnet-5.json) |
| `CLAUDE_CODE_DISABLE_THINKING=1`, `alwaysThinkingEnabled: true` | the variable: `thinking` left out | [captures/claude-2.1.346/disable-thinking-always-thinking-true-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-always-thinking-true-sonnet-5.json) |
| `CLAUDE_CODE_DISABLE_THINKING=1`, `MAX_THINKING_TOKENS=8000` | `CLAUDE_CODE_DISABLE_THINKING`: `thinking` left out | [captures/claude-2.1.346/disable-thinking-mtt-8000-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-mtt-8000-sonnet-5.json) |
| `--effort low`, `alwaysThinkingEnabled: false`, `MAX_THINKING_TOKENS=0` | all three apply: `{effort: low}` and `{type: disabled}` | [captures/claude-2.1.346/flag-low-always-thinking-false-mtt-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/flag-low-always-thinking-false-mtt-0-sonnet-5.json) |

The order, highest first:

| Field | Order |
|---|---|
| `output_config.effort` | `CLAUDE_CODE_EXTRA_BODY`, then `CLAUDE_CODE_EFFORT_LEVEL` (a value `claude` knows; empty and unknown values count as unset), then `--effort`, then `effortLevel` in `--settings`. `maxEffortLevel` caps `--effort` |
| `thinking` | `CLAUDE_CODE_EXTRA_BODY`, then `CLAUDE_CODE_DISABLE_THINKING=1`, then a non-empty `MAX_THINKING_TOKENS`, then `alwaysThinkingEnabled` in `--settings` |

### Recommended declaration

```yaml
inference_settings:
  effort: [low, medium, high, xhigh, max]
  thinking: [enabled]
models:
  claude-opus-5:     {effort: [low, medium, high, xhigh, max], thinking: [enabled, disabled]}
  claude-sonnet-5:   {effort: [low, medium, high, xhigh, max], thinking: [enabled, disabled]}
  claude-opus-4-8:   {effort: [low, medium, high, xhigh, max], thinking: [enabled, disabled]}
  claude-opus-4-7:   {effort: [low, medium, high, xhigh, max], thinking: [enabled, disabled]}
  claude-opus-4-6:   {effort: [low, medium, high, max], thinking: [enabled, disabled]}
  claude-sonnet-4-6: {effort: [low, medium, high, max], thinking: [enabled, disabled]}
  claude-opus-4-5:   {effort: [low, medium, high], thinking: [enabled, disabled]}
  claude-sonnet-4-5: {effort: [], thinking: [enabled, disabled]}
  claude-haiku-4-5:  {effort: [], thinking: [enabled, disabled]}
```

`claude-fable-5-2`, `claude-fable-5-1`, `claude-fable-5`, `claude-opus-5-5`, `claude-sonnet-5-5`,
`claude-haiku-5-5`, unlisted ids and a launch with no model take `inference_settings`: all five
effort values reach their request and no off switch works on them.

| Value | In or out | Why |
|---|---|---|
| `low`, `medium`, `high` | in, except on `claude-sonnet-4-5` and `claude-haiku-4-5` | each reaches `output_config.effort` on every other model; those two get no `output_config` |
| `xhigh` | in, except on `claude-opus-4-6`, `claude-sonnet-4-6`, `claude-opus-4-5` and the two 4.5 ids without effort | `claude` sends `high` for it on those three |
| `max` | in, except on `claude-opus-4-5` and the two 4.5 ids without effort | `claude` sends `high` for it on `claude-opus-4-5` |
| `ultracode` | out | it is a mode, not an effort level: it sends `xhigh` or `high` depending on the model, the same field another declared value already sends |
| `none`, `auto`, `minimal`, unknown words | out | `--effort` warns and ignores them |
| thinking `enabled` | in on every model | `alwaysThinkingEnabled: true` leaves thinking on, `adaptive` or `enabled` with a budget, on every model |
| thinking `disabled` | in on the nine models of the `models` block only | there `alwaysThinkingEnabled: false` and `MAX_THINKING_TOKENS=0` send `{type: disabled}`; on every other model they are dropped silently or only leave `thinking` out |

How the driver carries a declared value:

| Value | Flag | Environment the driver sets in its plan's `env_set` | Evidence |
|---|---|---|---|
| `effort: <v>` | `--effort <v>` | `CLAUDE_CODE_EFFORT_LEVEL=<v>`. The variable outranks the flag, and the runtime applies `env_set` after the capsule's `env.allow` values, so a capsule that allows `CLAUDE_CODE_EFFORT_LEVEL` cannot override the manifest | [captures/claude-2.1.346/flag-low-env-high.json](harness-settings/captures/claude-2.1.346/flag-low-env-high.json), [captures/claude-2.1.346/env-effort-low-opus-5-5.json](harness-settings/captures/claude-2.1.346/env-effort-low-opus-5-5.json) |
| `thinking: disabled` | `--settings '{"alwaysThinkingEnabled":false}'` | `MAX_THINKING_TOKENS=0` and `CLAUDE_CODE_DISABLE_THINKING=0` | [captures/claude-2.1.346/flag-low-always-thinking-false-mtt-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/flag-low-always-thinking-false-mtt-0-sonnet-5.json), [captures/claude-2.1.346/disable-thinking-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-0-sonnet-5.json) |
| `thinking: enabled` | `--settings '{"alwaysThinkingEnabled":true}'` | `MAX_THINKING_TOKENS=` (empty, which `claude` reads as unset) and `CLAUDE_CODE_DISABLE_THINKING=0` | [captures/claude-2.1.346/always-thinking-true-sonnet-5.json](harness-settings/captures/claude-2.1.346/always-thinking-true-sonnet-5.json), [captures/claude-2.1.346/mtt-empty-always-thinking-false-sonnet-5.json](harness-settings/captures/claude-2.1.346/mtt-empty-always-thinking-false-sonnet-5.json), [captures/claude-2.1.346/disable-thinking-0-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-0-sonnet-5.json) |
| any `effort` or `thinking` | none | `CLAUDE_CODE_EXTRA_BODY={}`, or refuse a capsule whose `env.allow` names `CLAUDE_CODE_EXTRA_BODY`: it outranks every flag, variable and setting above | [captures/claude-2.1.346/extra-body-empty-object-opus-5-5.json](harness-settings/captures/claude-2.1.346/extra-body-empty-object-opus-5-5.json), [captures/claude-2.1.346/flag-low-extra-body-high.json](harness-settings/captures/claude-2.1.346/flag-low-extra-body-high.json) |

`env_set` can set a variable but cannot remove one, so the driver neutralises a capsule's value
with `0`, empty or `{}`: each capture above shows that value changes nothing. The order in which
the runtime builds the harness environment is in murmur's
`crates/capsule-runtime/src/agent/process.rs`, `build_harness_env`.

### Unknowns

| Question | Why it is unknown |
|---|---|
| Which effort values and thinking shapes the real Messages API accepts per model | not observable: the mock accepts any body. Card 4e625029 holds the API side for thinking |
| What a model that thinks by default does when `CLAUDE_CODE_DISABLE_THINKING=1` leaves `thinking` out | not observable: the mock answers any body the same way |
| Whether a remote model catalog changes these per-model rows for a signed-in account | not observed: the runs used an API key against the mock, and `claude` asked the mock for no catalog |
| Whether `maxEffortLevel` also caps `CLAUDE_CODE_EFFORT_LEVEL` | not probed: only `maxEffortLevel` with `--effort` was run |
| Behaviour under a `claude` OAuth subscription login | not probed: would send the operator's login to a test endpoint or spend a subscription turn |

## codex 0.177.1

Every case runs `driver-codex-cli`'s argv: `codex exec --json --skip-git-repo-check
--ignore-user-config --strict-config -s read-only -c approval_policy="never"` with its fixed
overrides, pointed at the mock as a custom Responses provider, `-m gpt-5.4` unless the case names
another model. `codex` holds a bundled model catalog (`codex debug models --bundled`) with a
default effort and an effort list per model; `gpt-5.4`, `gpt-4.1` and `mock-model` are not in it.

### Effort

| Value of `-c model_reasoning_effort=…` | Accepted by `codex` | What reached `reasoning.effort` | Models | Evidence |
|---|---|---|---|---|
| `none` | yes | `none` | every model probed | [captures/codex-0.177.1/effort-none.json](harness-settings/captures/codex-0.177.1/effort-none.json), [captures/codex-0.177.1/effort-none-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-none-gpt-5.6-luna.json), [captures/codex-0.177.1/effort-none-gpt-5.5.json](harness-settings/captures/codex-0.177.1/effort-none-gpt-5.5.json), [captures/codex-0.177.1/effort-none-gpt-6.2-sol.json](harness-settings/captures/codex-0.177.1/effort-none-gpt-6.2-sol.json) |
| `minimal` | yes | `minimal` | every model probed | [captures/codex-0.177.1/effort-minimal.json](harness-settings/captures/codex-0.177.1/effort-minimal.json), [captures/codex-0.177.1/effort-minimal-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-minimal-gpt-5.6-luna.json) |
| `low` | yes | `low` | every model probed | [captures/codex-0.177.1/effort-low.json](harness-settings/captures/codex-0.177.1/effort-low.json), [captures/codex-0.177.1/effort-low-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-low-gpt-5.6-luna.json) |
| `medium` | yes | `medium` | every model probed | [captures/codex-0.177.1/effort-medium.json](harness-settings/captures/codex-0.177.1/effort-medium.json), [captures/codex-0.177.1/effort-medium-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-medium-gpt-5.6-luna.json) |
| `high` | yes | `high` | every model probed, `gpt-4.1` and `mock-model` included | [captures/codex-0.177.1/effort-high.json](harness-settings/captures/codex-0.177.1/effort-high.json), [captures/codex-0.177.1/effort-high-gpt-4.1.json](harness-settings/captures/codex-0.177.1/effort-high-gpt-4.1.json), [captures/codex-0.177.1/effort-high-unknown-model.json](harness-settings/captures/codex-0.177.1/effort-high-unknown-model.json) |
| `xhigh` | yes | `xhigh` | every model probed | [captures/codex-0.177.1/effort-xhigh.json](harness-settings/captures/codex-0.177.1/effort-xhigh.json), [captures/codex-0.177.1/effort-xhigh-gpt-5.5.json](harness-settings/captures/codex-0.177.1/effort-xhigh-gpt-5.5.json) |
| `max` | yes | `max`, also on `gpt-5.5`, whose catalog entry stops at `xhigh` | every model probed | [captures/codex-0.177.1/effort-max.json](harness-settings/captures/codex-0.177.1/effort-max.json), [captures/codex-0.177.1/effort-max-gpt-5.5.json](harness-settings/captures/codex-0.177.1/effort-max-gpt-5.5.json) |
| `ultra` | yes, no warning | never `ultra`: `medium` on `gpt-5.4`, `xhigh` on `gpt-5.5`, `max` on `gpt-5.6-luna`, `xhigh` on `gpt-6.2-sol` | every model probed | [captures/codex-0.177.1/effort-ultra.json](harness-settings/captures/codex-0.177.1/effort-ultra.json), [captures/codex-0.177.1/effort-ultra-gpt-5.5.json](harness-settings/captures/codex-0.177.1/effort-ultra-gpt-5.5.json), [captures/codex-0.177.1/effort-ultra-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-ultra-gpt-5.6-luna.json), [captures/codex-0.177.1/effort-ultra-gpt-6.2-sol.json](harness-settings/captures/codex-0.177.1/effort-ultra-gpt-6.2-sol.json) |
| `persistent` | yes, no warning | `disabled` | every model probed | [captures/codex-0.177.1/effort-persistent.json](harness-settings/captures/codex-0.177.1/effort-persistent.json), [captures/codex-0.177.1/effort-persistent-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-persistent-gpt-5.6-luna.json) |
| `bogus` | yes under `--strict-config`, exit 0, nothing on stderr | `bogus`, forwarded as is | every model probed | [captures/codex-0.177.1/effort-bogus.json](harness-settings/captures/codex-0.177.1/effort-bogus.json), [captures/codex-0.177.1/effort-bogus-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-bogus-gpt-5.6-luna.json) |
| `-c plan_mode_reasoning_effort="low"` | yes | no change: no `effort` | `gpt-5.4` | [captures/codex-0.177.1/plan-mode-effort-low.json](harness-settings/captures/codex-0.177.1/plan-mode-effort-low.json) |

### Thinking

`codex` has no thinking switch separate from effort. Every reasoning-related key the binary names:

| Switch | Value | What reached the request | Evidence |
|---|---|---|---|
| `model_reasoning_effort` | `none` | `reasoning.effort: none`; `summary` and `include` unchanged | [captures/codex-0.177.1/effort-none.json](harness-settings/captures/codex-0.177.1/effort-none.json) |
| `model_reasoning_summary` | `auto`, `concise`, `detailed` | `reasoning.summary` set to the value on `gpt-5.4` and on `gpt-5.6-luna`, whose default sends no summary | [captures/codex-0.177.1/summary-auto.json](harness-settings/captures/codex-0.177.1/summary-auto.json), [captures/codex-0.177.1/summary-concise.json](harness-settings/captures/codex-0.177.1/summary-concise.json), [captures/codex-0.177.1/summary-detailed.json](harness-settings/captures/codex-0.177.1/summary-detailed.json), [captures/codex-0.177.1/summary-detailed-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/summary-detailed-gpt-5.6-luna.json) |
| `model_reasoning_summary` | `none` | `reasoning.summary` left out: `reasoning: {}` on `gpt-5.4` | [captures/codex-0.177.1/summary-none.json](harness-settings/captures/codex-0.177.1/summary-none.json), [captures/codex-0.177.1/summary-none-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/summary-none-gpt-5.6-luna.json) |
| `model_reasoning_summary` | `bogus` | refused before any request, exit 1: ``Error loading config.toml: unknown variant `bogus`, expected one of `auto`, `concise`, `detailed`, `none` `` | [captures/codex-0.177.1/summary-bogus.json](harness-settings/captures/codex-0.177.1/summary-bogus.json) |
| both | `none` | `reasoning: {effort: none}` | [captures/codex-0.177.1/effort-none-summary-none.json](harness-settings/captures/codex-0.177.1/effort-none-summary-none.json) |
| `model_supports_reasoning_summaries` | `true`, `false` | refused before any request, exit 1: ``Error: unknown configuration field `model_supports_reasoning_summaries` for -c/--config. Use a dedicated flag or set the key in config.toml.`` | [captures/codex-0.177.1/supports-summaries-false.json](harness-settings/captures/codex-0.177.1/supports-summaries-false.json), [captures/codex-0.177.1/supports-summaries-true.json](harness-settings/captures/codex-0.177.1/supports-summaries-true.json) |
| `model_reasoning_summary_format` | `experimental` | refused the same way | [captures/codex-0.177.1/summary-format-experimental.json](harness-settings/captures/codex-0.177.1/summary-format-experimental.json) |
| `model_verbosity` | `low` | no change to `reasoning` or `include` | [captures/codex-0.177.1/verbosity-low.json](harness-settings/captures/codex-0.177.1/verbosity-low.json) |
| `hide_agent_reasoning` | `true` | no change | [captures/codex-0.177.1/hide-agent-reasoning-true.json](harness-settings/captures/codex-0.177.1/hide-agent-reasoning-true.json) |
| `show_raw_agent_reasoning` | `true` | no change | [captures/codex-0.177.1/show-raw-agent-reasoning-true.json](harness-settings/captures/codex-0.177.1/show-raw-agent-reasoning-true.json) |

`include` is `[reasoning.encrypted_content]` in every capture that made a request.

### Per model

| Model | Default effort sent | Effort values that reach the request | Reasoning sent by default | Off switch that works | Evidence |
|---|---|---|---|---|---|
| `gpt-5.4` (not in the catalog) | none: no `effort` | `none` `minimal` `low` `medium` `high` `xhigh` `max`, and any string | `{summary: auto}` | `model_reasoning_effort="none"` sends `effort: none` | [captures/codex-0.177.1/base.json](harness-settings/captures/codex-0.177.1/base.json), [captures/codex-0.177.1/effort-none.json](harness-settings/captures/codex-0.177.1/effort-none.json) |
| `gpt-5.6-luna` | `medium` | the same | `{effort: medium, context: all_turns}` | the same | [captures/codex-0.177.1/base-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/base-gpt-5.6-luna.json), [captures/codex-0.177.1/effort-none-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-none-gpt-5.6-luna.json) |
| `gpt-5.5` | `medium` | the same | `{effort: medium}` | the same | [captures/codex-0.177.1/base-gpt-5.5.json](harness-settings/captures/codex-0.177.1/base-gpt-5.5.json), [captures/codex-0.177.1/effort-none-gpt-5.5.json](harness-settings/captures/codex-0.177.1/effort-none-gpt-5.5.json) |
| `gpt-6.2-sol` | `low` | the same | `{effort: low, context: all_turns}` | the same | [captures/codex-0.177.1/base-gpt-6.2-sol.json](harness-settings/captures/codex-0.177.1/base-gpt-6.2-sol.json), [captures/codex-0.177.1/effort-none-gpt-6.2-sol.json](harness-settings/captures/codex-0.177.1/effort-none-gpt-6.2-sol.json) |
| `gpt-4.1` (not in the catalog) | none | `high` probed | `{summary: auto}` | `unknown — not probed on this id` | [captures/codex-0.177.1/base-gpt-4.1.json](harness-settings/captures/codex-0.177.1/base-gpt-4.1.json), [captures/codex-0.177.1/effort-high-gpt-4.1.json](harness-settings/captures/codex-0.177.1/effort-high-gpt-4.1.json) |
| `mock-model` (not in the catalog) | none | `high` probed | `{summary: auto}` | `unknown — not probed on this id` | [captures/codex-0.177.1/base-unknown-model.json](harness-settings/captures/codex-0.177.1/base-unknown-model.json), [captures/codex-0.177.1/effort-high-unknown-model.json](harness-settings/captures/codex-0.177.1/effort-high-unknown-model.json) |

### Precedence

| Two settings | Which reached the request | Evidence |
|---|---|---|
| `~/.codex/config.toml` effort `low` and summary `detailed`, with `--ignore-user-config` | neither: the file is not read | [captures/codex-0.177.1/config-toml-effort-low.json](harness-settings/captures/codex-0.177.1/config-toml-effort-low.json) |
| `~/.codex/config.toml` effort `low`, `-c model_reasoning_effort="high"`, with `--ignore-user-config` | `-c`: `high` | [captures/codex-0.177.1/config-toml-effort-low-flag-high.json](harness-settings/captures/codex-0.177.1/config-toml-effort-low-flag-high.json) |
| `~/.codex/config.toml` effort `low` and summary `detailed`, without `--ignore-user-config` | the file: `{effort: low, summary: detailed}` | [captures/codex-0.177.1/user-config-effort-low.json](harness-settings/captures/codex-0.177.1/user-config-effort-low.json) |
| `~/.codex/config.toml` effort `low`, `-c model_reasoning_effort="high"`, without `--ignore-user-config` | `-c`: `high` | [captures/codex-0.177.1/user-config-effort-low-flag-high.json](harness-settings/captures/codex-0.177.1/user-config-effort-low-flag-high.json) |
| `CODEX_REASONING_EFFORT`, `MODEL_REASONING_EFFORT`, `OPENAI_REASONING_EFFORT` set to `low` | none of them: no `effort`. The binary names no variable that sets effort | [captures/codex-0.177.1/env-effort-low.json](harness-settings/captures/codex-0.177.1/env-effort-low.json) |

### Recommended declaration

```yaml
inference_settings:
  effort: [none, minimal, low, medium, high, xhigh, max]
```

| Value | In or out | Why |
|---|---|---|
| `none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max` | in | each reaches `reasoning.effort` as written on every model probed |
| `ultra` | out | `codex` never sends it: it sends `medium`, `xhigh` or `max` depending on the model |
| `persistent` | out | `codex` sends `disabled`, a word other than the one declared |
| unknown words | out | `codex` forwards them unchecked; the provider is left to refuse them |
| `thinking` | none declared | `codex` has no thinking switch separate from effort. `model_reasoning_effort="none"` is the value that asks for no reasoning |

The driver carries `effort: <v>` as `-c model_reasoning_effort="<v>"`. No environment variable
sets effort, and `--ignore-user-config` keeps `config.toml` out, so the flag alone decides.

### Unknowns

| Question | Why it is unknown |
|---|---|
| Which real models honour `none`, and which accept `minimal` or `max` | `unknown — the mock accepts any value` |
| What the provider does with `effort: disabled` from `persistent` | `unknown — the mock accepts any value` |
| Whether `model_verbosity` reaches the request | not captured: `text.verbosity` is outside the fields a capture keeps |
| Whether a refreshed remote model catalog changes the per-model defaults for a signed-in account | not observed: every run used `--ignore-user-config` and a custom provider |
| Behaviour under a ChatGPT login | not probed: would send the operator's login to a test endpoint or spend a subscription turn |

## grok 1.0.77

Every case runs `grok --prompt-file <task> --output-format streaming-messages-json
--no-auto-update --disable-web-search --no-subagents [-m <m>]` with `driver-grok-build`'s 18
environment switches, `XAI_API_KEY=xai-test` and `GROK_XAI_API_BASE_URL` pointing at the mock.
Each turn makes two requests: a session-title request (`max_output_tokens: 100`, always on the
default model `grok-4.6`, never carrying effort) and the turn request.

`grok`'s effort menu per model comes from the endpoint's `GET /v1/models` row (`reasoning_efforts`)
when the endpoint lists models, and from a list built into the binary when it lists none. The mock
lists none unless a case says otherwise, so the rows below are the built-in list.

| Endpoint's `/v1/models` | Models `grok models` lists | Evidence |
|---|---|---|
| empty | `grok-4.6 (default)`, `grok-4.5` | [captures/grok-1.0.77/models.json](harness-settings/captures/grok-1.0.77/models.json) |
| `grok-mock-1` | `grok-mock-1 (default)` | [captures/grok-1.0.77/models-mock-list.json](harness-settings/captures/grok-1.0.77/models-mock-list.json) |

### Effort

| Value of `--reasoning-effort` | Accepted by `grok` | What reached `reasoning.effort` | Models | Evidence |
|---|---|---|---|---|
| `none` | refused, exit 1, no request: `Error: --effort/--reasoning-effort: unknown effort level 'none'; use one of: xhigh, high, medium, low` (`… high, medium, low` on `grok-4.5`) | nothing | `grok-4.6`, `grok-4.5`, no `-m` | [captures/grok-1.0.77/effort-none-g46.json](harness-settings/captures/grok-1.0.77/effort-none-g46.json), [captures/grok-1.0.77/effort-none-g45.json](harness-settings/captures/grok-1.0.77/effort-none-g45.json), [captures/grok-1.0.77/effort-none-no-model.json](harness-settings/captures/grok-1.0.77/effort-none-no-model.json) |
| `minimal` | refused the same way | nothing | the same | [captures/grok-1.0.77/effort-minimal-g46.json](harness-settings/captures/grok-1.0.77/effort-minimal-g46.json), [captures/grok-1.0.77/effort-minimal-g45.json](harness-settings/captures/grok-1.0.77/effort-minimal-g45.json) |
| `low` | yes | `low` | `grok-4.6`, `grok-4.5` | [captures/grok-1.0.77/effort-low-g46.json](harness-settings/captures/grok-1.0.77/effort-low-g46.json), [captures/grok-1.0.77/effort-low-g45.json](harness-settings/captures/grok-1.0.77/effort-low-g45.json) |
| `medium` | yes | `medium` | `grok-4.6`, `grok-4.5` | [captures/grok-1.0.77/effort-medium-g46.json](harness-settings/captures/grok-1.0.77/effort-medium-g46.json), [captures/grok-1.0.77/effort-medium-g45.json](harness-settings/captures/grok-1.0.77/effort-medium-g45.json) |
| `high` | yes | `high` | `grok-4.6`, `grok-4.5` | [captures/grok-1.0.77/effort-high-g46.json](harness-settings/captures/grok-1.0.77/effort-high-g46.json), [captures/grok-1.0.77/effort-high-g45.json](harness-settings/captures/grok-1.0.77/effort-high-g45.json) |
| `xhigh` | yes on `grok-4.6`; refused on `grok-4.5`: `Error: --effort/--reasoning-effort: unknown effort level 'xhigh'; use one of: high, medium, low` | `xhigh` on `grok-4.6` | `grok-4.6` | [captures/grok-1.0.77/effort-xhigh-g46.json](harness-settings/captures/grok-1.0.77/effort-xhigh-g46.json), [captures/grok-1.0.77/effort-xhigh-g45.json](harness-settings/captures/grok-1.0.77/effort-xhigh-g45.json) |
| `max` | refused the same way | nothing | `grok-4.6`, `grok-4.5`, no `-m` | [captures/grok-1.0.77/effort-max-g46.json](harness-settings/captures/grok-1.0.77/effort-max-g46.json), [captures/grok-1.0.77/effort-max-g45.json](harness-settings/captures/grok-1.0.77/effort-max-g45.json) |
| `bogus` | refused, exit 1, no request: `Error: --effort/--reasoning-effort: unknown effort level 'bogus'; use one of: xhigh, high, medium, low` | nothing | the same | [captures/grok-1.0.77/effort-bogus-g46.json](harness-settings/captures/grok-1.0.77/effort-bogus-g46.json), [captures/grok-1.0.77/effort-bogus-g45.json](harness-settings/captures/grok-1.0.77/effort-bogus-g45.json) |
| `none`, `minimal`, `low`, `max` on a served row whose `reasoning_efforts` lists `none`, `minimal`, `low` (default) and `max` | yes | the value as written | `grok-mock-1` | [captures/grok-1.0.77/served-menu-effort-none.json](harness-settings/captures/grok-1.0.77/served-menu-effort-none.json), [captures/grok-1.0.77/served-menu-effort-minimal.json](harness-settings/captures/grok-1.0.77/served-menu-effort-minimal.json), [captures/grok-1.0.77/served-menu-effort-max.json](harness-settings/captures/grok-1.0.77/served-menu-effort-max.json) |
| `xhigh` on a served `grok-4.5` row with no `reasoning_efforts` | warned and ignored: `warning: grok-4.5 has no effort levels; ignoring --effort/--reasoning-effort xhigh` | no `effort` | `grok-4.5` | [captures/grok-1.0.77/served-list-g45-effort-xhigh.json](harness-settings/captures/grok-1.0.77/served-list-g45-effort-xhigh.json) |
| `low` on an id the menu does not list | refused, exit 1: `warning: grok-mock-2 isn't in the model catalog; ignoring --effort/--reasoning-effort low`, then the model itself is refused | nothing | `grok-mock-2` | [captures/grok-1.0.77/unlisted-model-effort-low.json](harness-settings/captures/grok-1.0.77/unlisted-model-effort-low.json), [captures/grok-1.0.77/unlisted-model-base.json](harness-settings/captures/grok-1.0.77/unlisted-model-base.json) |

### Thinking

`grok` has no thinking switch. `reasoning.summary` is `concise` in every request.

| Switch | Value | What reached the request | Evidence |
|---|---|---|---|
| `--reasoning-effort` | `none` | refused before any request with the built-in list; `effort: none` from a served row that lists it | [captures/grok-1.0.77/effort-none-g46.json](harness-settings/captures/grok-1.0.77/effort-none-g46.json), [captures/grok-1.0.77/served-menu-effort-none.json](harness-settings/captures/grok-1.0.77/served-menu-effort-none.json) |
| `GROK_SHOW_THINKING_BLOCKS` | `1` | no change | [captures/grok-1.0.77/show-thinking-blocks-g46.json](harness-settings/captures/grok-1.0.77/show-thinking-blocks-g46.json) |
| `GROK_LONG_REASONING_REMINDER` | `0` | no change | [captures/grok-1.0.77/long-reasoning-reminder-off-g46.json](harness-settings/captures/grok-1.0.77/long-reasoning-reminder-off-g46.json) |
| `GROK_REASONING_EFFORT`, `GROK_EFFORT` (named by no flag or doc in the binary) | `low` | no change | [captures/grok-1.0.77/env-reasoning-effort-low-g46.json](harness-settings/captures/grok-1.0.77/env-reasoning-effort-low-g46.json) |

`grok --help` names `--reasoning-effort` (alias `--effort`) and `--include-partial-messages` (which
streams thinking deltas to the output and changes nothing in the request). The binary names no
other thinking setting.

### Per model

| Model | Default effort sent | Effort values that reach the request | Thinking sent by default | Off switch that works | Evidence |
|---|---|---|---|---|---|
| `grok-4.6` | `high` | `low`, `medium`, `high`, `xhigh` | `reasoning: {effort: high, summary: concise}` | none | [captures/grok-1.0.77/base-g46.json](harness-settings/captures/grok-1.0.77/base-g46.json), [captures/grok-1.0.77/effort-xhigh-g46.json](harness-settings/captures/grok-1.0.77/effort-xhigh-g46.json), [captures/grok-1.0.77/effort-none-g46.json](harness-settings/captures/grok-1.0.77/effort-none-g46.json) |
| `grok-4.5` | `high` | `low`, `medium`, `high` | `reasoning: {effort: high, summary: concise}` | none | [captures/grok-1.0.77/base-g45.json](harness-settings/captures/grok-1.0.77/base-g45.json), [captures/grok-1.0.77/effort-xhigh-g45.json](harness-settings/captures/grok-1.0.77/effort-xhigh-g45.json), [captures/grok-1.0.77/effort-none-g45.json](harness-settings/captures/grok-1.0.77/effort-none-g45.json) |
| no `-m` (sends `grok-4.6`) | `high` | `low`, `medium`, `high`, `xhigh` | the same | none | [captures/grok-1.0.77/base-no-model.json](harness-settings/captures/grok-1.0.77/base-no-model.json), [captures/grok-1.0.77/effort-xhigh-no-model.json](harness-settings/captures/grok-1.0.77/effort-xhigh-no-model.json) |
| `grok-mock-1` served with `reasoning_efforts` | the row's default, `low` | the row's list, `none` included | `reasoning: {effort: low, summary: concise}` | `--reasoning-effort none`, when the row lists it | [captures/grok-1.0.77/served-menu-base.json](harness-settings/captures/grok-1.0.77/served-menu-base.json), [captures/grok-1.0.77/served-menu-effort-none.json](harness-settings/captures/grok-1.0.77/served-menu-effort-none.json) |

The session-title request carries `reasoning: {summary: concise}` and no effort, whatever the turn
sets.

### Precedence

| Two settings | Which reached the request | Evidence |
|---|---|---|
| `GROK_CONFIG={"models":{"default_reasoning_effort":"low"}}`, no flag | the overlay: `low` | [captures/grok-1.0.77/grok-config-effort-low-g46.json](harness-settings/captures/grok-1.0.77/grok-config-effort-low-g46.json), [captures/grok-1.0.77/grok-config-low-no-model.json](harness-settings/captures/grok-1.0.77/grok-config-low-no-model.json) |
| `GROK_CONFIG` effort `low`, `--reasoning-effort high` | the flag: `high` | [captures/grok-1.0.77/grok-config-low-flag-high-g46.json](harness-settings/captures/grok-1.0.77/grok-config-low-flag-high-g46.json) |
| `~/.grok/config.toml` `[models] default_reasoning_effort = "low"`, no flag | the file: `low` | [captures/grok-1.0.77/config-toml-effort-low-g46.json](harness-settings/captures/grok-1.0.77/config-toml-effort-low-g46.json) |
| that file, `--reasoning-effort high` | the flag: `high` | [captures/grok-1.0.77/config-toml-low-flag-high-g46.json](harness-settings/captures/grok-1.0.77/config-toml-low-flag-high-g46.json) |
| `~/.grok/config.toml` `[model."grok-4.6"] reasoning_effort = "low"`, no flag | the file: `low` | [captures/grok-1.0.77/config-toml-model-effort-low-g46.json](harness-settings/captures/grok-1.0.77/config-toml-model-effort-low-g46.json) |
| that file, `--reasoning-effort high` | the flag: `high` | [captures/grok-1.0.77/config-toml-model-effort-low-flag-high-g46.json](harness-settings/captures/grok-1.0.77/config-toml-model-effort-low-flag-high-g46.json) |
| a `HOME` a `--reasoning-effort low` turn left, no flag | the default: `high`; nothing persists | [captures/grok-1.0.77/after-effort-low-base-g46.json](harness-settings/captures/grok-1.0.77/after-effort-low-base-g46.json) |
| `GROK_DEFAULT_MODEL=grok-4.5`, no `-m` | the variable: the turn runs on `grok-4.5` at `high` | [captures/grok-1.0.77/default-model-env-g45.json](harness-settings/captures/grok-1.0.77/default-model-env-g45.json) |

### Recommended declaration

```yaml
inference_settings:
  effort: [low, medium, high]
models:
  grok-4.6:
    effort: [low, medium, high, xhigh]
```

| Value | In or out | Why |
|---|---|---|
| `low`, `medium`, `high` | in | each reaches `reasoning.effort` on `grok-4.6` and `grok-4.5` |
| `xhigh` | in on `grok-4.6` only | `grok` refuses it on `grok-4.5` |
| `none`, `minimal`, `max` | out | `grok` refuses each before any request on every built-in model |
| unknown words | out | `grok` refuses them |
| `thinking` | none declared | `grok` has no thinking switch, and no effort value on a built-in model turns reasoning off |

The driver carries `effort: <v>` as `--reasoning-effort <v>`. The flag outranks `GROK_CONFIG` and
both `config.toml` keys, so no capsule variable overrides a manifest value. A capsule that points
`grok` at an endpoint serving its own `/v1/models` rows changes which values `grok` accepts.

### Unknowns

| Question | Why it is unknown |
|---|---|
| Which `reasoning_efforts` the real xAI `/v1/models` serves per model, `none` included | not observable: reading it needs a real xAI key |
| Whether a real xAI model honours each effort value | not observable: the mock accepts any value |
| Behaviour under a SuperGrok (grok.com) login | not probed: would send the operator's login to a test endpoint or spend a subscription turn |

## What the shipped drivers do today

### driver-claude-code 0.14.0

| Finding | Detail | Evidence |
|---|---|---|
| no effort switch | the driver accepts only `prompt_suggestions` and never passes `--effort`, `CLAUDE_CODE_EFFORT_LEVEL` or `effortLevel`; the model's own default goes out | [captures/claude-2.1.346/base-opus-5-5.json](harness-settings/captures/claude-2.1.346/base-opus-5-5.json) |
| no thinking switch | the driver never passes `alwaysThinkingEnabled` or `MAX_THINKING_TOKENS`; thinking stays on | [captures/claude-2.1.346/base-sonnet-5.json](harness-settings/captures/claude-2.1.346/base-sonnet-5.json) |
| `env_set` holds only `CLAUDE_CODE_DISABLE_CRON=1` | every variable below reaches `claude` from a capsule that allows it | unknown — a fact of the driver's source, `SCHEDULER_OFF` in `drivers/driver-claude-code/src/lib.rs`, which no request shows |
| `CLAUDE_CODE_EFFORT_LEVEL` | sets effort, and outranks `--effort` | [captures/claude-2.1.346/flag-low-env-high.json](harness-settings/captures/claude-2.1.346/flag-low-env-high.json) |
| `CLAUDE_CODE_EXTRA_BODY` | rewrites `output_config` and `thinking`, outranking every flag and variable | [captures/claude-2.1.346/flag-low-extra-body-high.json](harness-settings/captures/claude-2.1.346/flag-low-extra-body-high.json), [captures/claude-2.1.346/extra-body-thinking-disabled-opus-5-5.json](harness-settings/captures/claude-2.1.346/extra-body-thinking-disabled-opus-5-5.json) |
| `MAX_THINKING_TOKENS` | turns thinking off at `0` and outranks `alwaysThinkingEnabled` | [captures/claude-2.1.346/mtt-8000-always-thinking-false-sonnet-5.json](harness-settings/captures/claude-2.1.346/mtt-8000-always-thinking-false-sonnet-5.json) |
| `CLAUDE_CODE_DISABLE_THINKING` | removes `thinking` from the request | [captures/claude-2.1.346/disable-thinking-sonnet-5.json](harness-settings/captures/claude-2.1.346/disable-thinking-sonnet-5.json) |
| `CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING` | changes `adaptive` to a fixed budget on `claude-opus-4-6` and `claude-sonnet-4-6` | [captures/claude-2.1.346/disable-adaptive-thinking-opus-4-6.json](harness-settings/captures/claude-2.1.346/disable-adaptive-thinking-opus-4-6.json) |

### driver-codex-cli 0.2.0

| Finding | Detail | Evidence |
|---|---|---|
| `reasoning_effort: ultra` accepted | `codex` never sends `ultra`: `medium`, `xhigh` or `max` depending on the model, with no warning | [captures/codex-0.177.1/effort-ultra.json](harness-settings/captures/codex-0.177.1/effort-ultra.json), [captures/codex-0.177.1/effort-ultra-gpt-5.6-luna.json](harness-settings/captures/codex-0.177.1/effort-ultra-gpt-5.6-luna.json) |
| `reasoning_effort: persistent` accepted | `codex` sends `effort: disabled` | [captures/codex-0.177.1/effort-persistent.json](harness-settings/captures/codex-0.177.1/effort-persistent.json) |
| no effort validation in `codex` | `codex` forwards any string under `--strict-config`, so the driver's own list is the only check | [captures/codex-0.177.1/effort-bogus.json](harness-settings/captures/codex-0.177.1/effort-bogus.json) |
| `reasoning_summary` | all four accepted values reach `reasoning.summary` as the driver intends | [captures/codex-0.177.1/summary-concise.json](harness-settings/captures/codex-0.177.1/summary-concise.json), [captures/codex-0.177.1/summary-none.json](harness-settings/captures/codex-0.177.1/summary-none.json) |
| environment | no variable sets effort, and `--ignore-user-config` keeps `config.toml` out | [captures/codex-0.177.1/env-effort-low.json](harness-settings/captures/codex-0.177.1/env-effort-low.json), [captures/codex-0.177.1/config-toml-effort-low.json](harness-settings/captures/codex-0.177.1/config-toml-effort-low.json) |

### driver-grok-build 0.2.0

| Finding | Detail | Evidence |
|---|---|---|
| `reasoning_effort: none` accepted | `grok` refuses it before any request on every built-in model: the turn fails | [captures/grok-1.0.77/effort-none-g46.json](harness-settings/captures/grok-1.0.77/effort-none-g46.json), [captures/grok-1.0.77/effort-none-g45.json](harness-settings/captures/grok-1.0.77/effort-none-g45.json) |
| `reasoning_effort: minimal` accepted | refused the same way | [captures/grok-1.0.77/effort-minimal-g46.json](harness-settings/captures/grok-1.0.77/effort-minimal-g46.json) |
| `reasoning_effort: max` accepted | refused the same way | [captures/grok-1.0.77/effort-max-g46.json](harness-settings/captures/grok-1.0.77/effort-max-g46.json) |
| `reasoning_effort: xhigh` accepted for every model | refused on `grok-4.5` | [captures/grok-1.0.77/effort-xhigh-g45.json](harness-settings/captures/grok-1.0.77/effort-xhigh-g45.json) |
| environment | `GROK_CONFIG` and `~/.grok/config.toml` set effort when the driver passes none, and lose to `--reasoning-effort` when it passes one | [captures/grok-1.0.77/grok-config-effort-low-g46.json](harness-settings/captures/grok-1.0.77/grok-config-effort-low-g46.json), [captures/grok-1.0.77/grok-config-low-flag-high-g46.json](harness-settings/captures/grok-1.0.77/grok-config-low-flag-high-g46.json) |
