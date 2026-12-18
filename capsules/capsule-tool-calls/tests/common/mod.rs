//! A scripted [`Invoker`] that answers each call in turn and records what it was asked.

use std::collections::VecDeque;

use capsule_tool_calls::{CallOutcome, Invoker, ToolStatus};

pub type Answer = Result<CallOutcome, String>;

#[derive(Default)]
pub struct FakeInvoker {
    answers: VecDeque<Answer>,
    /// Every call made, as `(tool, data)`.
    pub calls: Vec<(String, Option<String>)>,
}

impl FakeInvoker {
    pub fn new(answers: impl IntoIterator<Item = Answer>) -> Self {
        Self {
            answers: answers.into_iter().collect(),
            calls: Vec::new(),
        }
    }
}

impl Invoker for FakeInvoker {
    fn invoke(&mut self, tool: &str, data: Option<String>) -> Result<CallOutcome, String> {
        self.calls.push((tool.to_string(), data));
        self.answers
            .pop_front()
            .expect("the fake invoker was called more times than it has answers")
    }
}

pub fn outcome(status: ToolStatus, summary: &str, data: Option<&str>) -> CallOutcome {
    CallOutcome {
        status,
        summary: Some(summary.to_string()),
        data: data.map(str::to_string),
        data_path: None,
        truncated: false,
        metadata: Vec::new(),
        attachments: Vec::new(),
    }
}

pub fn passed(data: Option<&str>) -> Answer {
    Ok(outcome(ToolStatus::Passed, "ok", data))
}
