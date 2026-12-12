#!/usr/bin/env bash
# Exercise scripts/check-auth-declared.sh against one fixture tree per rule.
#
# Every fixture tree is built under one `mktemp -d` and removed on exit; none is
# committed. A tree holds tools/<name>/murmur.yaml, drivers/<name>/murmur.yaml and, for
# some cases, scripts/retired-artifacts.txt or a hooks/ manifest. For each case the check
# runs with `--root <tree>`, and the case passes when the exit code and a distinctive
# substring of the output (stdout and stderr together) are the expected ones, and, where
# a case names one, a value the output must not echo is absent.
#
# Usage:   scripts/test-check-auth-declared.sh
# Output:  `ok   <case>` or `FAIL <case>` per case, then `<passed>/<total> cases passed`.
# Exit:    0 — every case behaved
#          1 — a case did not
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CHECK="$SCRIPT_DIR/check-auth-declared.sh"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

total=0
passed=0
out=""
got=0

# manifest <case> <tools|drivers|hooks> <name>: write <case>/<category>/<name>/murmur.yaml,
# a minimal manifest (name, version, runtime) followed by the tail on stdin.
manifest() {
    local dir="$WORK/$1/$2/$3" runtime
    case "$2" in
        tools) runtime=tool ;;
        drivers) runtime=driver ;;
        *) runtime=hook ;;
    esac
    mkdir -p "$dir"
    {
        printf 'name: %s\nversion: 0.1.0\nruntime: %s\n' "$3" "$runtime"
        cat
    } > "$dir/murmur.yaml"
}

# retired <case>: write <case>/scripts/retired-artifacts.txt from stdin.
retired() {
    mkdir -p "$WORK/$1/scripts"
    cat > "$WORK/$1/scripts/retired-artifacts.txt"
}

# run_check <arg>...: run the check, leaving its exit code in $got and its stdout and
# stderr together in $out.
run_check() {
    set +e
    out="$("$CHECK" "$@" 2>&1)"
    got=$?
    set -e
}

# verdict <name> <want_exit> <condition result>: count the case and print its line.
verdict() {
    local name="$1" want_exit="$2" ok="$3"
    total=$((total + 1))
    if [ "$ok" = yes ]; then
        passed=$((passed + 1))
        echo "ok   $name (exit $got)"
    else
        echo "FAIL $name: want exit $want_exit got $got, output:"
        printf '%s\n' "$out" | sed 's/^/       /'
    fi
}

# expect_args <name> <exit> <substring> <arg>...
expect_args() {
    local name="$1" want_exit="$2" want_text="$3" ok=no
    shift 3
    run_check "$@"
    if [ "$got" -eq "$want_exit" ] && [[ "$out" == *"$want_text"* ]]; then ok=yes; fi
    verdict "$name" "$want_exit" "$ok"
}

# expect <name> <exit> <substring> <case> [<text the output must not contain>]
expect() {
    local name="$1" want_exit="$2" want_text="$3" tree="$4" absent="${5:-}" ok=no
    run_check --root "$WORK/$tree"
    if [ "$got" -eq "$want_exit" ] && [[ "$out" == *"$want_text"* ]]; then
        if [ -z "$absent" ] || [[ "$out" != *"$absent"* ]]; then ok=yes; fi
    fi
    verdict "$name" "$want_exit" "$ok"
}

KEYLESS='auth:
  requirement: none'

KEYED_TOOL='upstream_auth:
  header: Authorization
  value: "Bearer {key}"

auth:
  requirement: required
  methods:
    - kind: api_key
      credential: TAVILY_API_KEY
      endpoint: https://api.tavily.com

input_schema:
  type: object'

# ---- passing trees ------------------------------------------------------------------
manifest all-good tools tool-keyless <<< "$KEYLESS"
manifest all-good tools tool-keyed <<< "$KEYED_TOOL"
manifest all-good drivers driver-keyed <<'EOF'
upstream_auth:
  header: x-api-key
  value: "{key}"

# Which credential an operator binds on this driver's gateway: entry.
auth:
  requirement: required
  methods:
    - kind: api_key
      credential: "ANTHROPIC_API_KEY"   # quoted, with a comment
      endpoint: https://api.anthropic.com
EOF
manifest all-good tools tool-multi <<'EOF'
upstream_auth:
  header: Authorization
  value: "Bearer {key}"

auth:
  requirement: required
  methods:
    - kind: api_key
      credential: GITHUB_TOKEN
      endpoint: https://api.github.com
      scopes:
        - repo
    - kind: env_token
      note: "A token in an environment variable the config names."
requires_files:
  - tool_multi.wasm
EOF
expect "all good: keyless, keyed tool, keyed driver, multi-method" 0 \
    "OK: 4 tool and driver manifest(s) declare auth" all-good

manifest none-beside-upstream tools tool-a <<'EOF'
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
auth:
  requirement: none
EOF
expect "requirement: none beside upstream_auth:" 0 "OK: 1 tool" none-beside-upstream

