//! The packaged murmur.yaml grants nothing: the operator's folder declares every tool.

const MANIFEST: &str = include_str!("../murmur.yaml");

/// The top-level keys of the manifest, in order.
fn top_level_keys() -> Vec<&'static str> {
    MANIFEST
        .lines()
        .filter(|line| !line.starts_with([' ', '\t', '-', '#']) && !line.is_empty())
        .filter_map(|line| line.split_once(':').map(|(key, _)| key))
        .collect()
}

#[test]
fn the_manifest_declares_no_artifacts_capabilities_config_or_inference() {
    let keys = top_level_keys();
    for key in [
        "artifacts",
        "capabilities",
        "config",
        "inference",
        "auth",
        "implementation",
    ] {
        assert!(!keys.contains(&key), "murmur.yaml declares '{key}:'");
    }
    assert_eq!(
        keys,
        [
            "name",
            "version",
            "runtime",
            "description",
            "requires_files"
        ]
    );
}

#[test]
fn the_manifest_is_a_capsule_packing_one_wasm() {
    assert!(MANIFEST.contains("\nruntime: capsule\n"));
    assert!(MANIFEST.starts_with("name: capsule-tool-calls\n"));
    assert!(MANIFEST.contains("requires_files:\n  - capsule_tool_calls.wasm\n"));
}
