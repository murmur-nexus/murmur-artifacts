//! The one request a call sends: where, and with which headers.
//!
//! No function here sees a token. The URL is built from the gateway address the runtime
//! handed the tool plus the Calendar API v3 path; the only header asks for JSON; the runtime
//! attaches the credential header on the way out. Every request is a bodiless GET.

/// `maxResults` sent for the calendar list: one page of Google's maximum, so filtering by the
/// operator's `calendar_ids` does not starve the result.
pub const CALENDAR_LIST_PAGE: u32 = 250;

/// Percent-encode every byte of `text`'s UTF-8 form that is not ASCII alphanumeric or one of
/// `-._~`, as `%XX` in upper-case hex. Safe both as a path segment and as a query value.
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn base(gateway_endpoint: &str) -> String {
    format!("{}/calendar/v3", gateway_endpoint.trim_end_matches('/'))
}

/// `GET {gw}/calendar/v3/users/me/calendarList?maxResults=250`.
pub fn list_calendars_url(gateway_endpoint: &str) -> String {
    format!(
        "{}/users/me/calendarList?maxResults={CALENDAR_LIST_PAGE}",
        base(gateway_endpoint)
    )
}

/// `GET {gw}/calendar/v3/calendars/{calendar}/events?singleEvents=true&orderBy=startTime&
/// maxResults={n}&timeMin={t}[&timeMax={t}][&q={query}]`, in exactly that order.
/// `max_results` is the already-clamped count and `time_min` the already-defaulted start.
pub fn list_events_url(
    gateway_endpoint: &str,
    calendar_id: &str,
    max_results: u32,
    time_min: &str,
    time_max: Option<&str>,
    query: Option<&str>,
) -> String {
    let mut url = format!(
        "{}/calendars/{}/events?singleEvents=true&orderBy=startTime&maxResults={max_results}\
         &timeMin={}",
        base(gateway_endpoint),
        encode_component(calendar_id),
        encode_component(time_min)
    );
    if let Some(time_max) = time_max {
        url.push_str("&timeMax=");
        url.push_str(&encode_component(time_max));
    }
    if let Some(query) = query {
        url.push_str("&q=");
        url.push_str(&encode_component(query));
    }
    url
}

/// `GET {gw}/calendar/v3/calendars/{calendar}/events/{event}`.
pub fn get_event_url(gateway_endpoint: &str, calendar_id: &str, event_id: &str) -> String {
    format!(
        "{}/calendars/{}/events/{}",
        base(gateway_endpoint),
        encode_component(calendar_id),
        encode_component(event_id)
    )
}

/// Exactly the request headers: the accepted type.
pub fn headers() -> Vec<(String, String)> {
    vec![("accept".to_string(), "application/json".to_string())]
}
