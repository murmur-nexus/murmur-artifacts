//! Holds `README.md` and the `murmur.yaml` description to what `pr_view` and `pr_list` emit.
//! Every key, `field` and `needs` checked here is read out of `ops::run`'s own output against a
//! fake GitHub, never from a second list written in this file, so a new output key or a new
//! optional part fails this suite until both documents name it.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{json, Value};
use tool_github::ops::{self, HttpReply, Transport};

const README: &str = include_str!("../README.md");
const MANIFEST: &str = include_str!("../murmur.yaml");
const CONFIG: &str = r#"{"config_version":1,"repo":"acme/widgets"}"#;
const GATEWAY: &str = "http://127.0.0.1:1";

/// A fake GitHub answering requests in order with `(status, body)`.
struct Fake {
    replies: Vec<(u16, Value)>,
}

impl Fake {
    fn new(mut replies: Vec<(u16, Value)>) -> Self {
        replies.reverse();
        Self { replies }
    }
}

impl Transport for Fake {
    fn request(
        &mut self,
        method: &str,
        path: &str,
        _headers: &[(String, String)],
        _body: Option<&Value>,
    ) -> Result<HttpReply, String> {
        let (status, body) = self
            .replies
            .pop()
            .unwrap_or_else(|| panic!("fake ran out of replies at {method} {path}"));
        Ok(HttpReply {
            status,
            location: None,
            body: body.to_string().into_bytes(),
        })
    }
}

fn run(input: &str, replies: Vec<(u16, Value)>) -> Value {
    let mut fake = Fake::new(replies);
    let response = ops::run(
        Some(GATEWAY),
        Some(CONFIG),
        input,
        &mut fake,
        Path::new("."),
    );
    assert_eq!(response.status, ops::OpStatus::Passed, "{}", response.data);
    let data: Value = serde_json::from_str(&response.data).unwrap();
    assert!(
        fake.replies.is_empty(),
        "{} unused replies: the op sent fewer requests than scripted",
        fake.replies.len()
    );
    data
}

fn pull_request() -> Value {
    json!({
        "number": 1, "state": "closed", "merged_at": "2026-12-01T10:00:00Z",
        "html_url": "https://github.com/acme/widgets/pull/1", "title": "t", "body": "b",
        "head": {"sha": "a".repeat(40), "ref": "feature-x"},
        "base": {"ref": "main"},
    })
}

/// The keys of a complete `pr_view`'s `data`.
fn pr_view_keys() -> BTreeSet<String> {
    let data = run(
        r#"{"op":"pr_view","number":1}"#,
        vec![
            (200, pull_request()),
            (200, json!([])),
            (200, json!({"check_runs": []})),
            (200, json!({"state": "pending", "statuses": []})),
            (200, json!([])),
            (200, json!([])),
        ],
    );
    assert_eq!(data["missing"], json!([]));
    data.as_object().unwrap().keys().cloned().collect()
}

