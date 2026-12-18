#!/usr/bin/env bash
# Build one murmur-artifacts artifact and install it into a capsule, packed exactly as
# a release packs it.
#
# The artifact's directory and kind come from scripts/list-artifacts.sh. A wasm
# artifact is built for wasm32-wasip2 (after scripts/wasi-sdk.sh installs the pinned
# C toolchain) and validated, and a skill compiles nothing; then
# scripts/package-artifact.sh packs it with `mur build`, and `mur install ./<zip>`
# installs it into the capsule.
#
# An artifact installed from a file belongs to scope `local`, not `murmur`: the store
# holds it at .murmur/artifacts/local/<name>/<version>/, `mur install` pins it in
# murmur.lock as `local/<name>`, and the capsule names it `local/<name>` in its
# `artifacts:`. `mur install` replaces that pin on every install, so a rebuild at an
# unchanged version re-pins the new bytes; this script checks the pin came out as the
# zip's sha256 rather than writing it.
#
# A script capsule artifact (`runtime: capsule`, under capsules/) is never an
# `artifacts:` entry, so it takes no `mur install` and no lock check. It is built,
# validated and packed the same way; then the zip's one root `*.wasm` entry is copied to
# <target-capsule-dir>/capsule.wasm, the component `mur run` loads first from that folder,
# and its sha256 is printed. The folder's own murmur.yaml declares the tools the component
# may call. A folder whose murmur.yaml holds an `inference:` block is refused: that is an
# agent capsule, which never runs a capsule component.
#
# Usage:
#   scripts/local-install.sh <artifact-name> <target-capsule-dir>
#
# <target-capsule-dir> must be a capsule folder holding murmur.yaml; the install lands
# in its .murmur/ and its murmur.lock, or for a script capsule artifact in its
# capsule.wasm. Any other folder is refused before anything is built.
#
# Example:
#   scripts/local-install.sh hook-compact /path/to/capsule-folder
#
# `mur` is $MUR_BIN, else `mur` on PATH, and must have the `index` subcommand.
set -euo pipefail

NAME="${1:?artifact name, e.g. hook-compact}"
# Unquoted so the escaped apostrophe reads the same in every bash: inside "${2:?…}" a
# bare ' opens a quote, and \' keeps its backslash in some shells.
CAPSULE_DIR=${2:?target capsule folder (the folder holding the capsule\'s murmur.yaml)}
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
. "$SCRIPT_DIR/lib/common.sh"

# `mur install` walks up to the nearest murmur.yaml, so from a folder without one it
# either fails with E-IO-001 or installs into a parent capsule.
if [ ! -f "$CAPSULE_DIR/murmur.yaml" ]; then
  echo "error: $CAPSULE_DIR holds no murmur.yaml; the target must be a capsule folder holding murmur.yaml" >&2
  exit 1
fi

require_mur
export MUR_BIN="$MUR"

ROW="$(bash "$SCRIPT_DIR/list-artifacts.sh" | awk -F'\t' -v n="$NAME" '$2 == n')"
if [ -z "$ROW" ]; then
  echo "error: no artifact named '$NAME'; ./scripts/list-artifacts.sh lists them" >&2
  exit 1
fi
IFS=$'\t' read -r ART_PATH _name VERSION RUNTIME KIND <<< "$ROW"
if [ "$RUNTIME" = "capsule" ] && grep -q '^inference:' "$CAPSULE_DIR/murmur.yaml"; then
  echo "error: $CAPSULE_DIR/murmur.yaml has an 'inference:' block; that is an agent capsule, which never runs a capsule component. Place $NAME in a script capsule folder (a murmur.yaml with no 'inference:')" >&2
  exit 1
fi
CAPSULE_DIR="$(cd "$CAPSULE_DIR" && pwd)"
LOCK="$CAPSULE_DIR/murmur.lock"
OUT="$(mktemp -d)"
trap 'rm -rf "$OUT"' EXIT

case "$KIND" in
  wasm)
    echo "→ [1/4] cargo build $NAME ($VERSION) — wasm32-wasip2"
    # The pinned wasi-sdk that .cargo/config.toml names as the wasm32-wasip2 C compiler,
    # for an artifact that compiles C sources (bundled SQLite) into its component.
    bash "$SCRIPT_DIR/wasi-sdk.sh" >/dev/null
    ( cd "$REPO_ROOT" && cargo build -p "$NAME" --target wasm32-wasip2 --release )
    "$REPO_ROOT/scripts/validate-component.sh" "$REPO_ROOT/target/wasm32-wasip2/release/${NAME//-/_}.wasm"
    ;;
  skill)
    echo "→ [1/4] build $NAME ($VERSION) — skill, nothing to compile"
    ;;
