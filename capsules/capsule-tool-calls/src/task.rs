//! The task: a list of tool calls read from `murmur-runtime/task.md`, checked whole before any
//! call runs.

use serde_json::{Map, Value};

/// At most this many calls in one task.
pub const MAX_CALLS: usize = 256;

/// At most this many characters in a call `id`.
const MAX_ID_LEN: usize = 64;

/// A parsed task. Every reference in it names an earlier call and a well-formed pointer.
#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub calls: Vec<Call>,
}

/// One entry of `calls`.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The bare tool name, passed to `invoke` as written.
    pub tool: String,
    /// The input before references are resolved; `None` calls the tool with no data.
    pub input: Option<Value>,
    pub id: Option<String>,
}

/// A `{"$ref": "<id>#<pointer>"}` value, split at its first `#`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub id: String,
    /// Empty for the whole value, else an RFC 6901 pointer starting with `/`.
    pub pointer: String,
}

impl Reference {
    /// The reference as written in the task.
    pub fn text(&self) -> String {
        format!("{}#{}", self.id, self.pointer)
    }
}

/// The reference `value` holds, when it is an object whose only key is `$ref` with a string
/// value. [`parse_task`] has already refused every other use of `$ref`.
pub(crate) fn as_reference(value: &Map<String, Value>) -> Option<Reference> {
    if value.len() != 1 {
        return None;
    }
    let text = value.get("$ref")?.as_str()?;
    let (id, pointer) = text.split_once('#')?;
    Some(Reference {
        id: id.to_string(),
        pointer: pointer.to_string(),
    })
}

/// Parses and checks a task. An `Err` names the first fault found; no call may run then.
pub fn parse_task(text: &str) -> Result<Task, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("the task is not JSON: {e}"))?;
    let Value::Object(top) = value else {
        return Err("the task must be a JSON object {\"calls\": [...]}".to_string());
    };
    if let Some(key) = top.keys().find(|k| k.as_str() != "calls") {
        return Err(format!(
            "unknown top-level key '{key}'; the task holds only \"calls\""
        ));
    }
    let Some(calls) = top.get("calls") else {
        return Err("the task has no \"calls\" list".to_string());
    };
    let Value::Array(entries) = calls else {
        return Err("\"calls\" must be a list".to_string());
    };
    if entries.is_empty() {
        return Err("\"calls\" is empty; give at least one call".to_string());
    }
    if entries.len() > MAX_CALLS {
        return Err(format!(
            "\"calls\" holds {} entries; at most {MAX_CALLS} are allowed",
            entries.len()
        ));
    }

    let mut parsed: Vec<Call> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let call = parse_call(index, entry, &parsed)?;
        parsed.push(call);
    }
    Ok(Task { calls: parsed })
}

fn parse_call(index: usize, entry: &Value, earlier: &[Call]) -> Result<Call, String> {
    let Value::Object(fields) = entry else {
        return Err(format!("call {index} is not an object"));
    };
    if let Some(key) = fields
        .keys()
        .find(|k| !matches!(k.as_str(), "tool" | "input" | "id"))
    {
        return Err(format!(
            "call {index} has unknown key '{key}'; a call holds only \"tool\", \"input\" and \"id\""
        ));
    }
    let tool = match fields.get("tool") {
        Some(Value::String(tool)) if !tool.is_empty() => tool.clone(),
        Some(Value::String(_)) => return Err(format!("call {index} has an empty \"tool\"")),
        Some(_) => return Err(format!("call {index} has a \"tool\" that is not a string")),
        None => return Err(format!("call {index} has no \"tool\"")),
    };
    let id = match fields.get("id") {
        None => None,
        Some(Value::String(id)) => {
            if !valid_id(id) {
                return Err(format!(
                    "call {index} has id '{id}'; an id matches ^[a-z0-9][a-z0-9_-]{{0,63}}$"
                ));
            }
            if earlier.iter().any(|c| c.id.as_deref() == Some(id)) {
                return Err(format!("call {index} repeats id '{id}'; ids are unique"));
            }
            Some(id.clone())
        }
        Some(_) => return Err(format!("call {index} has an \"id\" that is not a string")),
    };
    let input = fields.get("input").cloned();
    if let Some(input) = &input {
        check_references(index, input, earlier)?;
    }
    Ok(Call { tool, input, id })
}

fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    let first_ok = matches!(bytes.first(), Some(b'a'..=b'z' | b'0'..=b'9'));
    first_ok
        && bytes.len() <= MAX_ID_LEN
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

/// Refuses every `$ref` in `value` that could not be resolved however the earlier calls end.
fn check_references(index: usize, value: &Value, earlier: &[Call]) -> Result<(), String> {
    match value {
        Value::Array(items) => items
            .iter()
            .try_for_each(|item| check_references(index, item, earlier)),
        Value::Object(fields) => {
            let Some(target) = fields.get("$ref") else {
                return fields
                    .values()
                    .try_for_each(|item| check_references(index, item, earlier));
            };
            if fields.len() != 1 {
                return Err(format!(
                    "call {index} has \"$ref\" beside other keys; a reference is an object whose only key is \"$ref\""
                ));
            }
            let Value::String(text) = target else {
                return Err(format!(
                    "call {index} has a \"$ref\" that is not a string; write \"<id>#<json-pointer>\""
                ));
            };
            let Some((id, pointer)) = text.split_once('#') else {
                return Err(format!(
                    "call {index} has \"$ref\": \"{text}\" with no '#'; write \"<id>#<json-pointer>\""
                ));
            };
            if !pointer.is_empty() && !pointer.starts_with('/') {
                return Err(format!(
                    "call {index} has \"$ref\": \"{text}\" whose pointer does not start with '/'"
                ));
            }
            if !earlier.iter().any(|c| c.id.as_deref() == Some(id)) {
                return Err(format!(
                    "call {index} has \"$ref\": \"{text}\", but no earlier call has id '{id}'"
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}
