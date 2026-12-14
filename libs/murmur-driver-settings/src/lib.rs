//! How a driver reads `inference.effort`, `inference.thinking` and the keys of
//! `inference.driver.config` it does not take, with the refusal texts.
//!
//! A process driver calls [`refuse_unread_keys`] on its config object and [`check`] on its launch
//! request, so the drivers refuse a moved key, an unknown key or an undeclared value in the same
//! words. murmur checks each written value against the lists the driver's `murmur.yaml` declares;
//! the driver checks the same lists again, because a stale `mur` reaches it too.
//!
//! Every refusal is an `Err(String)` starting `driver: `, which the driver returns before it
//! plans anything.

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
