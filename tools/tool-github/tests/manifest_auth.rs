//! Pins the `auth:` block of `tools/tool-github/murmur.yaml`, which names the credential the tool
//! needs. `mur build` checks the block and packs it for people and registries to read; the
//! runtime never reads it. The credential gateway reads `upstream_auth:` instead, which
//! `manifest_declares_the_auth_scheme_the_gateway_will_read` in `src/lib.rs` pins.

use serde_norway::Value;

const MANIFEST: &str = "tools/tool-github/murmur.yaml";

/// Asserts that `auth.methods[index]` holds exactly the keys of `expected`, each with its value.
fn assert_method(methods: &[Value], index: usize, expected: &[(&str, &str)]) {
    let path = format!("auth.methods[{index}]");
    let Some(method) = methods[index].as_mapping() else {
        panic!("{MANIFEST}: {path} is not a mapping, expected the keys {expected:?}");
    };
    let mut keys: Vec<&str> = method.keys().filter_map(Value::as_str).collect();
    let mut want: Vec<&str> = expected.iter().map(|(key, _)| *key).collect();
    keys.sort_unstable();
    want.sort_unstable();
    assert!(
        keys == want && method.len() == want.len(),
        "{MANIFEST}: {path} has the keys {keys:?}, expected exactly {want:?}"
    );
    for (key, value) in expected {
        let got = method.get(*key).and_then(Value::as_str);
        assert_eq!(
            got,
            Some(*value),
            "{MANIFEST}: {path}.{key} is {got:?}, expected {value:?}"
        );
        if *key == "note" {
            let chars = value.chars().count();
            assert!(
                chars <= 200 && !value.chars().any(char::is_control),
                "{MANIFEST}: {path}.note is {chars} characters, expected at most 200 with no \
                 control character"
            );
        }
    }
}

#[test]
fn manifest_declares_the_credential_it_needs() {
    let manifest: Value = serde_norway::from_str(include_str!("../murmur.yaml"))
        .unwrap_or_else(|err| panic!("{MANIFEST} does not parse: {err}"));
    assert!(
        manifest.get("upstream_auth").is_some(),
        "{MANIFEST}: upstream_auth is absent, expected the block the credential gateway reads"
    );
    let Some(auth) = manifest.get("auth").and_then(Value::as_mapping) else {
        panic!("{MANIFEST}: auth is absent or not a mapping, expected requirement: required");
    };
    let requirement = auth.get("requirement").and_then(Value::as_str);
    assert_eq!(
        requirement,
        Some("required"),
        "{MANIFEST}: auth.requirement is {requirement:?}, expected \"required\""
    );
    let Some(methods) = auth.get("methods").and_then(Value::as_sequence) else {
        panic!("{MANIFEST}: auth.methods is absent or not a list, expected 2 methods");
    };
    assert_eq!(
        methods.len(),
        2,
        "{MANIFEST}: auth.methods has {} entries, expected 2",
        methods.len()
    );
    assert_method(
        methods,
        0,
        &[
            ("kind", "api_key"),
            ("credential", "GITHUB_TOKEN"),
            ("endpoint", "https://api.github.com"),
        ],
    );
    assert_method(
        methods,
        1,
        &[
            ("kind", "env_token"),
            ("note", "The config owners block (owners: {owner: VARIABLE}) sends that owner's calls directly to api_url with the token in that environment variable, which capabilities.env.allow must list."),
        ],
    );
}
