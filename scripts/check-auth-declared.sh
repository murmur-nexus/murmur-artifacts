#!/usr/bin/env bash
# Check that every tool and driver declares how it authenticates: a top-level `auth:`
# block in its murmur.yaml, shaped as murmur's manifest reference (#artifact-auth) says.
#
# `mur build` lints this block (W-BLD-004, E-BLD-010, E-BLD-011) only when built from a
# murmur commit later than v0.15.0, and the `mur` this repository builds from MURMUR_REV
# predates that lint, so it packs a manifest with no `auth:` or a broken one. Each tool
# crate (tests/manifest_auth.rs) and driver crate (a unit test) pins the block of an
# artifact that already exists; a new tool or driver has no such test. This check covers
# both gaps.
#
# It reads tools/*/murmur.yaml and drivers/*/murmur.yaml, skipping any whose directory
# name scripts/retired-artifacts.txt lists (one name per line, `#` starts a comment).
# A manifest fails when:
#
#   1. it has no `auth:` line at column 0 (an indented `auth:`, such as one under
#      config:, or a `# auth:` comment does not count); the message says so more
#      pointedly when the file has a top-level `upstream_auth:`;
#   2. `auth:` holds an inline value other than the one line `auth: { requirement: none }`;
#   3. `auth.requirement` is missing or not one of required, optional, none;
#   4. `auth.methods` is present under requirement: none (`methods: []` included), or is
#      missing, `[]` or empty under required or optional, or is not a block list;
#   5. a method's `kind` is missing or not one of api_key, oauth2, env_token, an api_key
#      or oauth2 method has no `credential`, or any `credential` is not an upper-case
#      variable name (^[A-Z][A-Z0-9_]*$). A credential value is never echoed.
#
# `auth: { requirement: none }` beside `upstream_auth:` passes: a keyless upstream.
#
# This is a guard, not a full validator. It reads a block-style subset of YAML (block
# mappings and lists, plain or quoted scalars, and the one-line
# `auth: { requirement: none }`) and does not check every rule `mur build` does: it
# leaves out `endpoint`, `scopes`, `expires`, `supplied_by`, `note`, unknown keys, and an
# api_key or oauth2 method declared with no `upstream_auth:` (E-BLD-011). `mur build`
# is the authority; run a newer one after editing an `auth:` block.
#
# It runs python3 with the standard library only, and needs no mur, no cargo and no
# network.
#
# Usage:   scripts/check-auth-declared.sh [--root <dir>]
#          --root  the checkout to read (default: the repository holding this script)
# Output:  `OK: <m> tool and driver manifest(s) declare auth` on stdout, or one
#          `error: <path>: <reason>[; <reason>...]` line per failing manifest on stderr,
#          path relative to the root, every manifest still checked, then
#          `<f> of <m> tool and driver manifest(s) fail the auth check` on stderr.
#          <m> counts the manifests checked, retired names excluded.
# Exit:    0 — every manifest declares auth (also when there are none)
#          1 — a manifest fails a rule
#          2 — usage error, or a --root that is not a directory
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

usage() {
    echo "usage: $0 [--root <dir>]" >&2
}

root="$REPO_ROOT"
while [ "$#" -gt 0 ]; do
    case "$1" in
        -h | --help)
            awk 'NR > 1 { if (!/^#/) exit; sub(/^# ?/, ""); print }' "${BASH_SOURCE[0]}"
            exit 0
            ;;
        --root)
            if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                echo "error: --root needs a directory" >&2
                usage
                exit 2
            fi
            root="$2"
            shift 2
            ;;
        --root=*)
            root="${1#--root=}"
            if [ -z "$root" ]; then
                echo "error: --root needs a directory" >&2
                usage
                exit 2
            fi
            shift
            ;;
        *)
            echo "error: unknown option '$1'" >&2
            usage
            exit 2
            ;;
    esac
done

if [ ! -d "$root" ]; then
    echo "error: $root: not a directory" >&2
    exit 2
fi

