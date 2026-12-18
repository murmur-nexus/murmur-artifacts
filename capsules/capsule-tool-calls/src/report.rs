//! The result file `out/result.txt`: the run's outcome and one entry per call.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::runner::{Attachment, CallOutcome, ToolStatus};
use crate::task::Task;

/// Where the run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Running,
    Passed,
    Failed,
}

/// What happened to one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallStatus {
    /// The tool's own status.
    Passed,
    Failed,
    Error,
    /// `invoke` returned `Err`; `error` holds its message.
    Refused,
    /// A reference in the input did not resolve; the tool was not invoked.
    Invalid,
    NotRun,
}

impl CallStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Error => "error",
            Self::Refused => "refused",
            Self::Invalid => "invalid",
            Self::NotRun => "not_run",
        }
    }
}

/// The whole result file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub outcome: Outcome,
    /// The index of the call that stopped the run.
    pub failed_call: Option<usize>,
    /// What failed, as `call <i> (<tool>) <status>: <detail>` or `task refused: <reason>`.
    pub error: Option<String>,
    pub calls: Vec<Entry>,
}

/// One call's line in the result file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub index: usize,
    pub id: Option<String>,
    pub tool: String,
    pub status: CallStatus,
    /// The input as sent, references resolved; `null` until the call is made, and for a call
    /// with no input.
    pub input: Option<Value>,
    pub summary: Option<String>,
    /// The tool's `data` string verbatim.
    pub data: Option<String>,
    pub data_path: Option<String>,
    pub truncated: bool,
    pub metadata: BTreeMap<String, String>,
    pub attachments: Vec<AttachmentEntry>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AttachmentEntry {
    pub media_type: String,
    pub path: String,
}

impl Report {
    /// The report written before the first call: `running`, every call `not_run`.
    pub fn new(task: &Task) -> Self {
        let calls = task
            .calls
            .iter()
            .enumerate()
            .map(|(index, call)| Entry {
                index,
                id: call.id.clone(),
                tool: call.tool.clone(),
                status: CallStatus::NotRun,
                input: None,
                summary: None,
                data: None,
                data_path: None,
                truncated: false,
                metadata: BTreeMap::new(),
                attachments: Vec::new(),
                error: None,
            })
            .collect();
        Self {
            outcome: Outcome::Running,
            failed_call: None,
            error: None,
            calls,
        }
    }

    /// The report of a task refused before any call.
    pub fn refused(reason: &str) -> Self {
        Self {
            outcome: Outcome::Failed,
            failed_call: None,
            error: Some(format!("task refused: {reason}")),
            calls: Vec::new(),
        }
    }

    /// The pretty-printed JSON written to `out/result.txt`, ending in a newline.
    pub fn to_json(&self) -> String {
        let mut text =
            serde_json::to_string_pretty(self).expect("a report always serializes to JSON");
        text.push('\n');
        text
    }

    /// The line the guest prints to stderr and panics with, when the run did not pass.
    pub fn failure_line(&self) -> Option<String> {
        match self.outcome {
            Outcome::Failed => Some(format!(
                "capsule-tool-calls: {}",
                self.error.as_deref().unwrap_or("failed")
            )),
            Outcome::Running | Outcome::Passed => None,
        }
    }
}

impl Entry {
    /// Records a tool's own result.
    pub(crate) fn record_outcome(&mut self, outcome: CallOutcome) {
        self.status = match outcome.status {
            ToolStatus::Passed => CallStatus::Passed,
            ToolStatus::Failed => CallStatus::Failed,
            ToolStatus::Error => CallStatus::Error,
        };
        self.summary = outcome.summary;
        self.data = outcome.data;
        self.data_path = outcome.data_path;
        self.truncated = outcome.truncated;
        let mut metadata = BTreeMap::new();
        for (key, value) in outcome.metadata {
            metadata.entry(key).or_insert(value);
        }
        self.metadata = metadata;
        self.attachments = outcome
            .attachments
            .into_iter()
            .map(|Attachment { media_type, path }| AttachmentEntry { media_type, path })
            .collect();
    }

    /// The detail named in the run's `error`: the refusal or invalid reference, else the tool's
    /// summary.
    pub(crate) fn failure_detail(&self) -> &str {
        self.error
            .as_deref()
            .or(self.summary.as_deref())
            .unwrap_or("(no summary)")
    }
}
