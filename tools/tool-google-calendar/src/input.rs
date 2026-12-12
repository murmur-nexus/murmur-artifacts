//! What the agent may ask for: which op, which calendar and event, which time range, a text
//! filter, and fewer results.
//!
//! The model's `input` arrives verbatim and unvalidated as `tool-input.data`, so every rule
//! in `input_schema` is enforced again here. Every other lever is the operator's, and naming
//! one is refused with a message saying where it lives, rather than ignored.
//!
//! This module does not know the current time: the `time_min` default and the rule that the
//! range ends after it starts are applied by `ops::run`, using [`parse_date_time`].

use serde_json::{Map, Value};

/// The calendar read when the agent names none.
pub const DEFAULT_CALENDAR_ID: &str = "primary";
/// The longest `calendar_id` accepted, in characters, after trimming.
pub const MAX_CALENDAR_ID_CHARS: usize = 512;
/// The longest `event_id` accepted, in characters, after trimming.
pub const MAX_EVENT_ID_CHARS: usize = 1024;
/// The longest `query` accepted, in characters, after trimming.
pub const MAX_QUERY_CHARS: usize = 400;

/// The ops, in the order messages list them.
const OPS: &str = "list_calendars, list_events, get_event";

/// Keys the operator sets in `config:`; naming one per call is refused.
const OPERATOR_KEYS: &[&str] = &[
    "max_output_bytes",
    "calendar_ids",
    "include_descriptions",
    "include_attendees",
    "config_version",
];

/// The shape every refusal of the input as a whole shows.
const EXAMPLE: &str = "{\"op\": \"list_events\", \"time_min\": \"2026-12-12T00:00:00Z\", \
                       \"time_max\": \"2026-12-19T00:00:00Z\"}";

/// A validated call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CalendarInput {
    /// The calendars the token sees.
    ListCalendars {
        /// The agent's `max_results`, before the operator's clamp. `None` when omitted.
        max_results: Option<u64>,
    },
    /// The single events of one calendar in a range, ordered by start time.
    ListEvents {
        /// Trimmed; [`DEFAULT_CALENDAR_ID`] when omitted.
        calendar_id: String,
        /// Trimmed, as the agent wrote it. `None` means now.
        time_min: Option<String>,
        /// Trimmed, as the agent wrote it. `None` means no end.
        time_max: Option<String>,
        /// Trimmed.
        query: Option<String>,
        /// The agent's `max_results`, before the operator's clamp.
        max_results: Option<u64>,
    },
    /// One event.
    GetEvent {
        /// Trimmed; [`DEFAULT_CALENDAR_ID`] when omitted.
        calendar_id: String,
        /// Trimmed.
        event_id: String,
    },
}

/// Parse the tool input. The `Err` string is the agent-facing `invalid_input` message.
///
/// Two shapes are accepted: a JSON object, and the same object JSON-encoded as a string,
/// which some hosts send. Any other string is refused: there is no bare-string call.
pub fn parse_input(data: &str) -> Result<CalendarInput, String> {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return Err(format!("no input; expected {EXAMPLE}"));
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| format!("input is not valid JSON: {e}; expected {EXAMPLE}"))?;
    let args = match parsed {
        Value::Object(map) => map,
        Value::String(inner) => match serde_json::from_str::<Value>(&inner) {
            Ok(Value::Object(map)) => map,
            _ => {
                return Err(format!(
                    "input must be a JSON object naming an op ({OPS}), not a bare string; \
                     expected {EXAMPLE}"
                ))
            }
        },
        other => {
            return Err(format!(
                "input must be a JSON object naming an op ({OPS}), got {}; expected {EXAMPLE}",
                json_type_name(&other)
            ))
        }
    };
    from_object(args)
}

