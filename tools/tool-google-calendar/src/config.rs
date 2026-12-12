//! The operator-written configuration that decides how much of a calendar reaches the model.
//!
//! It lives in the `config:` block on this artifact's entry in the operator's capsule
//! manifest, where the agent cannot reach it. The runtime delivers the block as compact
//! JSON; what arrives here is that JSON. An entry with no block gets [`Config::default`];
//! an entry with an empty block is refused, because `config_version` is then missing.
//!
//! Loading is fail-closed and every refusal names the key it is about, so the block is
//! walked key by key rather than deserialised in one step. Unknown top-level keys are
//! tolerated so the operator can annotate the block — except credential-shaped ones, since
//! the token belongs on the entry's `gateway:` and in `control.secrets`, and a token written
//! here would sit in plaintext in the manifest while doing nothing.

use serde_json::Value;

/// The only `config_version` this build understands.
pub const SUPPORTED_CONFIG_VERSION: u64 = 1;

/// `max_results.default` when the key is absent.
pub const DEFAULT_MAX_RESULTS_DEFAULT: u32 = 10;
/// `max_results.max` when the key is absent.
pub const DEFAULT_MAX_RESULTS_MAX: u32 = 25;
/// Google's own ceiling on `maxResults` for the calendar list; the events list accepts more,
/// but one page of 250 events is already far past any render budget.
pub const MAX_RESULTS_LIMIT: u32 = 250;
/// `max_output_bytes` when the key is absent.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 16384;
/// The smallest render budget: room for the header and one cut block.
pub const MIN_OUTPUT_BYTES: usize = 2048;
/// The largest render budget.
pub const MAX_OUTPUT_BYTES_LIMIT: usize = 65536;
/// The most calendars `calendar_ids` may list.
pub const MAX_CALENDAR_IDS: usize = 100;

/// Fragments that make a top-level key credential-shaped, matched against its lowercase
/// form. `authoriz` is a stem, so `authorize` is caught too.
const CREDENTIAL_FRAGMENTS: &[&str] = &[
    "key",
    "token",
    "secret",
    "password",
    "authoriz",
    "bearer",
    "credential",
];

/// Bounds on the result count. `default` applies when the agent omits `max_results`; `max`
/// is the ceiling the agent's value is clamped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaxResultsCaps {
    pub default: u32,
    pub max: u32,
}

impl Default for MaxResultsCaps {
    fn default() -> Self {
        Self {
            default: DEFAULT_MAX_RESULTS_DEFAULT,
            max: DEFAULT_MAX_RESULTS_MAX,
        }
    }
}

/// A loaded, validated configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub config_version: u64,
    pub max_results: MaxResultsCaps,
    pub max_output_bytes: usize,
    /// The calendars `list_events` and `get_event` may read, each trimmed. Empty: any calendar
    /// the token sees.
    pub calendar_ids: Vec<String>,
    /// Whether event and calendar descriptions are rendered.
    pub include_descriptions: bool,
    /// Whether an event's organizer and attendees are rendered.
    pub include_attendees: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: SUPPORTED_CONFIG_VERSION,
            max_results: MaxResultsCaps::default(),
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            calendar_ids: Vec::new(),
            include_descriptions: false,
            include_attendees: false,
        }
    }
}

