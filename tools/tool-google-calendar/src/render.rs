//! Calendar API responses, parsed and rendered as the plain text the model reads.
//!
//! The runtime puts no size cap on a WASM tool's result, so the budget here is the only one:
//! the rendered text, trailer included, is at most the operator's `max_output_bytes`.
//! Every string Google returned — titles, locations, descriptions, attendee names — is
//! written byte for byte apart from that cut. Nothing is sanitised, escaped or stripped: other
//! people write those strings, and the runtime's untrusted-content fence around the whole
//! result is what protects the model; a second, partial filter here would only suggest
//! otherwise. What the operator left off — descriptions, organizer and attendees — is not
//! rendered at all.

use serde_json::Value;

/// The ellipsis a cut ends with.
const ELLIPSIS: &str = "…";

/// Which optional fields the operator turned on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flags {
    pub include_descriptions: bool,
    pub include_attendees: bool,
}

impl Flags {
    /// `descriptions: <on|off>, attendees: <on|off>`.
    pub fn line(self) -> String {
        let state = |on: bool| if on { "on" } else { "off" };
        format!(
            "descriptions: {}, attendees: {}",
            state(self.include_descriptions),
            state(self.include_attendees)
        )
    }
}

/// One side of an event's span: `dateTime`, else `date`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct When {
    pub value: String,
    /// Whether `value` is a `date`, the form an all-day event uses.
    pub all_day: bool,
}

/// A person on an event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Person {
    pub display_name: Option<String>,
    pub email: Option<String>,
}

/// An attendee: a person, their answer, and their role.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attendee {
    pub person: Person,
    pub response_status: Option<String>,
    pub organizer: bool,
    pub optional: bool,
}

/// The parts of an event this tool renders.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Event {
    pub id: Option<String>,
    pub summary: Option<String>,
    pub start: Option<When>,
    pub end: Option<When>,
    pub location: Option<String>,
    pub status: Option<String>,
    pub description: Option<String>,
    pub organizer: Option<Person>,
    pub attendees: Vec<Attendee>,
}

/// The parts of a calendar-list entry this tool renders.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CalendarEntry {
    pub id: Option<String>,
    pub summary: Option<String>,
    pub access_role: Option<String>,
    pub time_zone: Option<String>,
    pub primary: bool,
    pub description: Option<String>,
}

fn string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn when(value: Option<&Value>) -> Option<When> {
    let value = value?;
    if let Some(date_time) = string(value, "dateTime") {
        return Some(When {
            value: date_time,
            all_day: false,
        });
    }
    string(value, "date").map(|date| When {
        value: date,
        all_day: true,
    })
}

fn person(value: &Value) -> Person {
    Person {
        display_name: string(value, "displayName"),
        email: string(value, "email"),
    }
}