fn from_object(mut args: Map<String, Value>) -> Result<CalendarInput, String> {
    if let Some(key) = args
        .keys()
        .find(|key| OPERATOR_KEYS.contains(&key.as_str()))
    {
        return Err(format!(
            "'{key}' is set by the operator in this tool's config: block, not per call"
        ));
    }
    let op = match args.remove("op") {
        None => {
            return Err(format!(
                "\"op\" is required: one of {OPS}; expected {EXAMPLE}"
            ))
        }
        Some(Value::String(op)) => op,
        Some(other) => {
            return Err(format!(
                "\"op\" must be a string, one of {OPS}; got {}",
                json_type_name(&other)
            ))
        }
    };
    let accepted: &[&str] = match op.as_str() {
        "list_calendars" => &["max_results"],
        "list_events" => &[
            "calendar_id",
            "time_min",
            "time_max",
            "query",
            "max_results",
        ],
        "get_event" => &["calendar_id", "event_id"],
        other => return Err(format!("\"op\" must be one of {OPS}, got \"{other}\"")),
    };
    if let Some(key) = args.keys().find(|key| !accepted.contains(&key.as_str())) {
        return Err(format!(
            "'{key}' is not accepted by {op}; {op} accepts op, {}",
            accepted.join(", ")
        ));
    }

    match op.as_str() {
        "list_calendars" => Ok(CalendarInput::ListCalendars {
            max_results: max_results(args.remove("max_results"))?,
        }),
        "list_events" => {
            let calendar_id = calendar_id(args.remove("calendar_id"))?;
            let time_min = time(args.remove("time_min"), "time_min")?;
            let time_max = time(args.remove("time_max"), "time_max")?;
            let query = match args.remove("query") {
                None => None,
                Some(value) => Some(text(
                    value,
                    "query",
                    MAX_QUERY_CHARS,
                    ControlCharacters::Allowed,
                )?),
            };
            Ok(CalendarInput::ListEvents {
                calendar_id,
                time_min,
                time_max,
                query,
                max_results: max_results(args.remove("max_results"))?,
            })
        }
        _ => {
            let calendar_id = calendar_id(args.remove("calendar_id"))?;
            let event_id = match args.remove("event_id") {
                None => return Err("\"event_id\" is required for get_event".to_string()),
                Some(value) => id(value, "event_id", MAX_EVENT_ID_CHARS)?,
            };
            Ok(CalendarInput::GetEvent {
                calendar_id,
                event_id,
            })
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlCharacters {
    Allowed,
    Refused,
}

/// A string field, trimmed, non-empty and at most `max_chars` characters.
fn text(
    value: Value,
    key: &str,
    max_chars: usize,
    control: ControlCharacters,
) -> Result<String, String> {
    let Value::String(raw) = value else {
        return Err(format!(
            "\"{key}\" must be a string, got {}",
            json_type_name(&value)
        ));
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("\"{key}\" must not be blank"));
    }
    let chars = trimmed.chars().count();
    if chars > max_chars {
        return Err(format!(
            "\"{key}\" is {chars} characters; at most {max_chars} are accepted"
        ));
    }
    if control == ControlCharacters::Refused && trimmed.chars().any(char::is_control) {
        return Err(format!("\"{key}\" must not contain a control character"));
    }
    Ok(trimmed.to_string())
}

fn calendar_id(value: Option<Value>) -> Result<String, String> {
    match value {
        None => Ok(DEFAULT_CALENDAR_ID.to_string()),
        Some(value) => id(value, "calendar_id", MAX_CALENDAR_ID_CHARS),
    }
}

/// An id that becomes one path segment of the request. `.` and `..` are refused: percent
/// encoding leaves them as they are, and as path segments they address a different resource.
fn id(value: Value, key: &str, max_chars: usize) -> Result<String, String> {
    let id = text(value, key, max_chars, ControlCharacters::Refused)?;
    if id == "." || id == ".." {
        return Err(format!("\"{key}\" must not be \"{id}\""));
    }
    Ok(id)
}

fn time(value: Option<Value>, key: &str) -> Result<Option<String>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Value::String(raw) = value else {
        return Err(format!(
            "\"{key}\" must be an RFC 3339 date-time string such as 2026-12-12T09:00:00Z, got {}",
            json_type_name(&value)
        ));
    };
    let trimmed = raw.trim();
    parse_date_time(trimmed).map_err(|why| format!("\"{key}\" {why}"))?;
    Ok(Some(trimmed.to_string()))
}

fn max_results(value: Option<Value>) -> Result<Option<u64>, String> {
    match value {
        None => Ok(None),
        Some(value) => match value.as_u64() {
            Some(n) if n >= 1 => Ok(Some(n)),
            _ => Err(format!(
                "\"max_results\" must be an integer of at least 1, got {value}"
            )),
        },
    }
}

/// An instant: seconds since the Unix epoch, UTC, and the nanoseconds past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Instant {
    pub seconds: i64,
    pub nanos: u32,
}