esac

echo "→ [2/4] package via mur build"
ZIP="$(bash "$SCRIPT_DIR/package-artifact.sh" "$REPO_ROOT/$ART_PATH" "$OUT")"
echo "    $(basename "$ZIP")"

if [ "$RUNTIME" = "capsule" ]; then
  # The zip's one root *.wasm entry, as the bytes a preset copies out of the installed zip.
  echo "→ [3/4] place $NAME as $CAPSULE_DIR/capsule.wasm"
  python3 - "$ZIP" "$CAPSULE_DIR/capsule.wasm" <<'PY'
import os, shutil, sys, zipfile
zip_path, dest = sys.argv[1:3]
with zipfile.ZipFile(zip_path) as z:
    roots = [n for n in z.namelist() if "/" not in n and n.endswith(".wasm")]
    if len(roots) != 1:
        sys.exit(f"error: {zip_path} holds {len(roots)} root *.wasm entries; expected exactly one")
    with z.open(roots[0]) as src, open(dest + ".tmp", "wb") as out:
        shutil.copyfileobj(src, out)
os.replace(dest + ".tmp", dest)
PY
  echo "→ [4/4] capsule.wasm sha256 $(sha256_of "$CAPSULE_DIR/capsule.wasm")"
  echo
  echo "✓ placed $NAME@$VERSION → $CAPSULE_DIR/capsule.wasm"
  exit 0
fi

echo "→ [3/4] install into $CAPSULE_DIR"
( cd "$CAPSULE_DIR" && "$MUR" install "$ZIP" )

# The pin `mur install` wrote must be this zip's sha256, under sha256.any: a wasm
# component or skill is one payload for every host.
echo "→ [4/4] check lock local/$NAME@$VERSION"
SHA="$(sha256_of "$ZIP")"
if [ ! -f "$LOCK" ]; then
  echo "error: mur install wrote no murmur.lock in $CAPSULE_DIR" >&2
  exit 1
fi
python3 - "$LOCK" "local/$NAME" "$VERSION" "$SHA" <<'PY'
import sys, yaml
lock_path, name, version, sha = sys.argv[1:5]
doc = yaml.safe_load(open(lock_path)) or {}
entry = next((a for a in doc.get("artifacts", []) or [] if a.get("name") == name), None)
pinned = None
if entry is not None and str(entry.get("resolved_version")) == version:
    hashes = entry.get("sha256") or {}
    pinned = hashes.get("any")
key = "sha256.any"
if pinned != sha:
    print(f"error: murmur.lock does not pin {name}@{version} {key} at {sha} (found {pinned!r})", file=sys.stderr)
    sys.exit(1)
print(f"    lock pins {name}@{version} {key}={sha[:12]}…")
PY

# Regeneration is driven by the manifest pin, so it must name this version, or the
# next run re-locks the wrong one. Check read-only; never edit the manifest here
# (it may carry comments / block scalars a YAML round-trip would mangle).
PINNED="$(python3 - "$CAPSULE_DIR/murmur.yaml" "local/$NAME" <<'PY'
import sys, yaml
try:
    doc = yaml.safe_load(open(sys.argv[1])) or {}
except Exception:
    sys.exit(0)
for a in doc.get("artifacts", []) or []:
    if a.get("name") == sys.argv[2]:
        print(a.get("version", "")); break
PY
)"
if [ "$PINNED" != "$VERSION" ]; then
  echo
  echo "⚠  $CAPSULE_DIR/murmur.yaml pins 'local/$NAME' at \"${PINNED:-<unset>}\", not \"$VERSION\"."
  echo "   Reference this build in the capsule's artifacts: as"
  echo "     - name: local/$NAME"
  echo "       version: \"$VERSION\""
  echo "   — 'murmur/$NAME' names the published release, not this build."
fi

echo
echo "✓ installed local/$NAME@$VERSION → $CAPSULE_DIR"
echo "  Optional: remove stale older version dirs under .murmur/artifacts/local/$NAME/"
