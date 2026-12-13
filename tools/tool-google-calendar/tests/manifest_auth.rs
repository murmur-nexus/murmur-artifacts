//! Pins the `auth:` block of `tools/tool-google-calendar/murmur.yaml`, which names the OAuth
//! credential the tool needs and the two ways it can arrive: Murmur's own sign in, where the
//! credential gateway refreshes the token from the declared `authorize_url` and `token_url`, and a
//! controller that supplies it with `mur control secret`. `mur` checks the block at build and
//! packs it for people and registries to read, and `mur auth login --artifact` reads the gateway
//! method from the packed manifest; the tool itself never reads it. The credential gateway
//! attaches the token as `upstream_auth:` says, which
//! `manifest_declares_the_auth_scheme_the_gateway_will_read` in `src/lib.rs` pins.

use serde_norway::{Mapping, Value};

const MANIFEST: &str = "tools/tool-google-calendar/murmur.yaml";
const SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";
const CONTROLLER_NOTE: &str =
    "A controller such as Nexus signs in, refreshes and supplies the token.";

#[test]
fn manifest_declares_murmur_sign_in_first_and_a_controller_second() {
    let manifest: Value = serde_norway::from_str(include_str!("../murmur.yaml"))
        .unwrap_or_else(|err| panic!("{MANIFEST} does not parse: {err}"));
    assert!(
        manifest.get("upstream_auth").is_some(),
        "{MANIFEST}: upstream_auth is absent, expected the block the credential gateway reads"
    );
    let Some(auth) = manifest.get("auth").and_then(Value::as_mapping) else {
        panic!("{MANIFEST}: auth is absent or not a mapping, expected requirement: required");
    };
    assert_no_client_key("auth", &Value::Mapping(auth.clone()));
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
        "{MANIFEST}: auth.methods has {} entries, expected 2 (Murmur's sign in, then a controller)",
        methods.len()
    );

    let path = "auth.methods[0]";
    let gateway = method_with_keys(
        path,
        &methods[0],
        "gateway",
        &[
            "kind",
            "credential",
            "endpoint",
            "scopes",
            "expires",
            "supplied_by",
            "authorize_url",
            "token_url",
            "authorize_params",
            "note",
        ],
    );
    assert_common_fields(path, gateway);
    assert_strings(
        path,
        gateway,
        &[
            (
                "authorize_url",
                "https://accounts.google.com/o/oauth2/v2/auth",
            ),
            ("token_url", "https://oauth2.googleapis.com/token"),
        ],
    );
    let params_path = format!("{path}.authorize_params");
    let Some(params) = gateway.get("authorize_params").and_then(Value::as_mapping) else {
        panic!(
            "{MANIFEST}: {params_path} is {:?}, expected the mapping \
             {{access_type: offline, prompt: consent}}",
            gateway.get("authorize_params")
        );
    };
    assert_exact_keys(&params_path, params, &["access_type", "prompt"]);
    assert_strings(
        &params_path,
        params,
        &[("access_type", "offline"), ("prompt", "consent")],
    );
    let note = assert_note(path, gateway);
    assert!(
        !note.contains(": "),
        "{MANIFEST}: {path}.note is {note:?}, expected no \": \" so it stays a plain YAML scalar"
    );

    let path = "auth.methods[1]";
    let controller = method_with_keys(
        path,
        &methods[1],
        "controller",
        &[
            "kind",
            "credential",
            "endpoint",
            "scopes",
            "expires",
            "supplied_by",
            "note",
        ],
    );
    assert_common_fields(path, controller);
    assert_strings(path, controller, &[("note", CONTROLLER_NOTE)]);
    assert_note(path, controller);
}

/// The method at `path` as a mapping supplied by `supplied_by` and holding exactly the keys
/// `want`. `supplied_by` is checked first, so methods listed in the wrong order fail on it.
fn method_with_keys<'a>(
    path: &str,
    method: &'a Value,
    supplied_by: &str,
    want: &[&str],
) -> &'a Mapping {
    let Some(method) = method.as_mapping() else {
        panic!("{MANIFEST}: {path} is not a mapping, expected an oauth2 method");
    };
    assert_strings(path, method, &[("supplied_by", supplied_by)]);
    assert_exact_keys(path, method, want);
    method
}

fn assert_exact_keys(path: &str, mapping: &Mapping, want: &[&str]) {
    let mut keys: Vec<&str> = mapping.keys().filter_map(Value::as_str).collect();
    keys.sort_unstable();
    let mut want = want.to_vec();
    want.sort_unstable();
    let missing: Vec<&str> = want.iter().copied().filter(|k| !keys.contains(k)).collect();
    let extra: Vec<&str> = keys.iter().copied().filter(|k| !want.contains(k)).collect();
    assert!(
        keys == want && mapping.len() == want.len(),
        "{MANIFEST}: {path} has the keys {keys:?} (missing {missing:?}, unexpected {extra:?}), \
         expected exactly {want:?}"
    );
}

/// The fields both methods share: the same oauth2 credential, endpoint, scope and expiry.
fn assert_common_fields(path: &str, method: &Mapping) {
    assert_strings(
        path,
        method,
        &[
            ("kind", "oauth2"),
            ("credential", "GOOGLE_CALENDAR_TOKEN"),
            ("endpoint", "https://www.googleapis.com"),
        ],
    );

    let scopes = method.get("scopes");
    let scope_list: Option<Vec<&str>> = scopes
        .and_then(Value::as_sequence)
        .map(|items| items.iter().filter_map(Value::as_str).collect());
    assert!(
        scopes.and_then(Value::as_sequence).map(Vec::len) == scope_list.as_ref().map(Vec::len)
            && scope_list.as_deref() == Some(&[SCOPE][..]),
        "{MANIFEST}: {path}.scopes is {scopes:?}, expected the sequence [{SCOPE:?}]"
    );

    let expires = method.get("expires");
    assert_eq!(
        expires.and_then(Value::as_bool),
        Some(true),
        "{MANIFEST}: {path}.expires is {expires:?}, expected the boolean true"
    );
}

fn assert_strings(path: &str, mapping: &Mapping, expected: &[(&str, &str)]) {
    for &(key, want) in expected {
        let got = mapping.get(key).and_then(Value::as_str);
        assert_eq!(
            got,
            Some(want),
            "{MANIFEST}: {path}.{key} is {got:?}, expected {want:?}"
        );
    }
}

/// The method's `note`, checked to be at most 200 characters with no control character.
fn assert_note<'a>(path: &str, method: &'a Mapping) -> &'a str {
    let Some(note) = method.get("note").and_then(Value::as_str) else {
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
    note
}

/// A client id or secret is the operator's, kept in their own config, never in the manifest.
fn assert_no_client_key(path: &str, value: &Value) {
    match value {
        Value::Mapping(mapping) => {
            for (key, child) in mapping {
                let name = key.as_str().unwrap_or("<non-string key>");
                assert!(
                    name != "client_id" && name != "client_secret",
                    "{MANIFEST}: {path}.{name} is present, expected no client_id or client_secret \
                     anywhere under auth"
                );
                assert_no_client_key(&format!("{path}.{name}"), child);
            }
        }
        Value::Sequence(items) => {
            for (index, item) in items.iter().enumerate() {
                assert_no_client_key(&format!("{path}[{index}]"), item);
            }
        }
        Value::Tagged(tagged) => assert_no_client_key(path, &tagged.value),
        _ => {}
    }
}