/// Parse an RFC 3339 date-time with a mandatory offset:
/// `YYYY-MM-DD` `T`/`t` `HH:MM:SS`, an optional `.` and 1 to 9 digits, then `Z`/`z` or
/// `±HH:MM`. The `Err` string completes a sentence that starts with the field's name.
pub fn parse_date_time(text: &str) -> Result<Instant, String> {
    let bytes = text.as_bytes();
    let refuse = || {
        format!(
            "must be an RFC 3339 date-time with an offset, such as 2026-12-12T09:00:00Z or \
             2026-12-12T09:00:00+01:00; got \"{text}\""
        )
    };
    let date = parse_date(bytes).ok_or_else(refuse)?;
    if bytes.len() == 10 {
        return Err(format!(
            "is a date alone; write a date-time with an offset, such as {text}T00:00:00Z"
        ));
    }
    if bytes.len() < 19 || !matches!(bytes[10], b'T' | b't') {
        return Err(refuse());
    }
    let hour = two_digits(bytes, 11).ok_or_else(refuse)?;
    let minute = two_digits(bytes, 14).ok_or_else(refuse)?;
    let second = two_digits(bytes, 17).ok_or_else(refuse)?;
    if bytes[13] != b':' || bytes[16] != b':' || hour > 23 || minute > 59 || second > 60 {
        return Err(refuse());
    }

    let mut at = 19;
    let mut nanos = 0u32;
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        let digits = bytes[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if !(1..=9).contains(&digits) {
            return Err(refuse());
        }
        for (place, digit) in bytes[at..at + digits].iter().enumerate() {
            nanos += u32::from(digit - b'0') * 10u32.pow(8 - place as u32);
        }
        at += digits;
    }

    let offset_seconds: i64 = match &bytes[at..] {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), rest @ ..] if rest.len() == 5 && rest[2] == b':' => {
            let offset_hour = two_digits(rest, 0).ok_or_else(refuse)?;
            let offset_minute = two_digits(rest, 3).ok_or_else(refuse)?;
            if offset_hour > 23 || offset_minute > 59 {
                return Err(refuse());
            }
            let magnitude = i64::from(offset_hour * 3600 + offset_minute * 60);
            if *sign == b'-' {
                -magnitude
            } else {
                magnitude
            }
        }
        [] => {
            return Err(format!(
                "has no offset; end it with Z for UTC or an offset such as +01:00, as in \
                 {text}Z"
            ))
        }
        _ => return Err(refuse()),
    };

    let (year, month, day) = date;
    let seconds = days_from_civil(year, month, day) * 86_400
        + i64::from(hour * 3600 + minute * 60 + second)
        - offset_seconds;
    Ok(Instant { seconds, nanos })
}

/// The `YYYY-MM-DD` at the start of `bytes`, with a month of 1 to 12 and a day that exists in
/// that month.
fn parse_date(bytes: &[u8]) -> Option<(i64, u32, u32)> {
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = i64::from(two_digits(bytes, 0)? * 100 + two_digits(bytes, 2)?);
    let month = two_digits(bytes, 5)?;
    let day = two_digits(bytes, 8)?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some((year, month, day))
}

fn two_digits(bytes: &[u8], at: usize) -> Option<u32> {
    match bytes.get(at..at + 2)? {
        [tens @ b'0'..=b'9', units @ b'0'..=b'9'] => {
            Some(u32::from(tens - b'0') * 10 + u32::from(units - b'0'))
        }
        _ => None,
    }
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since the Unix epoch of a proleptic Gregorian date, via Howard Hinnant's
/// `days_from_civil`.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year =
        (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_agree_with_known_epochs() {
        let at = |text: &str| parse_date_time(text).unwrap();
        assert_eq!(at("1970-01-01T00:00:00Z").seconds, 0);
        assert_eq!(at("2000-03-01T00:00:00Z").seconds, 951_868_800);
        assert_eq!(at("2026-12-12T12:00:00Z").seconds, 1_797_076_800);
        assert_eq!(
            at("2026-12-12T13:00:00+01:00"),
            at("2026-12-12T12:00:00Z"),
            "an offset is subtracted"
        );
        assert_eq!(at("2026-12-12t11:00:00-01:00"), at("2026-12-12T12:00:00z"));
        assert_eq!(at("2026-12-12T12:00:00.5Z").nanos, 500_000_000);
        assert_eq!(at("2026-12-12T12:00:00.000000001Z").nanos, 1);
        assert!(at("2024-02-29T00:00:00Z") > at("2024-02-28T23:59:59.999Z"));
    }

    #[test]
    fn malformed_date_times_are_refused() {
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-12-12T24:00:00Z",
            "2026-12-12T12:60:00Z",
            "2026-12-12T12:00:61Z",
            "2026-12-12T12:00:00.Z",
            "2026-12-12T12:00:00.1234567890Z",
            "2026-12-12T12:00:00+24:00",
            "2026-12-12T12:00:00+01:60",
            "2026-12-12T12:00:00+0100",
            "2026-12-12 12:00:00Z",
            "tomorrow",
        ] {
            assert!(parse_date_time(bad).is_err(), "{bad} must be refused");
        }
        assert!(parse_date_time("2026-12-12")
            .unwrap_err()
            .contains("2026-12-12T00:00:00Z"));
        assert!(parse_date_time("2026-12-12T09:00:00")
            .unwrap_err()
            .contains("has no offset"));
    }
}
