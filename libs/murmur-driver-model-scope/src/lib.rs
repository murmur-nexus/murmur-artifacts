//! Every driver says whether it serves only the models it lists.
//!
//! The rule, checked over every `drivers/*/murmur.yaml` by the test in this crate:
//!
//! | Driver's `murmur.yaml` | Must |
//! |---|---|
//! | a non-empty `models:` mapping | declare top-level `serves_only_listed_models` as a YAML boolean, and carry `fn declared_model_scope_matches_the_code` under its `src/` |
//! | no `models:`, or an empty one | not declare `serves_only_listed_models` |
//!
//! `true` means the driver's request path refuses every model `models:` does not list, so `mur`
//! refuses a capsule naming another model at launch (`E-RUN-068`). `false` means it serves any
//! id, and `models:` only declares the limits of the ones it lists. Each driver's
//! `declared_model_scope_matches_the_code` asks its own request path for an unlisted model and
//! fails when the outcome disagrees with the value; this crate makes sure that test exists.
//!
//! The library is empty. Nothing depends on this crate, so no artifact's bytes depend on it.

#[cfg(test)]
mod tests {
    use serde_norway::Value;
    use std::fs;
    use std::path::{Path, PathBuf};

    const KEY: &str = "serves_only_listed_models";
    const UNIT_TEST: &str = "fn declared_model_scope_matches_the_code(";

    /// Checks one driver's manifest, and the concatenation of every `.rs` file under its `src/`,
    /// against the rule in the crate docs.
    fn check_driver(name: &str, manifest_yaml: &str, sources: &str) -> Result<(), String> {
        let manifest = format!("drivers/{name}/murmur.yaml");
        let parsed: Value = serde_norway::from_str(manifest_yaml)
            .map_err(|err| format!("{manifest} does not parse as YAML: {err}"))?;
        let lists_models = parsed
            .get("models")
            .and_then(Value::as_mapping)
            .is_some_and(|models| !models.is_empty());

        match parsed.get(KEY) {
            None if lists_models => Err(format!(
                "{manifest} lists models: but does not declare {KEY}; a driver with a models: \
                 block declares it: true if the driver refuses every other model, false if it \
                 serves any"
            )),
            None => Ok(()),
            Some(value) if !value.is_bool() => Err(format!(
                "{manifest} declares {KEY}: {value:?}, which is not a YAML boolean; write true or \
                 false"
            )),
            Some(_) if !lists_models => Err(format!(
                "{manifest} declares {KEY} but lists no models:; only a driver with a non-empty \
                 models: block declares it"
            )),
            Some(_) if !sources.contains(UNIT_TEST) => Err(format!(
                "{manifest} declares {KEY} but drivers/{name}/src/ has no `{UNIT_TEST}`; a driver \
                 that declares it carries that unit test, which checks the value against the \
                 driver's request path"
            )),
            Some(_) => Ok(()),
        }
    }

    /// Every `.rs` file under `dir`, recursively, in path order.
    fn rust_sources(dir: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return files;
        };
        let mut paths: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                files.extend(rust_sources(&path));
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
        files
    }

    const STRICT: &str = "name: driver-x\nruntime: driver\n\
        serves_only_listed_models: true\n\
        models:\n  x-1:\n    max_output_tokens: 8\n    context_window: 16\n";
    const SERVES_ANY: &str = "name: driver-x\nruntime: driver\n\
        serves_only_listed_models: false\n\
        models:\n  x-1:\n    max_output_tokens: 8\n    context_window: 16\n";
    const UNDECLARED: &str = "name: driver-x\nruntime: driver\n\
        models:\n  x-1:\n    max_output_tokens: 8\n    context_window: 16\n";
    const WITH_TEST: &str = "#[test]\nfn declared_model_scope_matches_the_code() {}\n";

    fn refusal(manifest_yaml: &str, sources: &str) -> String {
        check_driver("driver-x", manifest_yaml, sources).expect_err("the driver must be refused")
    }

    #[test]
    fn accepts_a_driver_that_serves_only_its_models_and_carries_the_test() {
        assert_eq!(check_driver("driver-x", STRICT, WITH_TEST), Ok(()));
    }

    #[test]
    fn accepts_a_driver_that_serves_any_model_and_carries_the_test() {
        assert_eq!(check_driver("driver-x", SERVES_ANY, WITH_TEST), Ok(()));
    }

    #[test]
    fn accepts_a_driver_without_models_that_declares_nothing() {
        assert_eq!(
            check_driver("driver-x", "name: driver-x\nruntime: driver\n", ""),
            Ok(())
        );
    }

    #[test]
    fn refuses_a_driver_that_lists_models_and_declares_nothing() {
        let err = refusal(UNDECLARED, WITH_TEST);
        assert!(
            err.starts_with("drivers/driver-x/murmur.yaml lists models: but does not declare serves_only_listed_models;"),
            "{err}"
        );
    }

    #[test]
    fn refuses_a_value_that_is_not_a_yaml_boolean() {
        for value in ["\"true\"", "1", "yes", ""] {
            let manifest = STRICT.replace(
                "serves_only_listed_models: true",
                &format!("serves_only_listed_models: {value}"),
            );
            let err = refusal(&manifest, WITH_TEST);
            assert!(
                err.starts_with(
                    "drivers/driver-x/murmur.yaml declares serves_only_listed_models: "
                ) && err.contains("which is not a YAML boolean"),
                "{value}: {err}"
            );
        }
    }

    #[test]
    fn refuses_the_key_without_a_models_block() {
        for manifest in [
            "name: driver-x\nruntime: driver\nserves_only_listed_models: false\n",
            "name: driver-x\nruntime: driver\nserves_only_listed_models: true\nmodels: {}\n",
        ] {
            let err = refusal(manifest, WITH_TEST);
            assert!(
                err.starts_with("drivers/driver-x/murmur.yaml declares serves_only_listed_models but lists no models:;"),
                "{manifest}: {err}"
            );
        }
    }

    #[test]
    fn refuses_a_declaring_driver_without_the_unit_test() {
        for manifest in [STRICT, SERVES_ANY] {
            let err = refusal(
                manifest,
                "#[test]\nfn manifest_models_cover_every_accepted_model() {}\n",
            );
            assert!(
                err.starts_with("drivers/driver-x/murmur.yaml declares serves_only_listed_models but drivers/driver-x/src/ has no `fn declared_model_scope_matches_the_code(`;"),
                "{err}"
            );
        }
    }

    #[test]
    fn every_driver_with_a_model_list_declares_its_scope() {
        let drivers = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../drivers"));
        let mut dirs: Vec<PathBuf> = fs::read_dir(drivers)
            .unwrap_or_else(|err| panic!("{} must be readable: {err}", drivers.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        dirs.sort();

        let mut checked = 0;
        let mut failures = Vec::new();
        for dir in dirs {
            let Ok(manifest_yaml) = fs::read_to_string(dir.join("murmur.yaml")) else {
                continue;
            };
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            let sources: String = rust_sources(&dir.join("src"))
                .iter()
                .map(|file| fs::read_to_string(file).unwrap())
                .collect();
            checked += 1;
            if let Err(err) = check_driver(&name, &manifest_yaml, &sources) {
                failures.push(err);
            }
        }

        assert!(
            checked > 0,
            "no drivers/*/murmur.yaml was read under {}",
            drivers.display()
        );
        assert!(
            failures.is_empty(),
            "{} of {checked} drivers break the model-scope rule:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}
