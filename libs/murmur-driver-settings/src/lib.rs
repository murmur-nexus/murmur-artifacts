//! How a driver reads `inference.effort`, `inference.thinking` and the keys of
//! `inference.driver.config`, with the refusal texts. Every driver that links this crate refuses a
//! moved key, an unknown key or an undeclared value in the same words.
//!
//! | Driver kind | `inference.driver.config` | `effort` and `thinking` |
//! |---|---|---|
//! | HTTP | [`read_driver_config`] on `MURMUR_INFERENCE_DRIVER_CONFIG` | [`parse_thinking`], [`check_effort`], [`check_thinking`] on the inference request's top-level members |
//! | process | [`refuse_unread_keys`] on its config object | [`check`] on its launch request |
//!
//! murmur checks each written `inference.effort` / `inference.thinking` against the lists the
//! driver's `murmur.yaml` declares for the model, one key at a time. The driver checks the same
//! lists again, because a stale `mur` reaches it too, and it alone refuses a combination of the
//! two.
//!
//! Every refusal is an `Err(String)` starting `driver: `, which the driver returns before it
//! sends a request or plans a launch.

use serde_json::{Map, Value};

/// What a refusal calls the model when the request names none.
pub const HARNESS_DEFAULT_MODEL: &str = "the harness's default model";

/// The keys `inference.driver.config` no longer carries, each with the manifest field that
/// replaced it. A driver refuses them by name rather than as unknown keys, so a capsule written
/// for an older driver learns where the setting went.
pub const MOVED_KEYS: &[(&str, &str)] = &[
    ("reasoning_effort", "inference.effort"),
    ("thinking", "inference.thinking"),
];

/// `inference.driver.config` as a JSON object, holding only keys in `accepted`.
///
/// `None`, a blank string, `null` and `{}` give an empty map. Otherwise the config must be a JSON
/// object, and its keys are held to `accepted` by [`refuse_unread_keys`].
pub fn read_driver_config(
    raw: Option<&str>,
    accepted: &[&str],
) -> Result<Map<String, Value>, String> {
    let Some(raw) = raw.filter(|raw| !raw.trim().is_empty()) else {
        return Ok(Map::new());
    };
    let parsed: Value = serde_json::from_str(raw)
        .map_err(|err| format!("driver: inference.driver.config is not valid JSON: {err}"))?;
    let config = match parsed {
        Value::Null => return Ok(Map::new()),
        Value::Object(config) => config,
        _ => return Err("driver: inference.driver.config must be a JSON object".to_string()),
    };
    refuse_unread_keys(&config, accepted)?;
    Ok(config)
}

/// Refuses a config object holding a key outside `accepted`: a key in [`MOVED_KEYS`] is refused
/// naming its replacement (the first present, in sorted order), then any other such key is listed
/// with the accepted set, both sorted.
pub fn refuse_unread_keys(config: &Map<String, Value>, accepted: &[&str]) -> Result<(), String> {
    let mut moved: Vec<&(&str, &str)> = MOVED_KEYS
        .iter()
        .filter(|(key, _)| config.contains_key(*key))
        .collect();
    moved.sort();
    if let Some((key, new)) = moved.first() {
        return Err(format!(
            "driver: inference.driver.config key {key} is not read; set {new} in the capsule's \
             murmur.yaml instead"
        ));
    }

    let mut unrecognised: Vec<&str> = config
        .keys()
        .map(String::as_str)
        .filter(|key| !accepted.contains(key))
        .collect();
    if !unrecognised.is_empty() {
        unrecognised.sort_unstable();
        let mut accepted = accepted.to_vec();
        accepted.sort_unstable();
        let accepted = if accepted.is_empty() {
            "none".to_string()
        } else {
            accepted.join(", ")
        };
        return Err(format!(
            "driver: unrecognised inference.driver.config key(s): {}. Accepted keys: {accepted}",
            unrecognised.join(", ")
        ));
    }
    Ok(())
}

/// A thinking setting, as `inference.thinking` spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thinking {
    Enabled,
    Disabled,
}

impl Thinking {
    /// The word murmur sends and a `murmur.yaml` `thinking:` list holds.
    pub fn as_str(self) -> &'static str {
        match self {
            Thinking::Enabled => "enabled",
            Thinking::Disabled => "disabled",
        }
    }
}

/// The request's `thinking` member: `None` when absent, else exactly `enabled` or `disabled`,
/// the two words murmur sends.
pub fn parse_thinking(value: Option<&str>) -> Result<Option<Thinking>, String> {
    match value {
        None => Ok(None),
        Some("enabled") => Ok(Some(Thinking::Enabled)),
        Some("disabled") => Ok(Some(Thinking::Disabled)),
        Some(other) => Err(format!(
            "driver: thinking must be enabled or disabled, got \"{other}\""
        )),
    }
}

