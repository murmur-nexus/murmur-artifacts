//! What tool-github's definition costs on every model call, and what it must keep saying.
//!
//! murmur sends each tool to the model as `{name, description, parameters}`: the manifest
//! `description`, trimmed, and `input_schema` converted to JSON and sent verbatim
//! (`crates/capsule-runtime/src/agent/inventory.rs` in murmur). It counts tokens with
//! `tiktoken-rs`'s `cl100k_base`. These tests count the same two strings the same way.
//!
//! The description names every op and keeps only what a model needs to pick one and call it
//! right; output fields, configuration and error detail live in `README.md`. Each property
//! description is one short line that does not repeat the description. A rule a model would
//! otherwise break is carried by a field line or by the refusal it gets.
//!
//! ```text
//! cargo test -p tool-github --test definition_budget -- --nocapture
//! ```

use std::collections::BTreeSet;

use tiktoken_rs::CoreBPE;
use tool_github::input::OPS;

/// The most cl100k tokens the trimmed description may cost.
const DESCRIPTION_TOKEN_LIMIT: usize = 200;
/// The most characters one property description may have.
const FIELD_LINE_MAX_CHARS: usize = 100;
/// How many consecutive words a property description may not share with the description.
const SHARED_RUN_WORDS: usize = 5;

const MANIFEST: &str = include_str!("../murmur.yaml");

struct Definition {
    description: String,
    schema: serde_json::Value,
}

fn definition() -> Definition {
    let manifest: serde_norway::Value =
        serde_norway::from_str(MANIFEST).expect("murmur.yaml parses as YAML");
    let description = manifest["description"]
        .as_str()
        .expect("murmur.yaml has a string description")
        .trim()
        .to_string();
    let schema =
        serde_json::to_value(&manifest["input_schema"]).expect("input_schema converts to JSON");
    Definition {
        description,
        schema,
    }
}

fn bpe() -> CoreBPE {
    tiktoken_rs::cl100k_base().expect("the cl100k_base encoding loads")
}

fn tokens(bpe: &CoreBPE, text: &str) -> usize {
    bpe.encode_with_special_tokens(text).len()
}

/// Print the description and the compact schema, each in chars and cl100k tokens.
fn print_table(definition: &Definition) {
    let bpe = bpe();
    let schema = definition.schema.to_string();
    println!(
        "tool-github  description {:>5} chars {:>4} tokens (limit {DESCRIPTION_TOKEN_LIMIT}) | \
         input_schema {:>5} chars {:>4} tokens",
        definition.description.chars().count(),
        tokens(&bpe, &definition.description),
        schema.chars().count(),
        tokens(&bpe, &schema),
    );
}

/// `input_schema.properties`, as `(name, description)` pairs.
fn field_lines(definition: &Definition) -> Vec<(String, String)> {
    definition.schema["properties"]
        .as_object()
        .expect("input_schema has properties")
        .iter()
        .map(|(name, property)| {
            let line = property["description"]
                .as_str()
                .unwrap_or_else(|| panic!("property {name} has no string description"));
            (name.clone(), line.to_string())
        })
        .collect()
}

/// Lowercase words, split on anything but a letter, a digit or `_`.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether `name` appears in `text` bounded by characters that cannot continue an identifier.
fn names_whole_word(text: &str, name: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

#[test]
fn the_description_fits_in_200_tokens() {
    let definition = definition();
    print_table(&definition);
    let count = tokens(&bpe(), &definition.description);
    assert!(
        count <= DESCRIPTION_TOKEN_LIMIT,
        "murmur.yaml's description is {count} cl100k tokens, over the limit of \
         {DESCRIPTION_TOKEN_LIMIT}"
    );
}

#[test]
fn the_description_names_every_op() {
    let definition = definition();
    print_table(&definition);
    let missing: Vec<&str> = OPS
        .iter()
        .copied()
        .filter(|op| !names_whole_word(&definition.description, op))
        .collect();
    assert!(
        missing.is_empty(),
        "murmur.yaml's description does not name the op(s) {missing:?}"
    );
}

#[test]
fn the_op_enum_is_the_op_list() {
    let definition = definition();
    print_table(&definition);
    let listed: BTreeSet<String> = definition.schema["properties"]["op"]["enum"]
        .as_array()
        .expect("input_schema.properties.op has an enum")
        .iter()
        .map(|op| {
            op.as_str()
                .expect("every op enum entry is a string")
                .to_string()
        })
        .collect();
    let ops: BTreeSet<String> = OPS.iter().map(|op| op.to_string()).collect();
    let only_enum: Vec<_> = listed.difference(&ops).collect();
    let only_ops: Vec<_> = ops.difference(&listed).collect();
    assert!(
        only_enum.is_empty() && only_ops.is_empty(),
        "the op enum and input::OPS differ: only in the enum {only_enum:?}, only in OPS \
         {only_ops:?}"
    );
}

#[test]
fn every_field_description_is_one_short_line() {
    let definition = definition();
    print_table(&definition);
    for (name, line) in field_lines(&definition) {
        let chars = line.chars().count();
        assert!(
            !line.contains('\n') && chars <= FIELD_LINE_MAX_CHARS,
            "the {name} property's description is {chars} chars{}, expected one line of at most \
             {FIELD_LINE_MAX_CHARS}: {line:?}",
            if line.contains('\n') {
                " over several lines"
            } else {
                ""
            }
        );
    }
}

#[test]
fn no_field_description_repeats_the_description() {
    let definition = definition();
    print_table(&definition);
    let description = words(&definition.description);
    let runs: BTreeSet<&[String]> = description.windows(SHARED_RUN_WORDS).collect();
    for (name, line) in field_lines(&definition) {
        let line_words = words(&line);
        if let Some(run) = line_words
            .windows(SHARED_RUN_WORDS)
            .find(|run| runs.contains(run))
        {
            panic!(
                "the {name} property's description repeats {SHARED_RUN_WORDS} words of the \
                 description: {:?}",
                run.join(" ")
            );
        }
    }
}
