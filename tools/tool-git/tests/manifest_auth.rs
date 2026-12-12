//! Pins the `auth:` block of `tools/tool-git/murmur.yaml`, which says the tool needs no key or
//! token. `mur build` checks the block and packs it for people and registries to read; the
//! runtime never reads it.
//!
//! The tool runs the host's `git`; a remote that asks for credentials is answered by the host
//! git's own configuration, never by a key the tool takes.

use serde_norway::Value;

const MANIFEST: &str = "tools/tool-git/murmur.yaml";

#[test]
fn manifest_declares_no_credential() {
    let manifest: Value = serde_norway::from_str(include_str!("../murmur.yaml"))
        .unwrap_or_else(|err| panic!("{MANIFEST} does not parse: {err}"));
    let Some(auth) = manifest.get("auth").and_then(Value::as_mapping) else {
        panic!(
            "{MANIFEST}: auth is absent or not a mapping, expected auth: {{ requirement: none }}"
        );
    };
    let requirement = auth.get("requirement").and_then(Value::as_str);
    assert_eq!(
        requirement,
        Some("none"),
        "{MANIFEST}: auth.requirement is {requirement:?}, expected \"none\""
    );
    let keys: Vec<&str> = auth.keys().filter_map(Value::as_str).collect();
    assert_eq!(
        auth.len(),
        1,
        "{MANIFEST}: auth has the keys {keys:?}, expected only requirement (auth.methods is absent \
         under requirement: none)"
    );
    assert!(
        manifest.get("upstream_auth").is_none(),
        "{MANIFEST}: upstream_auth is present, expected it absent; an upstream_auth: block takes a \
         key, so auth: must name it; update this test"
    );
}
