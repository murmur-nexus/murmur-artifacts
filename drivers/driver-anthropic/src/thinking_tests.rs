//! Request-side thinking: the per-model table, the `thinking` member each setting sends, the
//! refusals, and which requests replay signed thinking blocks. Every case builds a body through
//! `build_provider_body`, the path `run_inner` takes.

use super::{build_provider_body, parse_anthropic_sse_body, MODEL_THINKING};
use crate::image_tests::manifest_model_ids;
use serde_json::{json, Value};

fn request(model: &str, max_tokens: u32, messages: Value, params: Value) -> String {
    json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": messages,
        "tools": [{"name": "read", "parameters": {"type": "object"}}],
        "params": params,
    })
    .to_string()
}

fn hello() -> Value {
    json!([{"role": "user", "content": [{"type": "text", "text": "hi"}]}])
}

fn build(model: &str, driver_config: Option<&str>) -> Result<Value, String> {
    build_provider_body(
        &request(model, 8192, hello(), json!({})),
        driver_config,
        None,
    )
    .map(|provider| provider.body)
}

const ENABLED: &str = r#"{"thinking":"enabled"}"#;
const DISABLED: &str = r#"{"thinking":"disabled"}"#;

fn refuse_disabled(model: &str) -> String {
    format!(
        "driver: thinking: disabled is not available on {model}, which always thinks; remove \
         thinking from inference.driver.config"
    )
}

fn refuse_unlisted(setting: &str, model: &str) -> String {
    format!(
        "driver: thinking: {setting} is not available on {model}, which is not in \
         driver-anthropic's thinking table; remove thinking from inference.driver.config"
    )
}

fn refuse_budget(model: &str) -> String {
    format!(
        "driver: thinking_budget_tokens is not available on {model}, which takes no thinking \
         budget; remove thinking_budget_tokens from inference.driver.config"
    )
}

// ── S6: the member each setting sends, per row ───────────────────────────────

#[derive(Debug)]
enum Sends {
    Member(Value),
    Refused,
}

#[test]
fn every_row_sends_the_table_shape_for_enabled_disabled_and_unset() {
    use Sends::{Member, Refused};
    let adaptive = || Member(json!({"type": "adaptive"}));
    let budget = || Member(json!({"type": "enabled", "budget_tokens": 1024}));
    let disabled = || Member(json!({"type": "disabled"}));

    // The card's table, written out independently of MODEL_THINKING.
    let expected: Vec<(&str, Sends, Sends)> = vec![
        ("claude-fable-5-1", adaptive(), Refused),
        ("claude-opus-5-5", adaptive(), Refused),
        (
            "claude-sonnet-5-5",
            adaptive(),
            Member(json!({"type": "between_tools"})),
        ),
        ("claude-haiku-5-5", adaptive(), disabled()),
        ("claude-fable-5", adaptive(), Refused),
        ("claude-opus-5", adaptive(), disabled()),
        ("claude-sonnet-5", adaptive(), disabled()),
        ("claude-opus-4-8", adaptive(), disabled()),
        ("claude-opus-4-7", adaptive(), disabled()),
        ("claude-opus-4-6", adaptive(), disabled()),
        ("claude-sonnet-4-6", adaptive(), disabled()),
        ("claude-opus-4-5-20251101", budget(), disabled()),
        ("claude-opus-4-5", budget(), disabled()),
        ("claude-sonnet-4-5-20250929", budget(), disabled()),
        ("claude-sonnet-4-5", budget(), disabled()),
        ("claude-haiku-4-5-20251001", budget(), disabled()),
        ("claude-haiku-4-5", budget(), disabled()),
    ];
    let table: Vec<&str> = MODEL_THINKING.iter().map(|(id, _)| *id).collect();
    let covered: Vec<&str> = expected.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(covered, table, "every row of MODEL_THINKING is checked");

    for (model, on, off) in &expected {
        for (config, sends) in [(ENABLED, on), (DISABLED, off)] {
            let built = build(model, Some(config));
            match sends {
                Member(member) => {
                    let body = built.unwrap_or_else(|err| panic!("{model} {config}: {err}"));
                    assert_eq!(&body["thinking"], member, "{model} {config}");
                }
                Refused => assert_eq!(
                    built.map(|_| ()),
                    Err(refuse_disabled(model)),
                    "{model} {config}"
                ),
            }
        }
        let unset = build(model, None).unwrap();
        assert!(unset.get("thinking").is_none(), "{model} unset: {unset}");
    }
}