/// Parse and validate the operator config. The `Err` string is the operator-facing
/// message; the caller turns it into a `config_invalid` result.
///
/// The runtime validates the delivered block's shape and not its meaning, so every check
/// below is this artifact's own. The JSON-parse and not-a-mapping arms are unreachable
/// through the runtime, which only ever delivers a JSON object, and are kept because they
/// are reachable from a host caller.
pub fn parse_config(text: &str) -> Result<Config, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| format!("the `config:` block is not valid configuration JSON: {e}"))?;
    let Value::Object(raw) = value else {
        return Err("the `config:` block must be a mapping".to_string());
    };

    // First, so a token in the block is refused whatever else is wrong with it.
    if let Some(key) = raw.keys().find(|key| is_credential_shaped(key)) {
        return Err(format!(
            "config: must not carry a credential ('{key}'); the Google access token is bound on \
             this entry as gateway.api_key: {}, listed under control.secrets and supplied by a \
             controller with mur control secret {} — this tool never reads it",
            crate::SUGGESTED_KEY_REFERENCE,
            crate::SUGGESTED_CREDENTIAL
        ));
    }

    match raw.get("config_version").map(Value::as_u64) {
        Some(Some(SUPPORTED_CONFIG_VERSION)) => {}
        Some(_) => {
            return Err(format!(
                "config_version must be {SUPPORTED_CONFIG_VERSION}, got {}",
                raw["config_version"]
            ))
        }
        None => {
            return Err(format!(
                "config_version is required and must be {SUPPORTED_CONFIG_VERSION}"
            ))
        }
    }

    let mut config = Config::default();
    if let Some(value) = raw.get("max_results") {
        config.max_results = max_results(value)?;
    }
    if let Some(value) = raw.get("max_output_bytes") {
        config.max_output_bytes = integer_in(
            "max_output_bytes",
            value,
            MIN_OUTPUT_BYTES as u64,
            MAX_OUTPUT_BYTES_LIMIT as u64,
        )? as usize;
    }
    if let Some(value) = raw.get("calendar_ids") {
        config.calendar_ids = calendar_ids(value)?;
    }
    if let Some(value) = raw.get("include_descriptions") {
        config.include_descriptions = boolean("include_descriptions", value)?;
    }
    if let Some(value) = raw.get("include_attendees") {
        config.include_attendees = boolean("include_attendees", value)?;
    }
    Ok(config)
}

fn is_credential_shaped(key: &str) -> bool {
    let lower = key.to_lowercase();
    CREDENTIAL_FRAGMENTS
        .iter()
        .any(|fragment| lower.contains(fragment))
}

fn integer_in(key: &str, value: &Value, min: u64, max: u64) -> Result<u64, String> {
    value
        .as_u64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("{key} must be an integer from {min} to {max}, got {value}"))
}

fn boolean(key: &str, value: &Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{key} must be true or false, got {value}"))
}

fn max_results(value: &Value) -> Result<MaxResultsCaps, String> {
    let Value::Object(map) = value else {
        return Err(format!(
            "max_results must be a mapping with default and max, got {value}"
        ));
    };
    if let Some(unknown) = map
        .keys()
        .find(|key| !matches!(key.as_str(), "default" | "max"))
    {
        return Err(format!(
            "max_results.{unknown} is not a recognised key; max_results takes default and max"
        ));
    }
    let limit = u64::from(MAX_RESULTS_LIMIT);
    let mut caps = MaxResultsCaps::default();
    if let Some(value) = map.get("default") {
        caps.default = integer_in("max_results.default", value, 1, limit)? as u32;
    }
    if let Some(value) = map.get("max") {
        caps.max = integer_in("max_results.max", value, 1, limit)? as u32;
    }
    if caps.default > caps.max {
        return Err(format!(
            "max_results.default ({}) must not exceed max_results.max ({})",
            caps.default, caps.max
        ));
    }
    Ok(caps)
}

fn calendar_ids(value: &Value) -> Result<Vec<String>, String> {
    let Value::Array(items) = value else {
        return Err(format!(
            "calendar_ids must be a list of calendar ids, got {value}"
        ));
    };
    if items.len() > MAX_CALENDAR_IDS {
        return Err(format!(
            "calendar_ids lists {} calendars; at most {MAX_CALENDAR_IDS} are allowed",
            items.len()
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| match item.as_str().map(str::trim) {
            Some(id) if !id.is_empty() && !id.chars().any(char::is_control) => Ok(id.to_string()),
            _ => Err(format!(
                "calendar_ids[{index}] must be a non-empty calendar id with no control \
                 character, got {item}"
            )),
        })
        .collect()
}