/// Refuses `effort` unless `takes`, the effort list `driver` declares for `model`, holds it.
pub fn check_effort(driver: &str, model: &str, effort: &str, takes: &[&str]) -> Result<(), String> {
    if takes.contains(&effort) {
        return Ok(());
    }
    Err(if takes.is_empty() {
        format!(
            "driver: effort {effort} is not available on {model}, which takes no effort; remove \
             inference.effort"
        )
    } else {
        format!(
            "driver: effort {effort} is not available on {model}; {driver} takes effort {} there",
            takes.join(", ")
        )
    })
}

/// Refuses `thinking` unless `takes`, the thinking list `driver` declares for `model`, holds it.
pub fn check_thinking(
    driver: &str,
    model: &str,
    thinking: Thinking,
    takes: &[Thinking],
) -> Result<(), String> {
    if takes.contains(&thinking) {
        return Ok(());
    }
    let thinking = thinking.as_str();
    Err(if takes.is_empty() {
        format!(
            "driver: thinking: {thinking} is not available on {model}, which takes no thinking \
             setting; remove inference.thinking"
        )
    } else {
        let takes = takes
            .iter()
            .map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "driver: thinking: {thinking} is not available on {model}; {driver} takes thinking \
             {takes} there"
        )
    })
}

/// The effort and thinking values a driver takes for one model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Declared {
    /// Each `inference.effort` word the driver passes on; empty takes none.
    pub effort: &'static [&'static str],
    /// Each `inference.thinking` setting the driver passes on; empty takes none.
    pub thinking: &'static [Thinking],
}

/// A request's effort and thinking, once both are known to be declared for its model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub effort: Option<&'static str>,
    pub thinking: Option<Thinking>,
}

