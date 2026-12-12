//! One call, end to end: validate the configuration, the input, the time range, the operator's
//! calendar allowlist and the gateway address, send one GET, and map the reply to a tool
//! result.
//!
//! Every check that can fail runs before the request, so a refused call sends nothing. There
//! is one request per call and no retry: the runtime's gateway already re-reads the
//! credential and resends once on a `401` when its value changed, and a `429` is reported
//! with its `Retry-After` for the agent to act on, not slept through. Nothing is ever written
//! to disk: a truncated result is not spilled, because the full response carries the
//! descriptions and attendees the operator may have left off.

use serde_json::{json, Map, Value};

use crate::config::{parse_config, Config};
use crate::input::{parse_date_time, parse_input, CalendarInput};
use crate::render::{self, Flags};
use crate::request;

/// Longest excerpt of Google's own error text carried into a failure message, in characters.
const UPSTREAM_TEXT_CHARS: usize = 300;

/// The `error_kind` values a failure carries.
pub mod kind {
    /// The agent's input is refused. Status `failed`.
    pub const INVALID_INPUT: &str = "invalid_input";
    /// The calendar is not in the operator's `calendar_ids`. Status `failed`.
    pub const CALENDAR_NOT_ALLOWED: &str = "calendar_not_allowed";
    /// Google has no such calendar or event for this token (HTTP 404 or 410). Status `failed`.
    pub const NOT_FOUND: &str = "not_found";
    pub const CONFIG_INVALID: &str = "config_invalid";
    pub const GATEWAY_MISSING: &str = "gateway_missing";
    pub const UPSTREAM_UNAUTHORIZED: &str = "upstream_unauthorized";
    pub const RATE_LIMITED: &str = "rate_limited";
    pub const UPSTREAM_REJECTED: &str = "upstream_rejected";
    pub const UPSTREAM_ERROR: &str = "upstream_error";
    pub const TRANSPORT_ERROR: &str = "transport_error";
    pub const RESPONSE_INVALID: &str = "response_invalid";
}

/// Sends the one GET. The wasm adapter implements it over `wasi:http`; host tests implement it
/// with a recording fake. The `Err` string is the transport's own text, passed on verbatim.
pub trait Transport {
    fn get(&mut self, url: &str, headers: &[(String, String)]) -> Result<HttpReply, String>;
}

/// What came back: the status, the `Retry-After` header verbatim, and the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpReply {
    pub status: u16,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

/// Mirrors the WIT `status` enum without depending on the generated bindings, so this
/// module stays host-testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpStatus {
    Passed,
    Failed,
    Error,
}

/// The tool result, field for field. `data_path` is always `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: OpStatus,
    pub summary: String,
    pub data: String,
    pub data_path: Option<String>,
    pub truncated: bool,
    pub metadata: Vec<(String, String)>,
}