# -I keeps the working directory off sys.path, so a `re.py` beside the caller is not run.
exec python3 -I - "$root" <<'PY'
import os
import re
import sys

root = sys.argv[1]

REQUIREMENTS = ("required", "optional", "none")
KINDS = ("api_key", "oauth2", "env_token")
NEEDS_CREDENTIAL = ("api_key", "oauth2")
CREDENTIAL_RE = re.compile(r"[A-Z][A-Z0-9_]*")
KEY_RE = re.compile(r"([A-Za-z_][A-Za-z0-9_-]*)[ \t]*:(?:[ \t]+(.*))?$")
INLINE_NONE_RE = re.compile(
    r"""\s*\{\s*requirement\s*:\s*(none|'none'|"none")\s*\}\s*(?:#.*)?$"""
)
NOT_BLOCK = (
    "auth: is not a block mapping; write it in block style (this guard reads block "
    "style and the one-line auth: { requirement: none })"
)
METHODS_NOT_BLOCK = (
    "auth.methods is not a block list; write each method as a `- kind: ...` item in "
    "block style"
)


def retired_names():
    path = os.path.join(root, "scripts", "retired-artifacts.txt")
    names = set()
    if os.path.isfile(path):
        with open(path, encoding="utf-8", errors="replace") as f:
            for line in f:
                name = re.sub(r"\s", "", line.split("#", 1)[0])
                if name:
                    names.add(name)
    return names


def manifests():
    retired = retired_names()
    found = []
    for category in ("tools", "drivers"):
        base = os.path.join(root, category)
        if not os.path.isdir(base):
            continue
        for name in sorted(os.listdir(base)):
            if name.startswith(".") or name in retired:
                continue
            if os.path.isfile(os.path.join(base, name, "murmur.yaml")):
                found.append(category + "/" + name + "/murmur.yaml")
    return found


def is_content(line):
    s = line.strip()
    return s != "" and not s.startswith("#")


def indent(line):
    return len(line) - len(line.lstrip(" "))


def scalar(raw):
    """A plain or quoted scalar, with a trailing comment and one pair of quotes removed."""
    v = (raw or "").strip()
    if v == "" or v.startswith("#"):
        return ""
    if v[0] in "'\"":
        end = v.find(v[0], 1)
        if end != -1:
            after = v[end + 1:].strip()
            if after == "" or after.startswith("#"):
                return v[1:end]
    return re.sub(r"\s+#.*$", "", v).strip()


def keys_at(lines, key_indent):
    """{key: (raw value, line index)} for the lines at exactly key_indent; first wins."""
    keys = {}
    for i, line in enumerate(lines):
        if not is_content(line) or indent(line) != key_indent:
            continue
        m = KEY_RE.match(line.strip())
        if m and m.group(1) not in keys:
            keys[m.group(1)] = (m.group(2), i)
    return keys


def split_items(region):
    """The `- ` items of a block list, each as (text after the dash, key indent, lines)."""
    content = [line for line in region if is_content(line)]
    if not content:
        return []
    item_indent = indent(content[0])
    items = []
    for line in content:
        s = line.strip()
        at_item = indent(line) == item_indent and (s == "-" or s.startswith("- "))
        if at_item:
            after = s[1:]
            text = after.strip()
            key_indent = item_indent + 1 + (len(after) - len(after.lstrip(" "))) if text else None
            items.append([text, key_indent, []])
        elif items and indent(line) > item_indent:
            items[-1][2].append(line)
        else:
            return None
    return items


