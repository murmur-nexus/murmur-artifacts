//! Runs a task's calls in order through an [`Invoker`], stopping at the first that does not pass.

use serde_json::Value;

use crate::report::{CallStatus, Entry, Outcome, Report};
use crate::task::{as_reference, Reference, Task};

/// A tool's own status, as `murmur:tool/run` defines it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Passed,
    Failed,
    Error,
}

/// A tool's result: `murmur:tool/run`'s `tool-result` in plain Rust.
#[derive(Debug, Clone, PartialEq)]
pub struct CallOutcome {
    pub status: ToolStatus,
    pub summary: Option<String>,
    pub data: Option<String>,
    pub data_path: Option<String>,
    pub truncated: bool,
    pub metadata: Vec<(String, String)>,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub media_type: String,
    pub path: String,
}

/// Makes one tool call. An `Err` is the runtime refusing the call, such as a tool the manifest
/// does not declare.
pub trait Invoker {
    fn invoke(&mut self, tool: &str, data: Option<String>) -> Result<CallOutcome, String>;
}

/// Runs every call of `task` in order and returns the final report.
///
/// `write` receives the report before the first call, after every call made or marked
/// `invalid`, and once more when the outcome is decided.
pub fn run_calls(
    task: &Task,
    invoker: &mut impl Invoker,
    write: &mut impl FnMut(&Report),
) -> Report {
    let mut report = Report::new(task);
    write(&report);

    for (index, call) in task.calls.iter().enumerate() {
        let resolved = match &call.input {
            None => Ok(None),
            Some(input) => resolve(input, &earlier_data(&report.calls[..index], task)).map(Some),
        };
        let entry = &mut report.calls[index];
        match resolved {
            Err(reason) => {
                entry.status = CallStatus::Invalid;
                entry.error = Some(reason);
            }
            Ok(input) => {
                let data = input
                    .as_ref()
                    .map(|v| serde_json::to_string(v).expect("a JSON value always serializes"));
                entry.input = input;
                match invoker.invoke(&call.tool, data) {
                    Ok(outcome) => entry.record_outcome(outcome),
                    Err(refusal) => {
                        entry.status = CallStatus::Refused;
                        entry.error = Some(refusal);
                    }
                }
            }
        }
        write(&report);

        let entry = &report.calls[index];
        if entry.status != CallStatus::Passed {
            report.error = Some(format!(
                "call {index} ({}) {}: {}",
                entry.tool,
                entry.status.as_str(),
                entry.failure_detail()
            ));
            report.failed_call = Some(index);
            report.outcome = Outcome::Failed;
            write(&report);
            return report;
        }
    }

    report.outcome = Outcome::Passed;
    write(&report);
    report
}

/// The `(id, data)` of every earlier call, all of which passed.
fn earlier_data<'a>(earlier: &'a [Entry], task: &'a Task) -> Vec<(&'a str, Option<&'a str>)> {
    earlier
        .iter()
        .zip(&task.calls)
        .filter_map(|(entry, call)| Some((call.id.as_deref()?, entry.data.as_deref())))
        .collect()
}

/// `input` with every reference replaced by the value it points at.
fn resolve(input: &Value, earlier: &[(&str, Option<&str>)]) -> Result<Value, String> {
    match input {
        Value::Array(items) => items
            .iter()
            .map(|item| resolve(item, earlier))
            .collect::<Result<_, _>>()
            .map(Value::Array),
        Value::Object(fields) => {
            if let Some(reference) = as_reference(fields) {
                return lookup(&reference, earlier);
            }
            fields
                .iter()
                .map(|(key, item)| Ok((key.clone(), resolve(item, earlier)?)))
                .collect::<Result<_, String>>()
                .map(Value::Object)
        }
        other => Ok(other.clone()),
    }
}

fn lookup(reference: &Reference, earlier: &[(&str, Option<&str>)]) -> Result<Value, String> {
    let text = reference.text();
    // parse_task only lets a reference name an earlier call, and the run stops at the first
    // call that does not pass, so the target is always here.
    let data = earlier
        .iter()
        .find(|(id, _)| *id == reference.id)
        .map(|(_, data)| *data)
        .ok_or_else(|| {
            format!(
                "\"$ref\": \"{text}\": no earlier call has id '{}'",
                reference.id
            )
        })?;
    let Some(data) = data else {
        return Err(format!(
            "\"$ref\": \"{text}\": call '{}' returned no data",
            reference.id
        ));
    };
    let value: Value = serde_json::from_str(data).map_err(|e| {
        format!(
            "\"$ref\": \"{text}\": call '{}' returned data that is not JSON: {e}",
            reference.id
        )
    })?;
    value.pointer(&reference.pointer).cloned().ok_or_else(|| {
        format!(
            "\"$ref\": \"{text}\": pointer '{}' finds nothing in the data of call '{}'",
            reference.pointer, reference.id
        )
    })
}