/// Run one call.
///
/// `gateway_endpoint` is `MURMUR_GATEWAY_ENDPOINT` and `config_json` is
/// `MURMUR_ARTIFACT_CONFIG`, each `None` when the runtime did not set it. `now` is the current
/// instant in RFC 3339, the `time_min` of a `list_events` that names none.
pub fn run(
    gateway_endpoint: Option<&str>,
    config_json: Option<&str>,
    data: &str,
    now: &str,
    transport: &mut dyn Transport,
) -> Response {
    let config = match config_json {
        None => None,
        Some(text) => match parse_config(text) {
            Ok(config) => Some(config),
            Err(message) => return failure(kind::CONFIG_INVALID, message, Map::new()),
        },
    };
    let defaults_in_use = config.is_none();
    let config = config.unwrap_or_default();

    let input = match parse_input(data) {
        Ok(input) => input,
        Err(message) => return failure(kind::INVALID_INPUT, message, Map::new()),
    };

    let call = match plan(&config, input, now) {
        Ok(call) => call,
        Err(refusal) => return refusal,
    };

    let gateway_endpoint = match gateway_endpoint.map(str::trim) {
        Some(endpoint) if endpoint.starts_with("http://") || endpoint.starts_with("https://") => {
            endpoint
        }
        _ => return failure(kind::GATEWAY_MISSING, gateway_missing_message(), Map::new()),
    };

    let url = call.url(gateway_endpoint);
    let reply = match transport.get(&url, &request::headers()) {
        Ok(reply) => reply,
        Err(text) => {
            return failure(
                kind::TRANSPORT_ERROR,
                format!("the request to the credential gateway failed: {text}"),
                Map::new(),
            )
        }
    };
    if !(200..300).contains(&reply.status) {
        return upstream_failure(&call, &reply);
    }
    let body = match serde_json::from_slice::<Value>(&reply.body) {
        Ok(Value::Object(body)) => body,
        Ok(_) => {
            return failure(
                kind::RESPONSE_INVALID,
                "Google's response is not a JSON object",
                Map::new(),
            )
        }
        Err(e) => {
            return failure(
                kind::RESPONSE_INVALID,
                format!("Google's response is not JSON: {e}"),
                Map::new(),
            )
        }
    };
    let context = Context {
        config: &config,
        flags: Flags {
            include_descriptions: config.include_descriptions,
            include_attendees: config.include_attendees,
        },
        defaults_in_use,
    };
    match success(&context, &call, &body) {
        Ok(response) => response,
        Err(message) => failure(kind::RESPONSE_INVALID, message, Map::new()),
    }
}

/// A call that has passed every check: what to ask Google for.
enum Call {
    ListCalendars {
        requested: u64,
    },
    ListEvents {
        calendar_id: String,
        time_min: String,
        time_min_is_now: bool,
        time_max: Option<String>,
        query: Option<String>,
        requested: u64,
        max_results: u32,
    },
    GetEvent {
        calendar_id: String,
        event_id: String,
    },
}

impl Call {
    fn url(&self, gateway_endpoint: &str) -> String {
        match self {
            Call::ListCalendars { .. } => request::list_calendars_url(gateway_endpoint),
            Call::ListEvents {
                calendar_id,
                time_min,
                time_max,
                query,
                max_results,
                ..
            } => request::list_events_url(
                gateway_endpoint,
                calendar_id,
                *max_results,
                time_min,
                time_max.as_deref(),
                query.as_deref(),
            ),
            Call::GetEvent {
                calendar_id,
                event_id,
            } => request::get_event_url(gateway_endpoint, calendar_id, event_id),
        }
    }
}

/// Apply the `time_min` default, the range rule and the allowlist. The `Err` is the refusal.
fn plan(config: &Config, input: CalendarInput, now: &str) -> Result<Call, Response> {
    match input {
        CalendarInput::ListCalendars { max_results } => Ok(Call::ListCalendars {
            requested: max_results.unwrap_or(config.max_results.default.into()),
        }),
        CalendarInput::ListEvents {
            calendar_id,
            time_min,
            time_max,
            query,
            max_results,
        } => {
            let time_min_is_now = time_min.is_none();
            let time_min = time_min.unwrap_or_else(|| now.to_string());
            if let Some(time_max) = &time_max {
                let ordered = match (parse_date_time(&time_min), parse_date_time(time_max)) {
                    (Ok(start), Ok(end)) => end > start,
                    _ => true,
                };
                if !ordered {
                    return Err(failure(
                        kind::INVALID_INPUT,
                        "time_max must be after time_min (time_min defaults to now when omitted)",
                        Map::new(),
                    ));
                }
            }
            allowed(config, &calendar_id)?;
            let requested = max_results.unwrap_or(config.max_results.default.into());
            Ok(Call::ListEvents {
                calendar_id,
                time_min,
                time_min_is_now,
                time_max,
                query,
                requested,
                max_results: requested.min(config.max_results.max.into()) as u32,
            })
        }
        CalendarInput::GetEvent {
            calendar_id,
            event_id,
        } => {
            allowed(config, &calendar_id)?;
            Ok(Call::GetEvent {
                calendar_id,
                event_id,
            })
        }
    }
}

