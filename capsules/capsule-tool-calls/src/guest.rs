//! The wasm adapter: reads the task, makes the calls through `murmur:tool-registry/invoke`, and
//! keeps `out/result.txt` current. A run that does not pass ends in a panic, which the runtime
//! reports as `status: trapped`.

use std::fs;

use crate::{parse_task, run_calls, Attachment, CallOutcome, Invoker, Report, ToolStatus};

wit_bindgen::generate!({
    path: "../../wit/guest",
    world: "capsule",
    generate_all,
});

use murmur::tool::run::{Status, ToolInput};

const TASK_PATH: &str = "murmur-runtime/task.md";
const RESULT_DIR: &str = "out";
const RESULT_PATH: &str = "out/result.txt";
const RESULT_TMP: &str = "out/result.txt.tmp";

struct Capsule;

impl exports::murmur::capsule::run::Guest for Capsule {
    fn run() {
        let report = match fs::read_to_string(TASK_PATH)
            .map_err(|e| format!("cannot read {TASK_PATH}: {e}"))
            .and_then(|text| parse_task(&text))
        {
            Ok(task) => run_calls(&task, &mut RegistryInvoker, &mut write_report),
            Err(reason) => {
                let report = Report::refused(&reason);
                write_report(&report);
                report
            }
        };
        if let Some(line) = report.failure_line() {
            eprintln!("{line}");
            panic!("{line}");
        }
    }
}

export!(Capsule);

struct RegistryInvoker;

impl Invoker for RegistryInvoker {
    fn invoke(&mut self, tool: &str, data: Option<String>) -> Result<CallOutcome, String> {
        let input = ToolInput {
            data,
            log_path: None,
        };
        let result = murmur::tool_registry::invoke::invoke(tool, &input)?;
        Ok(CallOutcome {
            status: match result.status {
                Status::Passed => ToolStatus::Passed,
                Status::Failed => ToolStatus::Failed,
                Status::Error => ToolStatus::Error,
            },
            summary: result.summary,
            data: result.data,
            data_path: result.data_path,
            truncated: result.truncated,
            metadata: result.metadata,
            attachments: result
                .attachments
                .into_iter()
                .map(|a| Attachment {
                    media_type: a.media_type,
                    path: a.path,
                })
                .collect(),
        })
    }
}

/// Replaces `out/result.txt` whole, so a reader never sees half a report. A report that cannot
/// be written ends the run: the file is the run's record.
fn write_report(report: &Report) {
    let written = fs::create_dir_all(RESULT_DIR)
        .and_then(|()| fs::write(RESULT_TMP, report.to_json()))
        .and_then(|()| fs::rename(RESULT_TMP, RESULT_PATH));
    if let Err(e) = written {
        let line = format!("capsule-tool-calls: cannot write {RESULT_PATH}: {e}");
        eprintln!("{line}");
        panic!("{line}");
    }
}
