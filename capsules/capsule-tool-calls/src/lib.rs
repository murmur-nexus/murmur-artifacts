//! `capsule-tool-calls`: a script capsule that runs a JSON list of tool calls in order, with no
//! model.
//!
//! The decision logic is plain Rust and tested on the host: [`parse_task`] reads the task,
//! [`run_calls`] makes the calls through an [`Invoker`] and builds the [`Report`] written to
//! `out/result.txt`. The `guest` module, built only for wasm, binds them to
//! `murmur:tool-registry/invoke` and the work folder.

mod report;
mod runner;
mod task;

#[cfg(target_arch = "wasm32")]
mod guest;

pub use report::{AttachmentEntry, CallStatus, Entry, Outcome, Report};
pub use runner::{run_calls, Attachment, CallOutcome, Invoker, ToolStatus};
pub use task::{parse_task, Call, Reference, Task, MAX_CALLS};