/// Refuse a calendar the operator's non-empty `calendar_ids` does not list exactly.
fn allowed(config: &Config, calendar_id: &str) -> Result<(), Response> {
    if config.calendar_ids.is_empty() || config.calendar_ids.iter().any(|id| id == calendar_id) {
        return Ok(());
    }
    let list = config.calendar_ids.join(", ");
    let message = if calendar_id == crate::input::DEFAULT_CALENDAR_ID {
        format!(
            "calendar_id defaults to primary, which the operator's calendar_ids does not list; \
             name one of the allowed calendars: {list}"
        )
    } else {
        format!(
            "calendar '{calendar_id}' is not in the operator's calendar_ids; the allowed \
             calendars are: {list}"
        )
    };
    let mut extra = Map::new();
    extra.insert("allowed".to_string(), json!(config.calendar_ids));
    Err(failure(kind::CALENDAR_NOT_ALLOWED, message, extra))
}

/// What rendering needs beside the response.
struct Context<'a> {
    config: &'a Config,
    flags: Flags,
    defaults_in_use: bool,
}

impl Context<'_> {
    /// The header's closing lines: the defaults line, when there is no `config:` block.
    fn defaults_line(&self, head: &mut String) {
        if self.defaults_in_use {
            head.push_str("\n[defaults in use — no config: block on this entry]");
        }
    }
}

/// `items` as an array: absent is empty, anything but an array is `response_invalid`.
fn items(body: &Map<String, Value>) -> Result<&[Value], String> {
    match body.get("items") {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err("Google's response has an items field that is not an array".to_string()),
    }
}

fn success(context: &Context, call: &Call, body: &Map<String, Value>) -> Result<Response, String> {
    let config = context.config;
    let budget = config.max_output_bytes;
    let (head, blocks, noun, summary, resource) = match call {
        Call::ListCalendars { requested } => {
            let primary_allowed = config
                .calendar_ids
                .iter()
                .any(|id| id == crate::input::DEFAULT_CALENDAR_ID);
            let calendars: Vec<_> = items(body)?
                .iter()
                .map(render::parse_calendar)
                .filter(|calendar| {
                    config.calendar_ids.is_empty()
                        || calendar
                            .id
                            .as_ref()
                            .is_some_and(|id| config.calendar_ids.contains(id))
                        || (primary_allowed && calendar.primary)
                })
                .collect();
            let total = calendars.len();
            let capped_at = u64::from(config.max_results.max);
            let shown = (total as u64).min(*requested).min(capped_at) as usize;
            let mut head = format!(
                "Google Calendar: {total} calendars, showing {shown} (requested {requested}, \
                 capped at {capped_at})"
            );
            if !config.calendar_ids.is_empty() {
                head.push_str("\n[filtered by the operator's calendar_ids]");
            }
            context.defaults_line(&mut head);
            let blocks: Vec<String> = calendars
                .iter()
                .take(shown)
                .enumerate()
                .map(|(index, calendar)| render::calendar_block(index + 1, calendar, context.flags))
                .collect();
            (
                head,
                blocks,
                "calendars",
                format!("{shown} calendars"),
                "google-calendar:calendars".to_string(),
            )
        }
        Call::ListEvents {
            calendar_id,
            time_min,
            time_min_is_now,
            time_max,
            query,
            requested,
            ..
        } => {
            let events: Vec<_> = items(body)?.iter().map(render::parse_event).collect();
            let count = events.len();
            let mut head = format!(
                "Google Calendar: {count} events in {calendar_id}, {time_min}{} to {}",
                if *time_min_is_now { " (now)" } else { "" },
                time_max.as_deref().unwrap_or("open end")
            );
            if let Some(query) = query {
                head.push_str(&format!(", matching \"{query}\""));
            }
            head.push_str(&format!(
                " (requested {requested}, capped at {})\n{}",
                config.max_results.max,
                context.flags.line()
            ));
            if body.get("nextPageToken").is_some() {
                head.push_str(
                    "\n[more events in this range than shown; narrow time_min and time_max to \
                     see the rest]",
                );
            }
            context.defaults_line(&mut head);
            let blocks: Vec<String> = events
                .iter()
                .enumerate()
                .map(|(index, event)| render::event_block(index + 1, event, context.flags))
                .collect();
            (
                head,
                blocks,
                "events",
                format!("{count} events in {calendar_id}"),
                format!("google-calendar:{calendar_id}"),
            )
        }
        Call::GetEvent {
            calendar_id,
            event_id,
        } => {
            if !body.get("id").is_some_and(Value::is_string) {
                return Err("Google's event has no string id".to_string());
            }
            let event = render::parse_event(&Value::Object(body.clone()));
            let mut head = format!(
                "Google Calendar event {event_id} in {calendar_id}\n{}",
                context.flags.line()
            );
            context.defaults_line(&mut head);
            (
                head,
                vec![render::event_block(1, &event, context.flags)],
                "events",
                format!("event {event_id} in {calendar_id}"),
                format!("google-calendar:{calendar_id}/{event_id}"),
            )
        }
    };
    let rendered = render::render(&head, &blocks, noun, budget);
    Ok(Response {
        status: OpStatus::Passed,
        summary,
        data: rendered.text,
        data_path: None,
        truncated: rendered.truncated,
        metadata: vec![
            ("state_effect".to_string(), "read".to_string()),
            ("resource_id".to_string(), resource),
        ],
    })
}