/// Holds `effort` and `thinking` to `declared`, the row of the request's `model` (trimmed, and
/// `None` when blank), refusing in turn: a `thinking` word that is not a setting, an effort the
/// row does not list, a thinking setting it does not list. `driver` is the artifact name a
/// refusal names.
pub fn check(
    driver: &str,
    model: Option<&str>,
    declared: Declared,
    effort: Option<&str>,
    thinking: Option<&str>,
) -> Result<Settings, String> {
    let thinking = parse_thinking(thinking)?;
    let model = model.unwrap_or(HARNESS_DEFAULT_MODEL);
    if let Some(effort) = effort {
        check_effort(driver, model, effort, declared.effort)?;
    }
    if let Some(thinking) = thinking {
        check_thinking(driver, model, thinking, declared.thinking)?;
    }
    Ok(Settings {
        // The declared word, so what reaches a flag is the driver's own spelling.
        effort: declared
            .effort
            .iter()
            .copied()
            .find(|word| Some(*word) == effort),
        thinking,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ACCEPTED: &[&str] = &["store", "beta"];

    #[test]
    fn an_absent_blank_null_or_empty_config_is_an_empty_map() {
        for raw in [None, Some(""), Some("  \n"), Some("null"), Some("{}")] {
            assert_eq!(read_driver_config(raw, ACCEPTED), Ok(Map::new()), "{raw:?}");
            assert_eq!(read_driver_config(raw, &[]), Ok(Map::new()), "{raw:?}");
        }
    }

    #[test]
    fn an_accepted_key_comes_back_with_its_value() {
        let config = read_driver_config(Some(r#"{"store":true,"beta":["a"]}"#), ACCEPTED).unwrap();
        assert_eq!(Value::Object(config), json!({"store": true, "beta": ["a"]}));
    }

    #[test]
    fn a_config_that_is_not_json_is_refused_with_the_parse_error() {
        let err = read_driver_config(Some("not json"), ACCEPTED).unwrap_err();
        let parse = serde_json::from_str::<Value>("not json").unwrap_err();
        assert_eq!(
            err,
            format!("driver: inference.driver.config is not valid JSON: {parse}")
        );
    }

    #[test]
    fn a_config_that_is_not_an_object_is_refused() {
        for raw in ["[]", "\"thinking\"", "3", "true"] {
            assert_eq!(
                read_driver_config(Some(raw), ACCEPTED),
                Err("driver: inference.driver.config must be a JSON object".to_string()),
                "{raw}"
            );
        }
    }

    fn refused(config: Value, accepted: &[&str]) -> Result<(), String> {
        refuse_unread_keys(config.as_object().expect("an object"), accepted)
    }

    #[test]
    fn unknown_keys_are_listed_sorted_with_the_sorted_accepted_set() {
        assert_eq!(
            refused(
                json!({"zeta": 1, "store": true, "alpha": 2}),
                &["store", "beta"]
            ),
            Err(
                "driver: unrecognised inference.driver.config key(s): alpha, zeta. Accepted \
                 keys: beta, store"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_moved_key_is_refused_even_when_a_driver_lists_it_as_accepted() {
        assert!(refused(json!({"thinking": "enabled"}), &["thinking"])
            .unwrap_err()
            .contains("set inference.thinking"));
    }

    #[test]
    fn each_moved_key_is_refused_naming_its_replacement() {
        assert_eq!(
            read_driver_config(Some(r#"{"reasoning_effort":"high"}"#), ACCEPTED),
            Err(
                "driver: inference.driver.config key reasoning_effort is not read; set \
                 inference.effort in the capsule's murmur.yaml instead"
                    .to_string()
            )
        );
        assert_eq!(
            read_driver_config(Some(r#"{"thinking":"enabled"}"#), ACCEPTED),
            Err(
                "driver: inference.driver.config key thinking is not read; set \
                 inference.thinking in the capsule's murmur.yaml instead"
                    .to_string()
            )
        );
    }

    #[test]
    fn the_first_moved_key_in_sorted_order_is_named_before_any_unknown_key() {
        assert_eq!(
            read_driver_config(
                Some(r#"{"zzz":1,"thinking":"enabled","reasoning_effort":"high","aaa":2}"#),
                ACCEPTED
            ),
            Err(
                "driver: inference.driver.config key reasoning_effort is not read; set \
                 inference.effort in the capsule's murmur.yaml instead"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_driver_that_reads_no_key_says_none() {
        assert_eq!(
            read_driver_config(Some(r#"{"store":true}"#), &[]),
            Err(
                "driver: unrecognised inference.driver.config key(s): store. Accepted keys: none"
                    .to_string()
            )
        );
    }

    #[test]
    fn thinking_takes_exactly_the_two_words_murmur_sends() {
        assert_eq!(parse_thinking(None), Ok(None));
        assert_eq!(parse_thinking(Some("enabled")), Ok(Some(Thinking::Enabled)));
        assert_eq!(
            parse_thinking(Some("disabled")),
            Ok(Some(Thinking::Disabled))
        );
        for other in ["adaptive", "Enabled", " enabled", ""] {
            assert_eq!(
                parse_thinking(Some(other)),
                Err(format!(
                    "driver: thinking must be enabled or disabled, got \"{other}\""
                ))
            );
        }
        assert_eq!(Thinking::Enabled.as_str(), "enabled");
        assert_eq!(Thinking::Disabled.as_str(), "disabled");
    }

    #[test]
    fn a_declared_effort_passes_and_another_names_the_list() {
        let takes = ["low", "medium", "high"];
        assert_eq!(check_effort("driver-x", "m-1", "medium", &takes), Ok(()));
        assert_eq!(
            check_effort("driver-x", "m-1", "max", &takes),
            Err(
                "driver: effort max is not available on m-1; driver-x takes effort low, medium, \
                 high there"
                    .to_string()
            )
        );
    }

    #[test]
    fn any_effort_on_a_model_that_takes_none_says_remove_it() {
        assert_eq!(
            check_effort("driver-x", "m-1", "low", &[]),
            Err(
                "driver: effort low is not available on m-1, which takes no effort; remove \
                 inference.effort"
                    .to_string()
            )
        );
    }

    #[test]
    fn a_declared_thinking_value_passes_and_another_names_the_list() {
        let takes = [Thinking::Enabled];
        assert_eq!(
            check_thinking("driver-x", "m-1", Thinking::Enabled, &takes),
            Ok(())
        );
        assert_eq!(
            check_thinking("driver-x", "m-1", Thinking::Disabled, &takes),
            Err(
                "driver: thinking: disabled is not available on m-1; driver-x takes thinking \
                 enabled there"
                    .to_string()
            )
        );
        assert_eq!(
            check_thinking(
                "driver-x",
                "m-1",
                Thinking::Disabled,
                &[Thinking::Enabled, Thinking::Disabled]
            ),
            Ok(())
        );
    }

    #[test]
    fn any_thinking_on_a_model_that_takes_none_says_remove_it() {
        assert_eq!(
            check_thinking("driver-x", "m-1", Thinking::Enabled, &[]),
            Err(
                "driver: thinking: enabled is not available on m-1, which takes no thinking \
                 setting; remove inference.thinking"
                    .to_string()
            )
        );
    }
}
