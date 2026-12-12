//! Pins the `auth:` block of `tools/tool-google-calendar/murmur.yaml`, which names the OAuth
//! credential the tool needs and who supplies it. `mur` built from murmur #529 or later checks
//! the block at build and packs it for people and registries to read; the runtime never reads
//! it. The credential gateway reads `upstream_auth:` instead, which
//! `manifest_declares_the_auth_scheme_the_gateway_will_read` in `src/lib.rs` pins.

use serde_norway::Value;

const MANIFEST: &str = "tools/tool-google-calendar/murmur.yaml";

#[test]
fn manifest_declares_the_oauth2_credential_a_controller_supplies() {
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
        panic!("{MANIFEST}: auth.methods is absent or not a list, expected 1 method");
    };
    assert_eq!(
        methods.len(),
        1,
        "{MANIFEST}: auth.methods has {} entries, expected 1",
        methods.len()
    );

    let path = "auth.methods[0]";
    let Some(method) = methods[0].as_mapping() else {
        panic!("{MANIFEST}: {path} is not a mapping, expected an oauth2 method");
    };
    let mut keys: Vec<&str> = method.keys().filter_map(Value::as_str).collect();
    keys.sort_unstable();
    let mut want = vec![
        "kind",
        "credential",
        "endpoint",
        "scopes",
        "expires",
        "supplied_by",
        "note",
    ];
    want.sort_unstable();
    let missing: Vec<&str> = want.iter().copied().filter(|k| !keys.contains(k)).collect();
    let extra: Vec<&str> = keys.iter().copied().filter(|k| !want.contains(k)).collect();
    assert!(
        keys == want && method.len() == want.len(),
        "{MANIFEST}: {path} has the keys {keys:?} (missing {missing:?}, unexpected {extra:?}), \
         expected exactly {want:?}"
    );

    for (key, expected) in [
        ("kind", "oauth2"),
        ("credential", "GOOGLE_CALENDAR_TOKEN"),
        ("endpoint", "https://www.googleapis.com"),
        ("supplied_by", "controller"),
    ] {
        let got = method.get(key).and_then(Value::as_str);
        assert_eq!(
            got,
            Some(expected),
            "{MANIFEST}: {path}.{key} is {got:?}, expected {expected:?}"
        );
    }

    let scopes = method.get("scopes");
    let scope_list: Option<Vec<&str>> = scopes
        .and_then(Value::as_sequence)
        .map(|items| items.iter().filter_map(Value::as_str).collect());
    assert!(
        scopes.and_then(Value::as_sequence).map(Vec::len) == scope_list.as_ref().map(Vec::len)
            && scope_list.as_deref()
                == Some(&["https://www.googleapis.com/auth/calendar.readonly"][..]),
        "{MANIFEST}: {path}.scopes is {scopes:?}, expected the sequence \
         [\"https://www.googleapis.com/auth/calendar.readonly\"]"
    );

    let expires = method.get("expires");
    assert_eq!(
        expires.and_then(Value::as_bool),
        Some(true),
        "{MANIFEST}: {path}.expires is {expires:?}, expected the boolean true"
    );

    let note = method.get("note").and_then(Value::as_str);
    let Some(note) = note else {
        panic!(
            "{MANIFEST}: {path}.note is {:?}, expected a string",
            method.get("note")
        );
    };
    let chars = note.chars().count();
    assert!(
        chars <= 200 && !note.chars().any(char::is_control),
        "{MANIFEST}: {path}.note is {chars} characters, expected at most 200 with no control \
         character"
    );
}