manifest one-line-none tools tool-a <<< 'auth: { requirement: "none" }'
manifest one-line-none drivers driver-a <<< 'auth: {requirement: none}  # keyless'
expect "one-line auth: { requirement: none }" 0 "OK: 2 tool" one-line-none

manifest optional-compact tools tool-a <<'EOF'
auth:  # the vLLM server may run without a key
  requirement: 'optional'
  methods:
  - kind: oauth2
    credential: VLLM_API_KEY
EOF
expect "optional, list at the key's indent, oauth2" 0 "OK: 1 tool" optional-compact

mkdir -p "$WORK/empty/tools" "$WORK/empty/drivers"
expect "no manifests" 0 "OK: 0 tool and driver manifest(s) declare auth" empty

# ---- rule 1: a top-level auth: --------------------------------------------------------
manifest missing tools tool-a < /dev/null
expect "missing auth: block" 1 \
    "error: tools/tool-a/murmur.yaml: no top-level auth: block" missing

manifest upstream-only drivers driver-a <<'EOF'
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
EOF
expect "upstream_auth: without auth:" 1 \
    "error: drivers/driver-a/murmur.yaml: has upstream_auth: but no auth: block" upstream-only

manifest nested-only tools tool-a <<'EOF'
config:
  auth:
    requirement: none
EOF
expect "auth: nested under config: only" 1 "no top-level auth: block" nested-only

manifest comment-only tools tool-a <<'EOF'
# auth:
#   requirement: none
EOF
expect "# auth: comment only" 1 "no top-level auth: block" comment-only

# A UTF-8 byte order mark before the first key is not part of it.
mkdir -p "$WORK/bom/tools/tool-a"
printf '\xef\xbb\xbfauth:\n  requirement: none\n' > "$WORK/bom/tools/tool-a/murmur.yaml"
expect "auth: on the first line behind a byte order mark" 0 "OK: 1 tool" bom

# ---- retired names --------------------------------------------------------------------
retired retired-skip <<'EOF'
# Shipped once and renamed.

tool-old
EOF
manifest retired-skip tools tool-old < /dev/null
manifest retired-skip tools tool-good <<< "$KEYLESS"
expect "retired name skipped" 0 "OK: 1 tool" retired-skip

retired retired-prefix <<< 'tool-old'
manifest retired-prefix tools tool-old-2 < /dev/null
expect "prefix of a retired name still checked" 1 \
    "error: tools/tool-old-2/murmur.yaml: no top-level auth: block" retired-prefix

# ---- what is not read -----------------------------------------------------------------
manifest hook-ignored hooks hook-a < /dev/null
manifest hook-ignored tools tool-a <<< "$KEYLESS"
expect "hooks/ manifest without auth: ignored" 0 "OK: 1 tool" hook-ignored

manifest no-manifest-dir tools tool-a <<< "$KEYLESS"
mkdir -p "$WORK/no-manifest-dir/tools/x/src"
echo 'fn main() {}' > "$WORK/no-manifest-dir/tools/x/src/main.rs"
expect "tools/x/ without murmur.yaml ignored" 0 "OK: 1 tool" no-manifest-dir

# ---- rule 2: block style --------------------------------------------------------------
manifest flow-required tools tool-a <<< 'auth: { requirement: required, methods: [] }'
expect "non-none flow form" 1 "auth: is not a block mapping; write it in block style" flow-required

# ---- rule 3: requirement --------------------------------------------------------------
manifest bad-requirement tools tool-a <<'EOF'
auth:
  requirement: sometimes
EOF
expect "requirement: sometimes" 1 \
    "auth.requirement is missing or not one of required, optional, none" bad-requirement

manifest no-requirement tools tool-a <<'EOF'
auth:
  methods:
    - kind: api_key
      credential: TOOL_KEY
EOF
expect "missing requirement" 1 \
    "auth.requirement is missing or not one of required, optional, none" no-requirement

# ---- rule 4: methods against requirement ------------------------------------------------
manifest none-with-methods tools tool-a <<'EOF'
auth:
  requirement: none
  methods:
    - kind: env_token
EOF
expect "none with a methods: list" 1 \
    "auth.methods must be absent under requirement: none" none-with-methods

manifest none-with-empty tools tool-a <<'EOF'
auth:
  requirement: none
  methods: []
EOF
expect "none with methods: []" 1 \
    "auth.methods must be absent under requirement: none" none-with-empty

manifest required-no-methods drivers driver-a <<'EOF'
auth:
  requirement: required
EOF
expect "required with no methods" 1 \
    "auth.methods needs at least one method under requirement: required" required-no-methods

manifest required-empty drivers driver-a <<'EOF'
auth:
  requirement: required
  methods: []
EOF
expect "required with methods: []" 1 \
    "auth.methods needs at least one method under requirement: required" required-empty

manifest optional-empty-list drivers driver-a <<'EOF'
auth:
  requirement: optional
  methods:
next_key: true
EOF
expect "optional with an empty block list" 1 \
    "auth.methods needs at least one method under requirement: optional" optional-empty-list