#[test]
fn a_budget_row_caps_the_budget_below_max_tokens() {
    let capped = build_provider_body(
        &request("claude-haiku-4-5", 1000, hello(), json!({})),
        Some(r#"{"thinking":"enabled","thinking_budget_tokens":4096}"#),
        None,
    )
    .unwrap()
    .body;
    assert_eq!(
        capped["thinking"],
        json!({"type": "enabled", "budget_tokens": 999})
    );

    let within = build(
        "claude-haiku-4-5",
        Some(r#"{"thinking":"enabled","thinking_budget_tokens":2048}"#),
    )
    .unwrap();
    assert_eq!(
        within["thinking"],
        json!({"type": "enabled", "budget_tokens": 2048})
    );
}

#[test]
fn an_on_shape_strips_sampling_params_and_no_other_setting_does() {
    let params = json!({"temperature": 0.7, "top_k": 5, "stop_sequences": ["END"]});
    let body = |model: &str, config: Option<&str>| {
        build_provider_body(&request(model, 8192, hello(), params.clone()), config, None)
            .unwrap()
            .body
    };

    for (model, config) in [
        ("claude-sonnet-5", Some(ENABLED)),
        ("claude-haiku-4-5", Some(ENABLED)),
    ] {
        let sent = body(model, config);
        assert!(sent.get("temperature").is_none(), "{model}: {sent}");
        assert!(sent.get("top_k").is_none(), "{model}: {sent}");
        assert_eq!(sent["stop_sequences"], json!(["END"]), "{model}");
    }

    for (model, config) in [
        ("claude-sonnet-5", Some(DISABLED)),
        ("claude-sonnet-5-5", Some(DISABLED)),
        ("claude-sonnet-5", None),
    ] {
        let sent = body(model, config);
        assert_eq!(sent["temperature"], json!(0.7), "{model} {config:?}");
        assert_eq!(sent["top_k"], json!(5), "{model} {config:?}");
    }
}

// ── S7: replay ───────────────────────────────────────────────────────────────

fn signed() -> Value {
    json!({"type": "thinking", "thinking": "signed thought", "signature": "sig-abc"})
}

/// The assistant turn of a request whose history holds a signed and an unsigned thinking block
/// ahead of a tool call.
fn assistant_turn(model: &str, driver_config: Option<&str>) -> Vec<Value> {
    let messages = json!([
        {"role": "user", "content": [{"type": "text", "text": "read it"}]},
        {"role": "assistant", "content": [
            {"type": "thinking", "text": "signed thought", "signature": "sig-abc"},
            {"type": "thinking", "text": "unsigned thought"},
            {"type": "tool_call", "id": "toolu_1", "name": "read", "input": {"path": "a"}}
        ]},
        {"role": "tool", "tool_call_id": "toolu_1", "content": [{"type": "text", "text": "17 23"}]}
    ]);
    let body = build_provider_body(
        &request(model, 8192, messages, json!({})),
        driver_config,
        None,
    )
    .unwrap_or_else(|err| panic!("{model} {driver_config:?}: {err}"))
    .body;
    body["messages"][1]["content"].as_array().unwrap().clone()
}

#[test]
fn signed_thinking_is_replayed_ahead_of_the_tool_use_while_the_model_thinks() {
    for (model, config) in [
        ("claude-sonnet-5", Some(ENABLED)),
        ("claude-haiku-4-5", Some(ENABLED)),
        ("claude-sonnet-5-5", Some(DISABLED)),
        ("claude-opus-5-5", None),
    ] {
        let content = assistant_turn(model, config);
        assert_eq!(content.len(), 2, "{model} {config:?}: {content:?}");
        assert_eq!(content[0], signed(), "{model} {config:?}");
        assert_eq!(content[1]["type"], "tool_use", "{model} {config:?}");
        assert_eq!(content[1]["id"], "toolu_1", "{model} {config:?}");
    }
}

#[test]
fn no_thinking_block_is_replayed_while_the_model_does_not_think() {
    for (model, config) in [
        ("claude-sonnet-5", Some(DISABLED)),
        ("claude-opus-4-8", None),
        ("claude-opus-4-1", None),
    ] {
        let content = assistant_turn(model, config);
        assert_eq!(content.len(), 1, "{model} {config:?}: {content:?}");
        assert_eq!(content[0]["type"], "tool_use", "{model} {config:?}");
    }
}

/// A streamed response whose one thinking block has no text, as `display: "omitted"` sends it,
/// followed by a tool call. An empty `signature` leaves out the signature delta.
fn streamed_omitted_thinking(signature: &str) -> String {
    let mut events = vec![json!({"type": "content_block_start", "index": 0,
        "content_block": {"type": "thinking", "thinking": "", "signature": ""}})];
    if !signature.is_empty() {
        events.push(json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "signature_delta", "signature": signature}}));
    }
    events.extend([
        json!({"type": "content_block_start", "index": 1,
            "content_block": {"type": "tool_use", "id": "toolu_1", "name": "read", "input": {}}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}),
        json!({"type": "message_stop"}),
    ]);
    events
        .iter()
        .map(|data| {
            format!(
                "event: {}\ndata: {data}\n\n",
                data["type"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn a_streamed_signed_thinking_block_with_no_text_is_replayed_on_the_next_request() {
    let response = parse_anthropic_sse_body(
        &streamed_omitted_thinking("sig-abc"),
        &mut |_| {},
        &mut |_| {},
    )
    .unwrap();
    let messages = json!([
        {"role": "user", "content": [{"type": "text", "text": "read it"}]},
        {"role": "assistant", "content": response["content"]},
        {"role": "tool", "tool_call_id": "toolu_1", "content": [{"type": "text", "text": "17 23"}]}
    ]);
    let body = build_provider_body(
        &request("claude-opus-5-5", 8192, messages, json!({})),
        Some(ENABLED),
        None,
    )
    .unwrap()
    .body;
    assert_eq!(
        body["messages"][1]["content"][0],
        json!({"type": "thinking", "thinking": "", "signature": "sig-abc"})
    );
    assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
}

#[test]
fn a_streamed_thinking_block_with_neither_text_nor_signature_is_dropped() {
    let response =
        parse_anthropic_sse_body(&streamed_omitted_thinking(""), &mut |_| {}, &mut |_| {}).unwrap();
    assert_eq!(response["content"].as_array().unwrap().len(), 1);
    assert_eq!(response["content"][0]["type"], "tool_call");
}

// ── S8: drift ────────────────────────────────────────────────────────────────

#[test]
fn the_thinking_table_holds_exactly_the_manifest_ids_in_order() {
    let table: Vec<&str> = MODEL_THINKING.iter().map(|(id, _)| *id).collect();
    assert_eq!(table, manifest_model_ids());
}

// ── S5 and S9: refusals ──────────────────────────────────────────────────────

#[test]
fn disabled_is_refused_on_a_model_that_always_thinks() {
    for model in ["claude-opus-5-5", "claude-fable-5-1", "claude-fable-5"] {
        assert_eq!(
            build(model, Some(DISABLED)).map(|_| ()),
            Err(refuse_disabled(model))
        );
    }
}

#[test]
fn a_setting_is_refused_on_a_model_outside_the_table() {
    for setting in ["enabled", "disabled"] {
        let config = format!(r#"{{"thinking":"{setting}"}}"#);
        assert_eq!(
            build("claude-opus-4-1", Some(&config)).map(|_| ()),
            Err(refuse_unlisted(setting, "claude-opus-4-1"))
        );
    }
    assert_eq!(
        refuse_unlisted("enabled", "claude-opus-4-1"),
        "driver: thinking: enabled is not available on claude-opus-4-1, which is not in \
         driver-anthropic's thinking table; remove thinking from inference.driver.config"
    );
}

#[test]
fn a_value_other_than_enabled_or_disabled_is_refused_naming_it() {
    for (config, err) in [
        (
            r#"{"thinking":"adaptive"}"#,
            r#"driver: thinking must be enabled or disabled, got "adaptive""#,
        ),
        (
            r#"{"thinking":true}"#,
            "driver: thinking must be enabled or disabled, got true",
        ),
        (
            r#"{"thinking":{"type":"adaptive"}}"#,
            r#"driver: thinking must be enabled or disabled, got {"type":"adaptive"}"#,
        ),
    ] {
        // Refused on listed and unlisted models alike.
        for model in ["claude-sonnet-5", "claude-opus-4-1"] {
            assert_eq!(build(model, Some(config)).map(|_| ()), Err(err.to_string()));
        }
    }
}

#[test]
fn a_thinking_budget_is_refused_on_an_adaptive_row_whatever_thinking_says() {
    assert_eq!(
        build(
            "claude-sonnet-5",
            Some(r#"{"thinking":"enabled","thinking_budget_tokens":2048}"#)
        )
        .map(|_| ()),
        Err(refuse_budget("claude-sonnet-5"))
    );
    assert_eq!(
        build(
            "claude-opus-5-5",
            Some(r#"{"thinking_budget_tokens":2048}"#)
        )
        .map(|_| ()),
        Err(refuse_budget("claude-opus-5-5"))
    );
    assert_eq!(
        refuse_budget("claude-sonnet-5"),
        "driver: thinking_budget_tokens is not available on claude-sonnet-5, which takes no \
         thinking budget; remove thinking_budget_tokens from inference.driver.config"
    );
}

#[test]
fn a_thinking_budget_without_an_on_setting_sends_nothing_off_an_adaptive_row() {
    for (model, config) in [
        ("claude-haiku-4-5", r#"{"thinking_budget_tokens":2048}"#),
        ("claude-opus-4-1", r#"{"thinking_budget_tokens":2048}"#),
    ] {
        let body = build(model, Some(config)).unwrap();
        assert!(body.get("thinking").is_none(), "{model}: {body}");
    }
    assert_eq!(
        build(
            "claude-haiku-4-5",
            Some(r#"{"thinking":"disabled","thinking_budget_tokens":2048}"#)
        )
        .unwrap()["thinking"],
        json!({"type": "disabled"})
    );
}

#[test]
fn an_unset_or_unreadable_setting_sends_no_thinking_member_on_any_model() {
    for config in [
        None,
        Some("not json"),
        Some("{}"),
        Some(r#"{"thinking":null}"#),
    ] {
        for model in ["claude-opus-5-5", "claude-haiku-4-5", "claude-opus-4-1"] {
            let body = build(model, config).unwrap_or_else(|err| panic!("{model}: {err}"));
            assert!(body.get("thinking").is_none(), "{model} {config:?}: {body}");
        }
    }
}

#[test]
fn a_setting_is_read_trimmed_and_in_any_case() {
    assert_eq!(
        build("claude-sonnet-5", Some(r#"{"thinking":"  Enabled "}"#)).unwrap()["thinking"],
        json!({"type": "adaptive"})
    );
    assert_eq!(
        build("claude-sonnet-5", Some(r#"{"thinking":"DISABLED"}"#)).unwrap()["thinking"],
        json!({"type": "disabled"})
    );
}

#[test]
fn a_thinking_refusal_comes_before_any_other_failure_of_the_request() {
    // The `system` role fails translation; the thinking refusal is reported instead.
    let raw = request(
        "claude-opus-5-5",
        8192,
        json!([{"role": "system", "content": [{"type": "text", "text": "x"}]}]),
        json!({}),
    );
    assert_eq!(
        build_provider_body(&raw, Some(DISABLED), None).map(|_| ()),
        Err(refuse_disabled("claude-opus-5-5"))
    );
    assert_eq!(
        build_provider_body(&raw, None, None).map(|_| ()),
        Err("driver: unsupported message role 'system'".to_string())
    );
}
