#!/usr/bin/env bash
# Probes how `claude`, `codex` and `grok` turn effort and thinking settings into a request.
#
# Usage: probe.sh <claude|codex|grok|all> <scratch dir under /space/scratch/>
#
# Every case runs the real CLI against mock.py on 127.0.0.1 with a fake key, from an empty
# environment and a fresh HOME under the scratch dir, so no token is spent and no stored login is
# read. Each case writes <scratch>/captures/<cli>-<version>/<case>.json (see capture.py).
#
# Environment:
#   CLAUDE_BIN, CODEX_BIN, GROK_BIN   the binary to probe; default: `command -v <cli>`, resolved
#   PROBE_TIMEOUT                     seconds one case may run; default 60
#   PROBE_CASES                       an extended regex; only cases whose name matches it run
set -uo pipefail

HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REFERENCE_CLAUDE=2.1.346
REFERENCE_CODEX=0.177.1
REFERENCE_GROK=1.0.77
TIMEOUT=${PROBE_TIMEOUT:-60}

die() { echo "probe.sh: $*" >&2; exit 2; }

[ $# -eq 2 ] || die "usage: probe.sh <claude|codex|grok|all> <scratch dir under /space/scratch/>"
WHICH=$1
case "$WHICH" in claude|codex|grok|all) ;; *) die "unknown CLI '$WHICH': use claude, codex, grok or all" ;; esac
SCRATCH=$(realpath -m -- "$2")
case "$SCRATCH" in
  /space/scratch/?*) ;;
  *) die "refusing scratch dir '$2': it must be inside /space/scratch/" ;;
esac

mkdir -p "$SCRATCH" || die "cannot create $SCRATCH"
RUN=$(mktemp -d "$SCRATCH/run.XXXXXX") || die "cannot create a run dir in $SCRATCH"
CAPTURES="$SCRATCH/captures"

MOCK_PID=""
stop_mock() {
  if [ -n "$MOCK_PID" ]; then
    kill "$MOCK_PID" 2>/dev/null
    wait "$MOCK_PID" 2>/dev/null
    MOCK_PID=""
  fi
}
trap stop_mock EXIT
trap 'exit 130' INT TERM HUP

# start_mock <dir> <model list>: starts mock.py logging to <dir>/log; sets PORT.
start_mock() {
  local dir=$1 models=$2
  mkdir -p "$dir/log"
  MOCK_MODELS="$models" python3 -I "$HERE/mock.py" "$dir/log" "$dir/port" &
  MOCK_PID=$!
  local i
  for i in $(seq 1 100); do
    [ -s "$dir/port" ] && break
    kill -0 "$MOCK_PID" 2>/dev/null || die "mock.py exited before listening"
    sleep 0.05
  done
  [ -s "$dir/port" ] || die "mock.py did not start listening"
  PORT=$(cat "$dir/port")
}

resolve_bin() {
  local override=$1 name=$2 path
  if [ -n "$override" ]; then path=$override; else path=$(command -v "$name") || return 1; fi
  readlink -f -- "$path"
}

selected() { [ "$WHICH" = all ] || [ "$WHICH" = "$1" ]; }

announce=()
if selected claude; then
  CLAUDE=$(resolve_bin "${CLAUDE_BIN:-}" claude) || die "no claude binary"
  CLAUDE_VERSION=$("$CLAUDE" --version 2>/dev/null | awk '{print $1}')
  note="reference $REFERENCE_CLAUDE"; [ "$CLAUDE_VERSION" = "$REFERENCE_CLAUDE" ] || note="DIFFERS from reference $REFERENCE_CLAUDE"
  announce+=("claude $CLAUDE_VERSION ($note)")
fi
if selected codex; then
  CODEX=$(resolve_bin "${CODEX_BIN:-}" codex) || die "no codex binary"
  CODEX_VERSION=$("$CODEX" --version 2>/dev/null | awk '{print $2}')
  note="reference $REFERENCE_CODEX"; [ "$CODEX_VERSION" = "$REFERENCE_CODEX" ] || note="DIFFERS from reference $REFERENCE_CODEX"
  announce+=("codex $CODEX_VERSION ($note)")
fi
if selected grok; then
  GROK=$(resolve_bin "${GROK_BIN:-}" grok) || die "no grok binary"
  GROK_VERSION=$("$GROK" --version 2>/dev/null | awk '{print $2}')
  note="reference $REFERENCE_GROK"; [ "$GROK_VERSION" = "$REFERENCE_GROK" ] || note="DIFFERS from reference $REFERENCE_GROK"
  announce+=("grok $GROK_VERSION ($note)")
fi
echo "versions: $(printf '%s; ' "${announce[@]}" | sed 's/; $//')"
echo "run dir: $RUN"
echo "captures: $CAPTURES"