/// An event resource, field by field; a missing or mistyped field is simply absent.
pub fn parse_event(value: &Value) -> Event {
    Event {
        id: string(value, "id"),
        summary: string(value, "summary"),
        start: when(value.get("start")),
        end: when(value.get("end")),
        location: string(value, "location"),
        status: string(value, "status"),
        description: string(value, "description"),
        organizer: value.get("organizer").map(person),
        attendees: value
            .get("attendees")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| Attendee {
                        person: person(item),
                        response_status: string(item, "responseStatus"),
                        organizer: flag(item, "organizer"),
                        optional: flag(item, "optional"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// A calendar-list entry, field by field.
pub fn parse_calendar(value: &Value) -> CalendarEntry {
    CalendarEntry {
        id: string(value, "id"),
        summary: string(value, "summary"),
        access_role: string(value, "accessRole"),
        time_zone: string(value, "timeZone"),
        primary: flag(value, "primary"),
        description: string(value, "description"),
    }
}

fn title(summary: Option<&str>) -> &str {
    summary.filter(|s| !s.is_empty()).unwrap_or("(no title)")
}

fn person_text(person: &Person) -> String {
    [person.display_name.as_deref(), person.email.as_deref()]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// One event as a block, numbered from `number`, with no leading separator.
pub fn event_block(number: usize, event: &Event, flags: Flags) -> String {
    let side = |when: &Option<When>| {
        when.as_ref()
            .map_or("(not given)", |when| when.value.as_str())
            .to_string()
    };
    let all_day = if event.start.as_ref().is_some_and(|start| start.all_day) {
        " (all day)"
    } else {
        ""
    };
    let mut block = format!(
        "[{number}] {}\nwhen: {} → {}{all_day}",
        title(event.summary.as_deref()),
        side(&event.start),
        side(&event.end)
    );
    if let Some(location) = event.location.as_deref().filter(|l| !l.is_empty()) {
        block.push_str(&format!("\nwhere: {location}"));
    }
    if let Some(status) = event.status.as_deref().filter(|s| *s != "confirmed") {
        block.push_str(&format!("\nstatus: {status}"));
    }
    if let Some(id) = &event.id {
        block.push_str(&format!("\nid: {id}"));
    }
    if flags.include_attendees {
        if let Some(organizer) = &event.organizer {
            let text = person_text(organizer);
            if !text.is_empty() {
                block.push_str(&format!("\norganizer: {text}"));
            }
        }
        if !event.attendees.is_empty() {
            block.push_str("\nattendees:");
            for attendee in &event.attendees {
                block.push_str("\n  - ");
                block.push_str(&person_text(&attendee.person));
                if let Some(response) = &attendee.response_status {
                    block.push_str(&format!(" ({response})"));
                }
                if attendee.organizer {
                    block.push_str(", organizer");
                }
                if attendee.optional {
                    block.push_str(", optional");
                }
            }
        }
    }
    if flags.include_descriptions {
        if let Some(description) = event.description.as_deref().filter(|d| !d.is_empty()) {
            block.push_str(&format!("\ndescription:\n{description}"));
        }
    }
    block
}

/// One calendar as a block, numbered from `number`, with no leading separator.
pub fn calendar_block(number: usize, calendar: &CalendarEntry, flags: Flags) -> String {
    let mut block = format!("[{number}] {}", title(calendar.summary.as_deref()));
    if let Some(id) = &calendar.id {
        block.push_str(&format!("\nid: {id}"));
    }
    if let Some(access) = &calendar.access_role {
        block.push_str(&format!("\naccess: {access}"));
    }
    if let Some(time_zone) = &calendar.time_zone {
        block.push_str(&format!("\ntime zone: {time_zone}"));
    }
    if calendar.primary {
        block.push_str("\nprimary");
    }
    if flags.include_descriptions {
        if let Some(description) = calendar.description.as_deref().filter(|d| !d.is_empty()) {
            block.push_str(&format!("\ndescription:\n{description}"));
        }
    }
    block
}

/// The rendered text and how much of it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub text: String,
    /// Blocks rendered, whole or cut.
    pub shown: usize,
    /// Whether anything was omitted or cut.
    pub truncated: bool,
}

/// Render `head` and `blocks` within `budget` bytes. `noun` names what a block is, plural
/// (`events`, `calendars`), for the trailer.
///
/// When everything fits, the text is `head` and every block, each after a blank line, and
/// `truncated` is false. Otherwise whole blocks are appended in order while they fit inside
/// the budget less room for the trailer; if not even the first fits, it is cut, so at least
/// one block appears; and `\n\n[truncated: <k> of <total> <noun> shown within <budget>
/// bytes]` ends the text, which, trailer included, is at most `budget` bytes.
pub fn render(head: &str, blocks: &[String], noun: &str, budget: usize) -> Rendered {
    let total = blocks.len();
    let mut full = head.to_string();
    for block in blocks {
        full.push_str("\n\n");
        full.push_str(block);
    }
    if full.len() <= budget {
        return Rendered {
            text: full,
            shown: total,
            truncated: false,
        };
    }

    // `shown` never exceeds `total`, so the trailer for `total` is the longest it can be.
    let reserve = 2 + trailer(total, total, noun, budget).len();
    let available = budget.saturating_sub(reserve);

    let mut text = head.to_string();
    let mut shown = 0;
    for block in blocks {
        if text.len() + 2 + block.len() > available {
            break;
        }
        text.push_str("\n\n");
        text.push_str(block);
        shown += 1;
    }
    if shown == 0 && total > 0 {
        let room = available.saturating_sub(text.len());
        let first = cut(&format!("\n\n{}", blocks[0]), room);
        // A header that already fills the budget leaves no room at all, and the trailer must
        // not then claim a block was shown.
        if !first.is_empty() {
            text.push_str(&first);
            shown = 1;
        }
    }
    // Only a pathological header can still be over; cut it rather than the bound.
    if text.len() > available {
        text = cut(&text, available);
    }
    text.push_str("\n\n");
    text.push_str(&trailer(shown, total, noun, budget));
    Rendered {
        text,
        shown,
        truncated: true,
    }
}

fn trailer(shown: usize, total: usize, noun: &str, budget: usize) -> String {
    format!("[truncated: {shown} of {total} {noun} shown within {budget} bytes]")
}

/// `text` cut to at most `max` bytes at a UTF-8 character boundary, ending in `…` when cut.
pub fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let Some(keep) = max.checked_sub(ELLIPSIS.len()) else {
        return String::new();
    };
    let mut end = keep;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ELLIPSIS}", &text[..end])
}