manifest methods-flow drivers driver-a <<'EOF'
auth:
  requirement: required
  methods: [api_key]
EOF
expect "methods as a flow list" 1 "auth.methods is not a block list" methods-flow

# ---- rule 5: each method ----------------------------------------------------------------
manifest kind-password tools tool-a <<'EOF'
auth:
  requirement: required
  methods:
    - kind: password
      credential: TOOL_KEY
EOF
expect "kind: password" 1 \
    "auth.methods[0].kind is missing or not one of api_key, oauth2, env_token" kind-password

manifest no-kind tools tool-a <<'EOF'
auth:
  requirement: required
  methods:
    - kind: api_key
      credential: TOOL_KEY
    - credential: OTHER_KEY
EOF
expect "method with no kind" 1 \
    "auth.methods[1].kind is missing or not one of api_key, oauth2, env_token" no-kind

manifest api-key-no-credential tools tool-a <<'EOF'
auth:
  requirement: required
  methods:
    - kind: api_key
      endpoint: https://api.example.com
EOF
expect "api_key without credential" 1 \
    "auth.methods[0].credential is missing; name the variable that holds the credential" \
    api-key-no-credential

manifest lowercase tools tool-tavily <<'EOF'
upstream_auth:
  header: Authorization
  value: "Bearer {key}"
auth:
  requirement: required
  methods:
    - kind: api_key
      credential: tavily_key
EOF
expect "lowercase api_key credential, value not echoed" 1 \
    "auth.methods[0].credential is not an upper-case variable name" lowercase tavily_key

manifest oauth2-lowercase drivers driver-a <<'EOF'
auth:
  requirement: optional
  methods:
    - kind: oauth2
      credential: "oauthSecret"
EOF
expect "oauth2 with a lowercase credential, value not echoed" 1 \
    "auth.methods[0].credential is not an upper-case variable name" oauth2-lowercase oauthSecret

manifest env-token-lowercase tools tool-a <<'EOF'
auth:
  requirement: required
  methods:
    - kind: env_token
      credential: lower_case
EOF
expect "env_token with credential: lower_case, value not echoed" 1 \
    "auth.methods[0].credential is not an upper-case variable name" env-token-lowercase lower_case

# ---- several manifests at once ----------------------------------------------------------
manifest pair tools tool-good <<< "$KEYLESS"
manifest pair tools tool-missing < /dev/null
manifest pair drivers driver-two-rules <<'EOF'
auth:
  requirement: required
  methods:
    - kind: password
      credential: secret_value
EOF
run_check --root "$WORK/pair"
pair_ok=no
if [ "$got" -eq 1 ] \
    && [ "$(printf '%s\n' "$out" | grep -c '^error: ')" -eq 2 ] \
    && printf '%s\n' "$out" | grep -qF "error: drivers/driver-two-rules/murmur.yaml: auth.methods[0].kind is missing or not one of api_key, oauth2, env_token; auth.methods[0].credential is not an upper-case variable name" \
    && printf '%s\n' "$out" | grep -qF "error: tools/tool-missing/murmur.yaml: no top-level auth: block" \
    && [[ "$out" == *"2 of 3 tool and driver manifest(s) fail the auth check"* ]] \
    && [[ "$out" != *"tool-good"* ]] \
    && [[ "$out" != *"secret_value"* ]]; then
    pair_ok=yes
fi
verdict "two failing (one breaking two rules), one good: 2 error lines, reasons joined" 1 "$pair_ok"

# ---- streams and working directory --------------------------------------------------------
streams_ok=no
got=0
out="$("$CHECK" --root "$WORK/missing" 2> "$WORK/stderr")" || got=$?
if [ "$got" -eq 1 ] && [ -z "$out" ] && grep -q '^error: ' "$WORK/stderr"; then
    got=0
    out="$("$CHECK" --root "$WORK/all-good" 2> "$WORK/stderr")" || got=$?
    if [ "$got" -eq 0 ] && [[ "$out" == OK:* ]] && [ ! -s "$WORK/stderr" ]; then streams_ok=yes; fi
fi
verdict "errors go to stderr only, OK to stdout only" 0 "$streams_ok"

# A module in the caller's directory must not shadow the standard library's.
mkdir -p "$WORK/shadow"
echo 'raise SystemExit("shadow re.py was imported")' > "$WORK/shadow/re.py"
cd "$WORK/shadow"
expect "a re.py in the working directory is not imported" 0 "OK: 4 tool" all-good
cd "$WORK"

# ---- usage --------------------------------------------------------------------------------
touch "$WORK/a-file"
expect_args "--root at a non-directory" 2 "not a directory" --root "$WORK/a-file"
expect_args "--root without a value" 2 "error: --root needs a directory" --root
expect_args "unknown option" 2 "error: unknown option '--bogus'" --bogus
expect_args "--help prints the header" 0 "is the authority" --help

echo "$passed/$total cases passed"
[ "$passed" -eq "$total" ]