# Per-case setup, each reset after the case runs:
#   CASE_MODELS     what the mock's GET /v1/models serves (see mock.py's MOCK_MODELS)
#   CASE_FILES      "path=content" items written under the case's HOME before the run
#   CASE_HOME_FROM  an earlier case of the same CLI whose HOME this case starts from
CASE_MODELS=""
CASE_FILES=()
CASE_HOME_FROM=""
reset_case() { CASE_MODELS=""; CASE_FILES=(); CASE_HOME_FROM=""; }

# Every case PROBE_CASES skips is remembered, so a selected case whose CASE_HOME_FROM names it can
# run it first. Keyed by "<cli>/<case>"; each value is a `declare`-able snapshot of the call.
declare -A SKIPPED=()

# run_case <cli> <case> [NAME=value ...] -- [arg ...]
# Runs one case and writes its capture. In args, @PORT@ is the mock's port and @DIR@ the case dir.
run_case() {
  local cli=$1 case_name=$2; shift 2
  local env_pairs=() args=()
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do env_pairs+=("$1"); shift; done
  [ $# -gt 0 ] && shift
  if [ -z "${FORCE_CASE:-}" ] && [ -n "${PROBE_CASES:-}" ] && ! [[ "$case_name" =~ $PROBE_CASES ]]; then
    SKIPPED["$cli/$case_name"]="$(declare -p CASE_MODELS CASE_FILES CASE_HOME_FROM); RERUN=($(printf '%q ' "${env_pairs[@]}" -- "$@"))"
    reset_case
    return 0
  fi
  local dir="$RUN/$cli/$case_name"
  if [ -n "$CASE_HOME_FROM" ] && [ ! -d "$RUN/$cli/$CASE_HOME_FROM/home" ] && [ -n "${SKIPPED[$cli/$CASE_HOME_FROM]:-}" ]; then
    rerun_skipped "$cli" "$CASE_HOME_FROM" "$case_name" || return
  fi
  mkdir -p "$dir/work"
  if [ -n "$CASE_HOME_FROM" ]; then
    [ -d "$RUN/$cli/$CASE_HOME_FROM/home" ] || die "$case_name: no HOME from case $CASE_HOME_FROM"
    cp -a "$RUN/$cli/$CASE_HOME_FROM/home" "$dir/home"
    printf '%s' "$CASE_HOME_FROM" > "$dir/home_from"
  else
    mkdir -p "$dir/home"
  fi
  local item
  : > "$dir/files"
  for item in "${CASE_FILES[@]}"; do
    mkdir -p "$(dirname "$dir/home/${item%%=*}")"
    printf '%s' "${item#*=}" > "$dir/home/${item%%=*}"
    printf '%s\0' "$item" >> "$dir/files"
  done
  [ -n "$CASE_MODELS" ] && printf '%s' "$CASE_MODELS" > "$dir/models"
  start_mock "$dir" "$CASE_MODELS"
  local a
  for a in "$@"; do a=${a//@PORT@/$PORT}; args+=("${a//@DIR@/$dir}"); done
  local i
  for i in "${!env_pairs[@]}"; do env_pairs[i]=${env_pairs[i]//@DIR@/$dir}; done

  local bin version base_env=()
  case "$cli" in
    claude)
      bin=$CLAUDE; version=$CLAUDE_VERSION
      base_env=(ANTHROPIC_BASE_URL="http://127.0.0.1:$PORT" ANTHROPIC_API_KEY=sk-ant-fake)
      ;;
    codex)
      bin=$CODEX; version=$CODEX_VERSION
      base_env=(MOCK_KEY=x)
      ;;
    grok)
      bin=$GROK; version=$GROK_VERSION
      base_env=(XAI_API_KEY=xai-test GROK_XAI_API_BASE_URL="http://127.0.0.1:$PORT/v1" "${GROK_ENV_SWITCHES[@]}")
      printf 'hi' > "$dir/task.md"
      ;;
  esac
  if [ ${#args[@]} -gt 0 ]; then printf '%s\0' "${args[@]}" > "$dir/argv"; else : > "$dir/argv"; fi
  if [ ${#env_pairs[@]} -gt 0 ]; then printf '%s\0' "${env_pairs[@]}" > "$dir/env"; else : > "$dir/env"; fi

  local rc
  ( cd "$dir/work" && printf 'hi' | env -i HOME="$dir/home" PATH="$(dirname "$bin"):/usr/bin:/bin" \
      "${base_env[@]}" "${env_pairs[@]}" timeout "$TIMEOUT" "$bin" "${args[@]}" \
      > "$dir/stdout" 2> "$dir/stderr" )
  rc=$?
  stop_mock
  reset_case
  local out="$CAPTURES/$cli-$version/$case_name.json"
  python3 -I "$HERE/capture.py" "$out" "$cli" "$version" "$case_name" "$dir" "$rc" "$RUN" "$PORT" \
    || die "capture.py failed for $cli/$case_name"
  printf '%-7s %-52s exit=%-3s requests=%s\n' "$cli" "$case_name" "$rc" \
    "$(python3 -I -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["requests"]))' "$out")"
}

# rerun_skipped <cli> <case> <needed by>: runs a case PROBE_CASES skipped, with the setup it had,
# because <needed by> starts from its HOME. Its capture is written like any other.
rerun_skipped() {
  local cli=$1 name=$2 needed_by=$3
  local RERUN=()
  # The snapshot's `declare` statements make CASE_MODELS, CASE_FILES and CASE_HOME_FROM local here,
  # so the replayed case sees its own setup and the caller's setup is left as it was.
  eval "${SKIPPED[$cli/$name]}"
  echo "probe.sh: running $name first: $needed_by starts from its HOME"
  FORCE_CASE=1 run_case "$cli" "$name" "${RERUN[@]}"
}

# ── claude ────────────────────────────────────────────────────────────────────────────────────
CLAUDE_BASE=(--print --setting-sources "" --tools "")
CLAUDE_MODELS=(
  claude-fable-5-2 claude-fable-5-1 claude-fable-5 claude-opus-5-5 claude-sonnet-5-5 claude-haiku-5-5
  claude-opus-5 claude-sonnet-5 claude-opus-4-8 claude-opus-4-7 claude-opus-4-6
  claude-sonnet-4-6 claude-opus-4-5 claude-sonnet-4-5 claude-haiku-4-5
)
# Ids claude has no entry for: what an unlisted model gets.
CLAUDE_UNLISTED=(claude-opus-9-9 mock-model)
CLAUDE_EFFORTS=(low medium high xhigh max)

claude_case() { # claude_case <case> <model or ""> [NAME=value ...] -- [arg ...]
  local name=$1 model=$2; shift 2
  local env_pairs=()
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do env_pairs+=("$1"); shift; done
  [ $# -gt 0 ] && shift
  local model_args=()
  [ -n "$model" ] && model_args=(--model "$model")
  run_case claude "$name" "${env_pairs[@]}" -- "${CLAUDE_BASE[@]}" "${model_args[@]}" "$@"
}

probe_claude() {
  local m tag e t
  for m in "${CLAUDE_MODELS[@]}" "${CLAUDE_UNLISTED[@]}" ""; do
    if [ -n "$m" ]; then tag=${m#claude-}; else tag=no-model; fi
    claude_case "base-$tag" "$m" --
    for e in "${CLAUDE_EFFORTS[@]}"; do
      claude_case "effort-$e-$tag" "$m" -- --effort "$e"
    done
    claude_case "env-effort-low-$tag" "$m" CLAUDE_CODE_EFFORT_LEVEL=low --
    claude_case "always-thinking-false-$tag" "$m" -- --settings '{"alwaysThinkingEnabled":false}'
    claude_case "always-thinking-true-$tag" "$m" -- --settings '{"alwaysThinkingEnabled":true}'
    claude_case "max-thinking-tokens-0-$tag" "$m" MAX_THINKING_TOKENS=0 --
    claude_case "max-thinking-tokens-8000-$tag" "$m" MAX_THINKING_TOKENS=8000 --
    claude_case "disable-thinking-$tag" "$m" CLAUDE_CODE_DISABLE_THINKING=1 --
    claude_case "disable-adaptive-thinking-$tag" "$m" CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING=1 --
    # --thinking and --max-thinking-tokens are hidden from `claude --help`.
    for t in disabled enabled adaptive; do
      claude_case "thinking-$t-$tag" "$m" -- --thinking "$t"
    done
    claude_case "max-thinking-tokens-flag-0-$tag" "$m" -- --max-thinking-tokens 0
    claude_case "max-thinking-tokens-flag-8000-$tag" "$m" -- --max-thinking-tokens 8000
  done

  # Effort words outside the five `claude --help` names, and an unknown one.
  local o=claude-opus-5-5
  for e in bogus none auto ultracode minimal; do
    claude_case "effort-$e-opus-5-5" "$o" -- --effort "$e"
  done
  claude_case "env-effort-bogus-opus-5-5" "$o" CLAUDE_CODE_EFFORT_LEVEL=bogus --
  claude_case "env-effort-auto-opus-5-5" "$o" CLAUDE_CODE_EFFORT_LEVEL=auto --
  claude_case "settings-effort-low-opus-5-5" "$o" -- --settings '{"effortLevel":"low"}'
  claude_case "effort-ultracode-sonnet-4-6" claude-sonnet-4-6 -- --effort ultracode
  claude_case "effort-ultracode-haiku-4-5" claude-haiku-4-5 -- --effort ultracode
  claude_case "thinking-bogus-opus-5-5" "$o" -- --thinking bogus

  # Aliases: does claude rewrite the id?
  for m in opus sonnet haiku fable; do
    claude_case "base-alias-$m" "$m" --
  done

  # Every other variable or settings key the binary names that could reach effort or thinking.
  for m in claude-opus-5-5 claude-sonnet-5 claude-haiku-4-5; do
    tag=${m#claude-}
    claude_case "always-enable-effort-$tag" "$m" CLAUDE_CODE_ALWAYS_ENABLE_EFFORT=1 -- --effort low
    claude_case "subagent-effort-low-$tag" "$m" CLAUDE_CODE_SUBAGENT_EFFORT=low --
    claude_case "max-effort-reminder-$tag" "$m" CLAUDE_CODE_MAX_EFFORT_REMINDER=1 --
    claude_case "disable-ultrathink-$tag" "$m" CLAUDE_CODE_DISABLE_ULTRATHINK=1 --
    claude_case "disable-interleaved-thinking-$tag" "$m" DISABLE_INTERLEAVED_THINKING=1 --
    claude_case "claude-effort-low-$tag" "$m" CLAUDE_EFFORT=low --
    claude_case "max-effort-level-low-flag-high-$tag" "$m" -- --settings '{"maxEffortLevel":"low"}' --effort high
    claude_case "extra-body-thinking-disabled-$tag" "$m" 'CLAUDE_CODE_EXTRA_BODY={"thinking":{"type":"disabled"}}' --
    claude_case "extra-body-effort-low-$tag" "$m" 'CLAUDE_CODE_EXTRA_BODY={"output_config":{"effort":"low"}}' --
    claude_case "thinking-resumption-$tag" "$m" CLAUDE_CODE_THINKING_RESUMPTION=1 --
    claude_case "thinking-display-updates-$tag" "$m" CLAUDE_CODE_THINKING_DISPLAY_UPDATES=1 --
    claude_case "disable-replayed-thinking-probe-$tag" "$m" CLAUDE_CODE_DISABLE_REPLAYED_THINKING_PROBE=1 --
    claude_case "model-capabilities-1-$tag" "$m" CLAUDE_CODE_MODEL_CAPABILITIES=1 --
    for t in summarized omitted highlights; do
      claude_case "thinking-display-$t-$tag" "$m" -- --thinking-display "$t"
    done
  done
  claude_case "thinking-display-bogus-opus-5-5" "$o" -- --thinking-display bogus

  # Precedence: two settings with different values.
  claude_case "flag-low-env-high" "$o" CLAUDE_CODE_EFFORT_LEVEL=high -- --effort low
  claude_case "flag-high-env-low" "$o" CLAUDE_CODE_EFFORT_LEVEL=low -- --effort high
  claude_case "flag-low-settings-high" "$o" -- --effort low --settings '{"effortLevel":"high"}'
  claude_case "flag-high-settings-low" "$o" -- --effort high --settings '{"effortLevel":"low"}'
  claude_case "env-low-settings-high" "$o" CLAUDE_CODE_EFFORT_LEVEL=low -- --settings '{"effortLevel":"high"}'
  claude_case "env-high-settings-low" "$o" CLAUDE_CODE_EFFORT_LEVEL=high -- --settings '{"effortLevel":"low"}'
  claude_case "flag-low-env-bogus" "$o" CLAUDE_CODE_EFFORT_LEVEL=bogus -- --effort low
  claude_case "flag-low-env-auto" "$o" CLAUDE_CODE_EFFORT_LEVEL=auto -- --effort low
  claude_case "flag-low-extra-body-high" "$o" 'CLAUDE_CODE_EXTRA_BODY={"output_config":{"effort":"high"}}' -- --effort low
  local s=claude-sonnet-5
  claude_case "mtt-0-always-thinking-true-sonnet-5" "$s" MAX_THINKING_TOKENS=0 -- --settings '{"alwaysThinkingEnabled":true}'
  claude_case "mtt-8000-always-thinking-false-sonnet-5" "$s" MAX_THINKING_TOKENS=8000 -- --settings '{"alwaysThinkingEnabled":false}'
  claude_case "disable-thinking-always-thinking-true-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING=1 -- --settings '{"alwaysThinkingEnabled":true}'
  claude_case "disable-thinking-mtt-8000-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING=1 MAX_THINKING_TOKENS=8000 --
  claude_case "flag-low-always-thinking-false-mtt-0-sonnet-5" "$s" MAX_THINKING_TOKENS=0 -- --effort low --settings '{"alwaysThinkingEnabled":false}'
  # --thinking and --max-thinking-tokens against every other thinking setting.
  claude_case "thinking-enabled-mtt-0-sonnet-5" "$s" MAX_THINKING_TOKENS=0 -- --thinking enabled
  claude_case "thinking-disabled-mtt-8000-sonnet-5" "$s" MAX_THINKING_TOKENS=8000 -- --thinking disabled
  claude_case "thinking-enabled-always-thinking-false-sonnet-5" "$s" -- --thinking enabled --settings '{"alwaysThinkingEnabled":false}'
  claude_case "thinking-disabled-always-thinking-true-sonnet-5" "$s" -- --thinking disabled --settings '{"alwaysThinkingEnabled":true}'
  claude_case "thinking-enabled-disable-thinking-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING=1 -- --thinking enabled
  claude_case "thinking-disabled-disable-thinking-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING=1 -- --thinking disabled
  claude_case "thinking-enabled-disable-thinking-0-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING=0 -- --thinking enabled
  claude_case "thinking-enabled-extra-body-disabled-sonnet-5" "$s" 'CLAUDE_CODE_EXTRA_BODY={"thinking":{"type":"disabled"}}' -- --thinking enabled
  claude_case "thinking-disabled-extra-body-adaptive-sonnet-5" "$s" 'CLAUDE_CODE_EXTRA_BODY={"thinking":{"type":"adaptive"}}' -- --thinking disabled
  claude_case "thinking-disabled-extra-body-empty-object-sonnet-5" "$s" 'CLAUDE_CODE_EXTRA_BODY={}' -- --thinking disabled
  claude_case "thinking-disabled-mtt-flag-8000-sonnet-5" "$s" -- --thinking disabled --max-thinking-tokens 8000
  claude_case "thinking-enabled-mtt-flag-0-sonnet-5" "$s" -- --thinking enabled --max-thinking-tokens 0
  claude_case "mtt-flag-0-mtt-8000-sonnet-5" "$s" MAX_THINKING_TOKENS=8000 -- --max-thinking-tokens 0
  claude_case "mtt-flag-8000-mtt-0-sonnet-5" "$s" MAX_THINKING_TOKENS=0 -- --max-thinking-tokens 8000
  claude_case "mtt-flag-0-always-thinking-true-sonnet-5" "$s" -- --max-thinking-tokens 0 --settings '{"alwaysThinkingEnabled":true}'
  claude_case "mtt-flag-8000-always-thinking-false-sonnet-5" "$s" -- --max-thinking-tokens 8000 --settings '{"alwaysThinkingEnabled":false}'
  claude_case "thinking-disabled-effort-low-sonnet-5" "$s" -- --thinking disabled --effort low
  claude_case "thinking-enabled-mtt-8000-haiku-4-5" claude-haiku-4-5 MAX_THINKING_TOKENS=8000 -- --thinking enabled
  claude_case "thinking-disabled-mtt-0-opus-5-5" "$o" MAX_THINKING_TOKENS=0 -- --thinking disabled

  # Values a driver could set in its own environment to neutralise one a capsule allows.
  claude_case "flag-low-env-empty" "$o" CLAUDE_CODE_EFFORT_LEVEL= -- --effort low
  claude_case "disable-thinking-0-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING=0 --
  claude_case "disable-thinking-empty-sonnet-5" "$s" CLAUDE_CODE_DISABLE_THINKING= --
  claude_case "mtt-empty-always-thinking-false-sonnet-5" "$s" MAX_THINKING_TOKENS= -- --settings '{"alwaysThinkingEnabled":false}'
  claude_case "disable-adaptive-thinking-0-opus-4-6" claude-opus-4-6 CLAUDE_CODE_DISABLE_ADAPTIVE_THINKING=0 --
  claude_case "extra-body-empty-object-opus-5-5" "$o" 'CLAUDE_CODE_EXTRA_BODY={}' -- --effort low
}

# ── codex ─────────────────────────────────────────────────────────────────────────────────────
# driver-codex-cli's `exec` + BASE_ARGS + FIXED_OVERRIDES, then the mock provider.
CODEX_BASE=(
  exec --json --skip-git-repo-check --ignore-user-config --strict-config -s read-only
  -c 'approval_policy="never"'
  -c 'web_search="disabled"' -c 'project_doc_max_bytes=0' -c 'check_for_update_on_startup=false'
  -c model_provider=mock -c model_providers.mock.name=mock
  -c 'model_providers.mock.base_url=http://127.0.0.1:@PORT@/v1'
  -c model_providers.mock.wire_api=responses -c model_providers.mock.env_key=MOCK_KEY
)
# The same without --ignore-user-config, so a config.toml in CODEX_HOME is read.
CODEX_BASE_USER_CONFIG=()
for a in "${CODEX_BASE[@]}"; do [ "$a" = --ignore-user-config ] || CODEX_BASE_USER_CONFIG+=("$a"); done
CODEX_MODEL=gpt-5.4
CODEX_EFFORTS=(none minimal low medium high xhigh max ultra persistent)
CODEX_SUMMARIES=(auto concise detailed none)

codex_case() { # codex_case <case> <model or ""> [NAME=value ...] -- [arg ...]
  local name=$1 model=$2; shift 2
  local env_pairs=()
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do env_pairs+=("$1"); shift; done
  [ $# -gt 0 ] && shift
  local model_args=()
  [ -n "$model" ] && model_args=(-m "$model")
  run_case codex "$name" "${env_pairs[@]}" -- "${CODEX_BASE[@]}" "${model_args[@]}" "$@" -
}

probe_codex() {
  local m=$CODEX_MODEL e s
  codex_case base "$m" --
  for e in "${CODEX_EFFORTS[@]}" bogus; do
    codex_case "effort-$e" "$m" -- -c "model_reasoning_effort=\"$e\""
  done
  for s in "${CODEX_SUMMARIES[@]}" bogus; do
    codex_case "summary-$s" "$m" -- -c "model_reasoning_summary=\"$s\""
  done
  codex_case "effort-none-summary-none" "$m" -- -c 'model_reasoning_effort="none"' -c 'model_reasoning_summary="none"'
  codex_case "supports-summaries-false" "$m" -- -c model_supports_reasoning_summaries=false
  codex_case "supports-summaries-true" "$m" -- -c model_supports_reasoning_summaries=true
  codex_case "verbosity-low" "$m" -- -c 'model_verbosity="low"'
  codex_case "hide-agent-reasoning-true" "$m" -- -c hide_agent_reasoning=true
  codex_case "show-raw-agent-reasoning-true" "$m" -- -c show_raw_agent_reasoning=true
  codex_case "plan-mode-effort-low" "$m" -- -c 'plan_mode_reasoning_effort="low"'
  codex_case "summary-format-experimental" "$m" -- -c 'model_reasoning_summary_format="experimental"'
  codex_case "subagent-effort-low" "$m" -- -c 'agents.default_subagent_reasoning_effort="low"'
  codex_case "concurrent-reasoning-summaries-true" "$m" -- -c features.concurrent_reasoning_summaries=true
  codex_case "multi-agent-effort-low" "$m" -- -c 'multi_agent_reasoning_effort="low"'
  # Models whose built-in family entry differs from the mock-served default.
  codex_case "base-gpt-5.6-luna" gpt-5.6-luna --
  codex_case "base-gpt-4.1" gpt-4.1 --
  codex_case "base-unknown-model" mock-model --
  for e in "${CODEX_EFFORTS[@]}" bogus; do
    codex_case "effort-$e-gpt-4.1" gpt-4.1 -- -c "model_reasoning_effort=\"$e\""
    codex_case "effort-$e-unknown-model" mock-model -- -c "model_reasoning_effort=\"$e\""
  done
  # Models in codex's bundled catalog, each with its own effort list and defaults.
  local cm
  for cm in gpt-5.6-luna gpt-5.5 gpt-6.2-sol; do
    [ "$cm" = gpt-5.6-luna ] || codex_case "base-$cm" "$cm" --
    for e in "${CODEX_EFFORTS[@]}" bogus; do
      codex_case "effort-$e-$cm" "$cm" -- -c "model_reasoning_effort=\"$e\""
    done
  done
  for s in "${CODEX_SUMMARIES[@]}"; do
    codex_case "summary-$s-gpt-5.6-luna" gpt-5.6-luna -- -c "model_reasoning_summary=\"$s\""
  done
  # Environment variables that might set effort, and how -c ranks against them.
  codex_case "env-effort-low" "$m" CODEX_REASONING_EFFORT=low MODEL_REASONING_EFFORT=low OPENAI_REASONING_EFFORT=low --
  # A config.toml in CODEX_HOME: the driver's --ignore-user-config keeps it out.
  CASE_FILES=('.codex/config.toml=model_reasoning_effort = "low"
model_reasoning_summary = "detailed"
')
  codex_case "config-toml-effort-low" "$m" --
  CASE_FILES=('.codex/config.toml=model_reasoning_effort = "low"
')
  codex_case "config-toml-effort-low-flag-high" "$m" -- -c 'model_reasoning_effort="high"'
  # The same file without --ignore-user-config, to rank -c against config.toml.
  CASE_FILES=('.codex/config.toml=model_reasoning_effort = "low"
model_reasoning_summary = "detailed"
')
  run_case codex "user-config-effort-low" -- "${CODEX_BASE_USER_CONFIG[@]}" -m "$m" -
  CASE_FILES=('.codex/config.toml=model_reasoning_effort = "low"
')
  run_case codex "user-config-effort-low-flag-high" -- "${CODEX_BASE_USER_CONFIG[@]}" -m "$m" -c 'model_reasoning_effort="high"' -
}

# ── grok ──────────────────────────────────────────────────────────────────────────────────────
# driver-grok-build's 18 ENV_SWITCHES.
GROK_ENV_SWITCHES=(
  GROK_CLAUDE_MCPS_ENABLED=false GROK_CLAUDE_SKILLS_ENABLED=false GROK_CLAUDE_RULES_ENABLED=false
  GROK_CLAUDE_AGENTS_ENABLED=false GROK_CLAUDE_HOOKS_ENABLED=false
  GROK_CURSOR_MCPS_ENABLED=false GROK_CURSOR_SKILLS_ENABLED=false GROK_CURSOR_RULES_ENABLED=false
  GROK_CURSOR_AGENTS_ENABLED=false GROK_CURSOR_HOOKS_ENABLED=false
  GROK_CODEX_MCPS_ENABLED=false GROK_CODEX_SKILLS_ENABLED=false GROK_CODEX_RULES_ENABLED=false
  GROK_CODEX_AGENTS_ENABLED=false GROK_CODEX_HOOKS_ENABLED=false
  GROK_TURN_SUMMARY=0 GROK_DISABLE_AUTOUPDATER=1 GROK_MEMORY=0
)
GROK_BASE=(--prompt-file @DIR@/task.md --output-format streaming-messages-json --no-auto-update --disable-web-search --no-subagents)
GROK_EFFORTS=(none minimal low medium high xhigh max)

grok_case() { # grok_case <case> <model or ""> [NAME=value ...] -- [arg ...]
  local name=$1 model=$2; shift 2
  local env_pairs=()
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do env_pairs+=("$1"); shift; done
  [ $# -gt 0 ] && shift
  local model_args=()
  [ -n "$model" ] && model_args=(-m "$model")
  run_case grok "$name" "${env_pairs[@]}" -- "${GROK_BASE[@]}" "${model_args[@]}" "$@"
}

probe_grok() {
  run_case grok models --  models
  CASE_MODELS=grok-mock-1
  run_case grok models-mock-list -- models
  local m tag e t
  for m in grok-4.6 grok-4.5 ""; do
    if [ -n "$m" ]; then tag=g${m#grok-}; tag=${tag//./}; else tag=no-model; fi
    grok_case "base-$tag" "$m" --
    for e in "${GROK_EFFORTS[@]}" bogus; do
      grok_case "effort-$e-$tag" "$m" -- --reasoning-effort "$e"
    done
  done
  # Is the per-model menu built in, or read from the endpoint's /v1/models?
  CASE_MODELS=grok-4.5
  grok_case "served-list-g45-effort-xhigh" grok-4.5 -- --reasoning-effort xhigh
  local plain='[{"id":"grok-mock-1","object":"model","owned_by":"mock","api_backend":"responses"}]'
  CASE_MODELS=$plain
  grok_case "served-list-mock-effort-low" grok-mock-1 -- --reasoning-effort low
  CASE_MODELS=$plain
  grok_case "unlisted-model-effort-low" grok-mock-2 -- --reasoning-effort low
  CASE_MODELS=$plain
  grok_case "unlisted-model-base" grok-mock-2 --
  # A served row with its own effort menu, including words outside grok's built-in menus.
  local row='[{"id":"grok-mock-1","object":"model","owned_by":"mock","api_backend":"responses","reasoning_efforts":[{"value":"none"},{"value":"minimal"},{"value":"low","default":true},{"value":"max"}]}]'
  for e in "" none minimal low max; do
    CASE_MODELS=$row
    if [ -n "$e" ]; then
      grok_case "served-menu-effort-$e" grok-mock-1 -- --reasoning-effort "$e"
    else
      grok_case "served-menu-base" grok-mock-1 --
    fi
  done

  # What else reaches effort: the config overlay, config.toml, persisted state, env.
  local g=grok-4.6
  grok_case "grok-config-effort-low-g46" "$g" 'GROK_CONFIG={"models":{"default_reasoning_effort":"low"}}' --
  grok_case "grok-config-low-flag-high-g46" "$g" 'GROK_CONFIG={"models":{"default_reasoning_effort":"low"}}' -- --reasoning-effort high
  grok_case "grok-config-low-no-model" "" 'GROK_CONFIG={"models":{"default_reasoning_effort":"low"}}' --
  CASE_FILES=('.grok/config.toml=[models]
default_reasoning_effort = "low"
')
  grok_case "config-toml-effort-low-g46" "$g" --
  CASE_FILES=('.grok/config.toml=[models]
default_reasoning_effort = "low"
')
  grok_case "config-toml-low-flag-high-g46" "$g" -- --reasoning-effort high
  CASE_FILES=('.grok/config.toml=[model."grok-4.6"]
reasoning_effort = "low"
')
  grok_case "config-toml-model-effort-low-flag-high-g46" "$g" -- --reasoning-effort high
  CASE_FILES=('.grok/config.toml=[model."grok-4.6"]
reasoning_effort = "low"
')
  grok_case "config-toml-model-effort-low-g46" "$g" --
  CASE_HOME_FROM=effort-low-g46
  grok_case "after-effort-low-base-g46" "$g" --
  grok_case "default-model-env-g45" "" GROK_DEFAULT_MODEL=grok-4.5 --
  grok_case "show-thinking-blocks-g46" "$g" GROK_SHOW_THINKING_BLOCKS=1 --
  grok_case "long-reasoning-reminder-off-g46" "$g" GROK_LONG_REASONING_REMINDER=0 --
  grok_case "env-reasoning-effort-low-g46" "$g" GROK_REASONING_EFFORT=low GROK_EFFORT=low --
  grok_case "include-partial-messages-g46" "$g" -- --include-partial-messages

  # The per-model keys of `[model.<id>]` that reach reasoning, in config.toml and in GROK_CONFIG.
  local sum
  for sum in none auto detailed; do
    CASE_FILES=(".grok/config.toml=[model.\"grok-4.6\"]
reasoning_summary = \"$sum\"
")
    grok_case "config-toml-summary-$sum-g46" "$g" --
  done
  grok_case "grok-config-summary-none-g46" "$g" 'GROK_CONFIG={"model":{"grok-4.6":{"reasoning_summary":"none"}}}' --
  local nosup='.grok/config.toml=[model."grok-4.6"]
supports_reasoning_effort = false
'
  CASE_FILES=("$nosup")
  grok_case "config-toml-no-effort-g46" "$g" --
  CASE_FILES=("$nosup")
  grok_case "config-toml-no-effort-flag-low-g46" "$g" -- --reasoning-effort low
  grok_case "grok-config-no-effort-flag-low-g46" "$g" 'GROK_CONFIG={"model":{"grok-4.6":{"supports_reasoning_effort":false}}}' -- --reasoning-effort low
  # Can the driver undo an operator's file from its own environment?
  CASE_FILES=("$nosup")
  grok_case "config-toml-no-effort-grok-config-yes-flag-low-g46" "$g" 'GROK_CONFIG={"model":{"grok-4.6":{"supports_reasoning_effort":true}}}' -- --reasoning-effort low
  CASE_FILES=("$nosup" '.overlay/overlay.toml=[model."grok-4.6"]
supports_reasoning_effort = true
')
  grok_case "config-toml-no-effort-config-path-yes-flag-low-g46" "$g" GROK_CONFIG_PATH=@DIR@/home/.overlay/overlay.toml -- --reasoning-effort low
  CASE_FILES=("$nosup")
  grok_case "config-toml-no-effort-grok-home-elsewhere-flag-low-g46" "$g" GROK_HOME=@DIR@/home/.grok-driver -- --reasoning-effort low
  local menu='.grok/config.toml=[model."grok-4.6"]
reasoning_efforts = [{ value = "none" }, { value = "low", default = true }]
'
  CASE_FILES=("$menu")
  grok_case "config-toml-menu-base-g46" "$g" --
  local e2
  for e2 in none low high; do
    CASE_FILES=("$menu")
    grok_case "config-toml-menu-flag-$e2-g46" "$g" -- --reasoning-effort "$e2"
  done
  grok_case "grok-config-menu-flag-none-g46" "$g" 'GROK_CONFIG={"model":{"grok-4.6":{"reasoning_efforts":[{"value":"none"},{"value":"low","default":true}]}}}' -- --reasoning-effort none
  # Does GROK_CONFIG_PATH reach effort at all, and can either overlay replace a file's menu?
  CASE_FILES=('.overlay/overlay.toml=[models]
default_reasoning_effort = "low"
')
  grok_case "grok-config-path-effort-low-g46" "$g" GROK_CONFIG_PATH=@DIR@/home/.overlay/overlay.toml --
  # With the flag and no config.toml, does the overlay's default or the flag reach the request?
  CASE_FILES=('.overlay/overlay.toml=[models]
default_reasoning_effort = "low"
')
  grok_case "config-path-low-flag-high-g46" "$g" GROK_CONFIG_PATH=@DIR@/home/.overlay/overlay.toml -- --reasoning-effort high
  CASE_FILES=("$menu")
  grok_case "config-toml-menu-grok-config-yes-flag-high-g46" "$g" 'GROK_CONFIG={"model":{"grok-4.6":{"reasoning_efforts":[{"value":"high"}]}}}' -- --reasoning-effort high
  CASE_FILES=("$menu" '.overlay/overlay.toml=[model."grok-4.6"]
reasoning_efforts = [{ value = "high" }]
')
  grok_case "config-toml-menu-config-path-yes-flag-high-g46" "$g" GROK_CONFIG_PATH=@DIR@/home/.overlay/overlay.toml -- --reasoning-effort high
}

selected claude && probe_claude
selected codex && probe_codex
selected grok && probe_grok
echo "done: captures in $CAPTURES"