/// Google's error envelope, as far as this tool reads it.
struct GoogleError {
    /// `error.message`, else the raw body, cut to [`UPSTREAM_TEXT_CHARS`] characters.
    text: String,
    /// The first `error.errors[].reason`.
    reason: Option<String>,
    /// Every `error.details[].reason`.
    detail_reasons: Vec<String>,
}

fn google_error(body: &[u8]) -> GoogleError {
    let parsed: Option<Value> = serde_json::from_slice(body).ok();
    let error = parsed.as_ref().and_then(|value| value.get("error"));
    let text = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map_or_else(
            || String::from_utf8_lossy(body).into_owned(),
            str::to_string,
        );
    let reasons = |key: &str| -> Vec<String> {
        error
            .and_then(|error| error.get(key))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("reason").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    GoogleError {
        text: match text.char_indices().nth(UPSTREAM_TEXT_CHARS) {
            None => text,
            Some((end, _)) => format!("{}…", &text[..end]),
        },
        reason: reasons("errors").into_iter().next(),
        detail_reasons: reasons("details"),
    }
}

fn upstream_failure(call: &Call, reply: &HttpReply) -> Response {
    let status = reply.status;
    let error = google_error(&reply.body);
    let text = &error.text;
    // Where the message goes on after Google's text, its own closing full stop is dropped.
    let sentence = text.trim_end_matches('.');
    let mut extra = Map::new();
    extra.insert("http_status".to_string(), json!(status));
    if let Some(reason) = &error.reason {
        extra.insert("reason".to_string(), json!(reason));
    }
    let reason = error.reason.as_deref().unwrap_or_default();
    let credential = crate::SUGGESTED_CREDENTIAL;
    let (error_kind, message) = match status {
        401 => (
            kind::UPSTREAM_UNAUTHORIZED,
            format!(
                "Google refused the access token (HTTP 401): {sentence}. The token has probably \
                 expired: Google access tokens last about an hour and this tool never refreshes \
                 one. The controller must supply a fresh one with mur control secret \
                 {credential} (the name this entry's gateway.api_key references); the runtime \
                 already re-read the secret and resent once if its value had changed."
            ),
        ),
        403 if reason == "insufficientPermissions"
            || error
                .detail_reasons
                .iter()
                .any(|r| r == "ACCESS_TOKEN_SCOPE_INSUFFICIENT") =>
        {
            (
                kind::UPSTREAM_UNAUTHORIZED,
                format!(
                    "Google refused the access token (HTTP 403): {sentence}. The token lacks the \
                     scope {}; the controller must sign the user in again with that scope and \
                     supply the new token with mur control secret {credential}.",
                    crate::REQUIRED_SCOPE
                ),
            )
        }
        403 if matches!(
            reason,
            "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded" | "dailyLimitExceeded"
        ) =>
        {
            (
                kind::RATE_LIMITED,
                format!("Google rate-limited the request (HTTP 403, {reason}): {text}"),
            )
        }
        403 => (
            kind::UPSTREAM_REJECTED,
            format!("Google refused access (HTTP 403): {text}"),
        ),
        404 | 410 => (
            kind::NOT_FOUND,
            match call {
                Call::GetEvent {
                    calendar_id,
                    event_id,
                } => format!(
                    "Google has no event '{event_id}' in calendar '{calendar_id}' that this \
                     token can see (HTTP {status}): {text}"
                ),
                Call::ListEvents { calendar_id, .. } => format!(
                    "Google has no calendar '{calendar_id}' that this token can see (HTTP \
                     {status}): {text}"
                ),
                Call::ListCalendars { .. } => {
                    format!("Google found no calendar list for this token (HTTP {status}): {text}")
                }
            },
        ),
        429 => {
            if let Some(retry_after) = &reply.retry_after {
                extra.insert("retry_after".to_string(), json!(retry_after));
            }
            let wait = reply
                .retry_after
                .as_deref()
                .map(|retry_after| format!("; Retry-After: {retry_after}"))
                .unwrap_or_default();
            (
                kind::RATE_LIMITED,
                format!("Google rate-limited the request (HTTP 429){wait}: {text}"),
            )
        }
        400 => (
            kind::UPSTREAM_REJECTED,
            format!("Google rejected the request (HTTP 400): {text}"),
        ),
        _ => (
            kind::UPSTREAM_ERROR,
            format!("Google answered HTTP {status}: {text}"),
        ),
    };
    failure(error_kind, message, extra)
}

fn gateway_missing_message() -> String {
    format!(
        "this tool's entry binds no credential gateway, so there is nowhere to send the \
         request; add gateway: {{endpoint: {}, api_key: {}}} to the tool-google-calendar entry, \
         list {} under the capsule's control.secrets, and have the controller supply the token \
         with mur control secret {}",
        crate::SUGGESTED_ENDPOINT,
        crate::SUGGESTED_KEY_REFERENCE,
        crate::SUGGESTED_CREDENTIAL,
        crate::SUGGESTED_CREDENTIAL
    )
}

/// A failure: `data` is `{"ok":false,"error_kind":…,"message":…}` plus the kind's extra
/// fields, `summary` is the message, and nothing is written.
fn failure(error_kind: &str, message: impl Into<String>, extra: Map<String, Value>) -> Response {
    let message = message.into();
    let mut data = Map::new();
    data.insert("ok".to_string(), json!(false));
    data.insert("error_kind".to_string(), json!(error_kind));
    data.insert("message".to_string(), json!(message));
    data.extend(extra);
    let status = if matches!(
        error_kind,
        kind::INVALID_INPUT | kind::CALENDAR_NOT_ALLOWED | kind::NOT_FOUND
    ) {
        OpStatus::Failed
    } else {
        OpStatus::Error
    };
    Response {
        status,
        summary: message,
        data: Value::Object(data).to_string(),
        data_path: None,
        truncated: false,
        metadata: Vec::new(),
    }
}