/// The keys of one `pr_list` item.
fn pr_list_item_keys() -> BTreeSet<String> {
    let data = run(r#"{"op":"pr_list"}"#, vec![(200, json!([pull_request()]))]);
    data["prs"][0]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// Every `(field, needs)` pair `pr_view` puts in `missing`: every optional request refused.
fn missing_pairs() -> Vec<(String, String)> {
    let refused = json!({"message": "Resource not accessible by personal access token"});
    let mut replies = vec![(200, pull_request())];
    // Every optional request after the pull request is refused; a refused paged part sends no
    // second page, so five refusals answer every request.
    replies.extend((0..5).map(|_| (403, refused.clone())));
    let data = run(r#"{"op":"pr_view","number":1}"#, replies);
    let pairs: Vec<(String, String)> = data["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["field"].as_str().unwrap().to_string(),
                entry["needs"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(pairs.len(), 5, "{data}");
    pairs
}

/// The lines of the README section that opens with the heading `heading`, up to the next
/// heading of the same or a higher level.
fn section(heading: &str) -> Vec<&'static str> {
    let level = heading.chars().take_while(|c| *c == '#').count();
    let mut lines = README.lines().skip_while(|line| *line != heading);
    assert!(lines.next().is_some(), "README has no {heading:?} heading");
    lines
        .take_while(|line| {
            let hashes = line.chars().take_while(|c| *c == '#').count();
            !(hashes > 0 && hashes <= level && line[hashes..].starts_with(' '))
        })
        .collect()
}

/// The cells of a Markdown table row, trimmed.
fn cells(row: &str) -> Vec<&str> {
    row.trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect()
}

/// The one row of the `## Output` table whose first cell is `` `op` ``.
fn output_row(op: &str) -> &'static str {
    let first = format!("`{op}`");
    let rows: Vec<&str> = section("## Output")
        .into_iter()
        .filter(|line| line.starts_with('|') && cells(line)[0] == first)
        .collect();
    assert_eq!(rows.len(), 1, "## Output has {} rows for {op}", rows.len());
    rows[0]
}

/// The table in `### What pr_view needs from the token` whose header starts with `| first |`.
fn needs_table(first: &str) -> Vec<&'static str> {
    let lines = section("### What pr_view needs from the token");
    let header = format!("| {first} |");
    let start = lines
        .iter()
        .position(|line| line.starts_with(&header))
        .unwrap_or_else(|| panic!("no table headed {header:?} in the pr_view section"));
    lines[start + 2..]
        .iter()
        .take_while(|line| line.starts_with('|'))
        .copied()
        .collect()
}

#[test]
fn the_output_table_names_every_pr_view_key() {
    let row = output_row("pr_view");
    for key in pr_view_keys() {
        if key == "ok" {
            continue; // the table's lead-in sentence documents "ok": true for every op
        }
        assert!(
            row.contains(&format!("`{key}`")),
            "the pr_view row lacks `{key}`: {row}"
        );
    }
}

#[test]
fn the_output_table_names_every_pr_list_item_key() {
    let row = output_row("pr_list");
    assert!(row.contains("`prs`"), "{row}");
    let words = backticked_words(row);
    for key in pr_list_item_keys() {
        assert!(
            words.contains(&key),
            "the pr_list row lacks {key} in backticks: {row}"
        );
    }
}

/// The identifiers inside the backtick spans of `row`.
fn backticked_words(row: &str) -> BTreeSet<String> {
    row.split('`')
        .skip(1)
        .step_by(2)
        .flat_map(|span| span.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn every_missing_pair_has_a_row_in_the_permission_table() {
    let rows = needs_table("Fields");
    for (field, needs) in missing_pairs() {
        let backticked = format!("`{field}`");
        let found = rows.iter().any(|row| {
            let cells = cells(row);
            cells[0].contains(&backticked) && cells[2].contains(&needs)
        });
        assert!(
            found,
            "no permission-table row names {backticked} with {needs:?}: {rows:#?}"
        );
    }
}

#[test]
fn the_missing_key_table_names_every_field_and_needs_value() {
    let rows = needs_table("Key");
    let row = |key: &str| {
        let first = format!("`{key}`");
        *rows
            .iter()
            .find(|row| cells(row)[0] == first)
            .unwrap_or_else(|| panic!("the missing key table has no {first} row"))
    };
    let (field_row, needs_row) = (row("field"), row("needs"));
    for (field, needs) in missing_pairs() {
        assert!(
            field_row.contains(&format!("`{field}`")),
            "the field row lacks `{field}`: {field_row}"
        );
        assert!(
            needs_row.contains(&format!("`{needs}`")),
            "the needs row lacks `{needs}`: {needs_row}"
        );
    }
}

/// The identifiers on the right of `->` in the manifest description's line for `op`.
fn manifest_output_words(op: &str) -> BTreeSet<String> {
    let manifest: serde_norway::Value = serde_norway::from_str(MANIFEST).unwrap();
    let description = manifest["description"].as_str().unwrap();
    let lines: Vec<&str> = description
        .lines()
        .filter(|line| line.trim_start().starts_with(&format!("{op} ")) && line.contains("->"))
        .collect();
    assert_eq!(lines.len(), 1, "murmur.yaml has {} {op} lines", lines.len());
    let (_, output) = lines[0].split_once("->").unwrap();
    output
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn the_manifest_description_names_every_output_key() {
    let words = manifest_output_words("pr_view");
    for key in pr_view_keys() {
        if key == "ok" {
            continue;
        }
        assert!(
            words.contains(&key),
            "murmur.yaml's pr_view line lacks {key}: {words:?}"
        );
    }
    let words = manifest_output_words("pr_list");
    assert!(words.contains("prs"), "{words:?}");
    for key in pr_list_item_keys() {
        assert!(
            words.contains(&key),
            "murmur.yaml's pr_list line lacks {key}: {words:?}"
        );
    }
}

#[test]
fn the_manifest_names_every_needs_value() {
    let manifest: serde_norway::Value = serde_norway::from_str(MANIFEST).unwrap();
    let description = manifest["description"].as_str().unwrap().replace('\n', " ");
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    for (_, needs) in missing_pairs() {
        assert!(
            description.contains(&needs),
            "murmur.yaml never names {needs:?}"
        );
    }
}

#[test]
fn the_readme_no_longer_says_commit_statuses_are_never_read() {
    assert!(!README.contains("never reads commit statuses"));
}

/// Every op the input parser accepts, read from its own unknown-op message rather than a list
/// kept here.
fn parser_ops() -> Vec<String> {
    let message = tool_github::input::parse_input(r#"{"op":"?"}"#).unwrap_err();
    let list = message
        .strip_prefix("\"op\" must be one of ")
        .and_then(|rest| rest.split_once(", got "))
        .map(|(list, _)| list)
        .unwrap_or_else(|| panic!("unexpected unknown-op message: {message}"));
    let ops: Vec<String> = list.split(", ").map(str::to_string).collect();
    for op in &ops {
        let probe = tool_github::input::parse_input(&format!(r#"{{"op":"{op}"}}"#));
        assert!(
            !matches!(&probe, Err(e) if e.starts_with("\"op\" must be one of")),
            "{op} is listed but not parsed"
        );
    }
    ops
}

/// The `## Token permissions` rows: `(op, fine-grained permission, classic scope)`.
fn token_permission_rows() -> Vec<(String, String, String)> {
    let lines = section("## Token permissions");
    let header = lines
        .iter()
        .position(|line| line.starts_with("| Op | Fine-grained"))
        .expect("## Token permissions has a table headed | Op | Fine-grained …");
    lines[header + 2..]
        .iter()
        .take_while(|line| line.starts_with('|'))
        .map(|row| {
            let cells = cells(row);
            assert_eq!(cells.len(), 3, "{row}");
            (
                cells[0].trim_matches('`').to_string(),
                cells[1].to_string(),
                cells[2].to_string(),
            )
        })
        .collect()
}

#[test]
fn the_token_permissions_table_has_a_row_for_every_op() {
    let ops = parser_ops();
    assert_eq!(ops.len(), 14, "{ops:?}");
    let rows = token_permission_rows();
    for op in &ops {
        let matching: Vec<_> = rows.iter().filter(|(name, _, _)| name == op).collect();
        assert_eq!(
            matching.len(),
            1,
            "## Token permissions has no single row for {op}"
        );
        let (_, fine, classic) = matching[0];
        assert!(
            fine.contains(": read"),
            "{op}'s fine-grained cell names no permission: {fine}"
        );
        assert!(
            classic.contains("`repo`"),
            "{op}'s classic cell names no scope: {classic}"
        );
    }
    assert_eq!(
        rows.len(),
        ops.len(),
        "a row for an op the parser does not accept"
    );
    for (name, fine, _) in &rows {
        match name.as_str() {
            "run_list" | "run_jobs" | "job_log" => assert_eq!(fine, "Actions: read"),
            "run_rerun_failed" => assert_eq!(fine, "Actions: read and write"),
            _ => assert!(!fine.contains("Actions"), "{name}: {fine}"),
        }
    }
}