def check_methods(region):
    items = split_items(region)
    if items is None:
        return [METHODS_NOT_BLOCK], 0
    reasons = []
    for i, (text, key_indent, rest) in enumerate(items):
        if text.startswith(("{", "[")):
            reasons.append(
                "auth.methods[%d] is not a block mapping; write its keys in block style" % i
            )
            continue
        if key_indent is None and rest:
            key_indent = indent(rest[0])
        fields = {}
        if text:
            m = KEY_RE.match(text)
            if m:
                fields[m.group(1)] = m.group(2)
        if key_indent is not None:
            for key, (raw, _) in keys_at(rest, key_indent).items():
                fields.setdefault(key, raw)
        kind = scalar(fields.get("kind")) if "kind" in fields else None
        if kind not in KINDS:
            reasons.append(
                "auth.methods[%d].kind is missing or not one of api_key, oauth2, env_token" % i
            )
        if "credential" not in fields:
            if kind in NEEDS_CREDENTIAL:
                reasons.append(
                    "auth.methods[%d].credential is missing; name the variable that holds "
                    "the credential" % i
                )
        elif not CREDENTIAL_RE.fullmatch(scalar(fields["credential"])):
            reasons.append(
                "auth.methods[%d].credential is not an upper-case variable name "
                "(^[A-Z][A-Z0-9_]*$)" % i
            )
    return reasons, len(items)


def check(lines):
    auth_at = next((i for i, l in enumerate(lines) if l.startswith("auth:")), None)
    if auth_at is None:
        if any(l.startswith("upstream_auth:") for l in lines):
            return [
                "has upstream_auth: but no auth: block; add auth: naming the requirement, "
                "the method's kind and the credential's variable name, or "
                "auth: { requirement: none } for a keyless upstream"
            ]
        return [
            "no top-level auth: block; add auth: { requirement: none } for an artifact "
            "that needs no credential, or auth: with requirement, methods, kind and credential"
        ]

    inline = lines[auth_at][len("auth:"):]
    if inline.strip() != "" and not inline.strip().startswith("#"):
        return [] if INLINE_NONE_RE.match(inline) else [NOT_BLOCK]

    block = []
    for line in lines[auth_at + 1:]:
        if is_content(line) and indent(line) == 0:
            break
        block.append(line)

    content = [line for line in block if is_content(line)]
    key_indent = indent(content[0]) if content else None
    keys = keys_at(block, key_indent) if content else {}

    reasons = []
    requirement = scalar(keys["requirement"][0]) if "requirement" in keys else None
    if requirement not in REQUIREMENTS:
        reasons.append("auth.requirement is missing or not one of required, optional, none")

    if "methods" in keys:
        raw, at = keys["methods"]
        inline_methods = scalar(raw)
        if requirement == "none":
            reasons.append("auth.methods must be absent under requirement: none")
        elif inline_methods != "":
            if re.fullmatch(r"\[\s*\]", inline_methods):
                if requirement in REQUIREMENTS:
                    reasons.append(
                        "auth.methods needs at least one method under requirement: %s"
                        % requirement
                    )
            else:
                reasons.append(METHODS_NOT_BLOCK)
        else:
            # A block list's items sit deeper than `methods:`, or at its indent behind a dash.
            region = []
            for line in block[at + 1:]:
                if is_content(line):
                    s = line.strip()
                    deeper = indent(line) > key_indent
                    dash = indent(line) == key_indent and (s == "-" or s.startswith("- "))
                    if not (deeper or dash):
                        break
                region.append(line)
            method_reasons, count = check_methods(region)
            reasons.extend(method_reasons)
            if count == 0 and not method_reasons and requirement in REQUIREMENTS:
                reasons.append(
                    "auth.methods needs at least one method under requirement: %s" % requirement
                )
    elif requirement in ("required", "optional"):
        reasons.append(
            "auth.methods needs at least one method under requirement: %s" % requirement
        )
    return reasons


paths = manifests()
failures = 0
for rel in paths:
    try:
        with open(os.path.join(root, rel), encoding="utf-8", errors="replace") as f:
            text = f.read()
    except OSError as e:
        reasons = ["cannot be read: %s" % e.strerror]
    else:
        if text.startswith("\ufeff"):
            text = text[1:]
        reasons = check(text.splitlines())
    if reasons:
        failures += 1
        print("error: %s: %s" % (rel, "; ".join(reasons)), file=sys.stderr)

if failures:
    print(
        "%d of %d tool and driver manifest(s) fail the auth check" % (failures, len(paths)),
        file=sys.stderr,
    )
    sys.exit(1)
print("OK: %d tool and driver manifest(s) declare auth" % len(paths))
PY
