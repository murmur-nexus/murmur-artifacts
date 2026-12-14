//! Request-side effort and thinking: the per-model table, the `thinking` and
//! `output_config.effort` members each setting sends, the refusals, the strict
//! `inference.driver.config`, and which requests replay signed thinking blocks. Every case builds
//! a body through `build_provider_body`, the path `run_inner` takes.

use super::{build_provider_body, parse_anthropic_sse_body, ProviderBody, MODEL_SETTINGS};
use crate::image_tests::manifest_model_ids;
use serde_json::{json, Map, Value};

/// A request on `model`; `settings` holds its top-level `effort` / `thinking` members, if any.
fn request_with(
    model: &str,
    max_tokens: u32,
    messages: Value,
    params: Value,
    settings: Value,
) -> String {
    let mut request = json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": messages,
        "tools": [{"name": "read", "parameters": {"type": "object"}}],
        "params": params,
    });
    let members: Map<String, Value> = serde_json::from_value(settings).unwrap();
    request.as_object_mut().unwrap().extend(members);
    request.to_string()
}

fn request(model: &str, max_tokens: u32, messages: Value, params: Value) -> String {
    request_with(model, max_tokens, messages, params, json!({}))
}

fn hello() -> Value {
    json!([{"role": "user", "content": [{"type": "text", "text": "hi"}]}])
}

/// The body for `model` under `driver_config`, with `settings` as the request's top-level
/// `effort` / `thinking` members.
fn build_with(model: &str, driver_config: Option<&str>, settings: Value) -> Result<Value, String> {
    build_provider_body(
        &request_with(model, 8192, hello(), json!({}), settings),
        driver_config,
        None,
    )
    .map(|provider| provider.body)
}

fn thinking(value: &str) -> Value {
    json!({"thinking": value})
}

fn effort(value: &str) -> Value {
    json!({"effort": value})
}

fn refuse_disabled(model: &str) -> String {
    format!(
        "driver: thinking: disabled is not available on {model}, which always thinks; remove \
         inference.thinking"
    )
}

fn refuse_unlisted(key: &str, value: &str, model: &str) -> String {
    format!(
        "driver: {key} {value} is not available on {model}, which is not in driver-anthropic's \
         model table; remove inference.{key}"
    )
}

fn refuse_budget(model: &str) -> String {
    format!(
        "driver: thinking_budget_tokens is not available on {model}, which takes no thinking \
         budget; remove thinking_budget_tokens from inference.driver.config"
    )
}

fn refuse_off_above_high(model: &str, effort: &str) -> String {
    format!(
        "driver: thinking: disabled is not available on {model} at effort {effort}; {model} \
         takes thinking: disabled only at effort high or below — lower inference.effort or \
         remove inference.thinking"
    )
}

const ALL_EFFORT: &[&str] = &["low", "medium", "high", "xhigh", "max"];

// ── S1: the members each setting sends, per row ──────────────────────────────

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

    // The card's table, written out independently of MODEL_SETTINGS.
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
    let table: Vec<&str> = MODEL_SETTINGS.iter().map(|(id, _)| *id).collect();
    let covered: Vec<&str> = expected.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(covered, table, "every row of MODEL_SETTINGS is checked");

    for (model, on, off) in &expected {
        for (setting, sends) in [("enabled", on), ("disabled", off)] {
            let built = build_with(model, None, thinking(setting));
            match sends {
                Member(member) => {
                    let body = built.unwrap_or_else(|err| panic!("{model} {setting}: {err}"));
                    assert_eq!(&body["thinking"], member, "{model} {setting}");
                    assert!(body.get("output_config").is_none(), "{model} {setting}");
                }
                Refused => assert_eq!(
                    built.map(|_| ()),
                    Err(refuse_disabled(model)),
                    "{model} {setting}"
                ),
            }
        }
        let unset = build_with(model, None, json!({})).unwrap();
        assert!(unset.get("thinking").is_none(), "{model} unset: {unset}");
        assert!(
            unset.get("output_config").is_none(),
            "{model} unset: {unset}"
        );
    }
}

#[test]
fn every_row_sends_each_declared_effort_and_refuses_the_rest() {
    let to_max: &[&str] = ALL_EFFORT;
    let no_xhigh: &[&str] = &["low", "medium", "high", "max"];
    let to_high: &[&str] = &["low", "medium", "high"];
    let none: &[&str] = &[];
    // The card's table, written out independently of MODEL_SETTINGS.
    let expected: Vec<(&str, &[&str])> = vec![
        ("claude-fable-5-1", to_max),
        ("claude-opus-5-5", to_max),
        ("claude-sonnet-5-5", to_max),
        ("claude-haiku-5-5", to_max),
        ("claude-fable-5", to_max),
        ("claude-opus-5", to_max),
        ("claude-sonnet-5", to_max),
        ("claude-opus-4-8", to_max),
        ("claude-opus-4-7", to_max),
        ("claude-opus-4-6", no_xhigh),
        ("claude-sonnet-4-6", no_xhigh),
        ("claude-opus-4-5-20251101", to_high),
        ("claude-opus-4-5", to_high),
        ("claude-sonnet-4-5-20250929", none),
        ("claude-sonnet-4-5", none),
        ("claude-haiku-4-5-20251001", none),
        ("claude-haiku-4-5", none),
    ];
    let table: Vec<&str> = MODEL_SETTINGS.iter().map(|(id, _)| *id).collect();
    let covered: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
    assert_eq!(covered, table, "every row of MODEL_SETTINGS is checked");

    for (model, takes) in &expected {
        for level in ALL_EFFORT {
            let built = build_with(model, None, effort(level));
            if takes.contains(level) {
                let body = built.unwrap_or_else(|err| panic!("{model} {level}: {err}"));
                assert_eq!(body["output_config"], json!({"effort": level}), "{model}");
                assert!(body.get("thinking").is_none(), "{model} {level}");
            } else if takes.is_empty() {
                assert_eq!(
                    built.map(|_| ()),
                    Err(format!(
                        "driver: effort {level} is not available on {model}, which takes no \
                         effort; remove inference.effort"
                    ))
                );
            } else {
                assert_eq!(
                    built.map(|_| ()),
                    Err(format!(
                        "driver: effort {level} is not available on {model}; driver-anthropic \
                         takes effort {} there",
                        takes.join(", ")
                    ))
                );
            }
        }
    }
}

#[test]
fn effort_and_thinking_together_send_both_members() {
    let body = build_with(
        "claude-sonnet-5",
        None,
        json!({"effort": "low", "thinking": "enabled"}),
    )
    .unwrap();
    assert_eq!(body["output_config"], json!({"effort": "low"}));
    assert_eq!(body["thinking"], json!({"type": "adaptive"}));

    let body = build_with(
        "claude-haiku-4-5",
        None,
        json!({"effort": "low", "thinking": "enabled"}),
    );
    assert_eq!(
        body.map(|_| ()),
        Err(
            "driver: effort low is not available on claude-haiku-4-5, which takes no effort; \
             remove inference.effort"
                .to_string()
        )
    );
}

#[test]
fn absent_null_and_unset_settings_build_the_same_body() {
    for model in ["claude-opus-5-5", "claude-haiku-4-5", "claude-opus-4-1"] {
        let absent = build_provider_body(&request(model, 8192, hello(), json!({})), None, None)
            .unwrap()
            .body;
        let null = build_with(model, None, json!({"effort": null, "thinking": null})).unwrap();
        let empty_config = build_with(model, Some("{}"), json!({})).unwrap();
        assert_eq!(null, absent, "{model}");
        assert_eq!(empty_config, absent, "{model}");
        assert!(absent.get("thinking").is_none(), "{model}");
        assert!(absent.get("output_config").is_none(), "{model}");
    }
}

#[test]
fn a_set_effort_joins_the_params_output_config_and_an_unset_one_leaves_it_alone() {
    let params = json!({"output_config": {"format": {"type": "json_schema"}, "effort": "max"}});
    let raw =
        |settings: Value| request_with("claude-opus-5-5", 8192, hello(), params.clone(), settings);

    let set = build_provider_body(&raw(effort("low")), None, None)
        .unwrap()
        .body;
    assert_eq!(
        set["output_config"],
        json!({"format": {"type": "json_schema"}, "effort": "low"})
    );

    let unset = build_provider_body(&raw(json!({})), None, None)
        .unwrap()
        .body;
    assert_eq!(unset["output_config"], params["output_config"]);

    // A non-object `output_config` in `params` gives way to the effort.
    let odd = request_with(
        "claude-opus-5-5",
        8192,
        hello(),
        json!({"output_config": "x"}),
        effort("high"),
    );
    assert_eq!(
        build_provider_body(&odd, None, None).unwrap().body["output_config"],
        json!({"effort": "high"})
    );
}

#[test]
fn a_budget_row_caps_the_budget_below_max_tokens() {
    let capped = build_provider_body(
        &request_with(
            "claude-haiku-4-5",
            1000,
            hello(),
            json!({}),
            thinking("enabled"),
        ),
        Some(r#"{"thinking_budget_tokens":4096}"#),
        None,
    )
    .unwrap()
    .body;
    assert_eq!(
        capped["thinking"],
        json!({"type": "enabled", "budget_tokens": 999})
    );
}

#[test]
fn the_remaining_config_keys_build_a_budget_and_a_beta_header() {
    let ProviderBody {
        body,
        beta_features,
        ..
    } = build_provider_body(
        &request_with(
            "claude-haiku-4-5",
            8192,
            hello(),
            json!({}),
            thinking("enabled"),
        ),
        Some(r#"{"beta_features":"x","thinking_budget_tokens":2048}"#),
        None,
    )
    .unwrap();
    assert_eq!(
        body["thinking"],
        json!({"type": "enabled", "budget_tokens": 2048})
    );
    assert_eq!(beta_features.as_deref(), Some("x"));
}

#[test]
fn an_on_shape_strips_sampling_params_and_no_other_setting_does() {
    let params = json!({"temperature": 0.7, "top_k": 5, "stop_sequences": ["END"]});
    let body = |model: &str, settings: Value| {
        build_provider_body(
            &request_with(model, 8192, hello(), params.clone(), settings),
            None,
            None,
        )
        .unwrap()
        .body
    };

    for model in ["claude-sonnet-5", "claude-haiku-4-5"] {
        let sent = body(model, thinking("enabled"));
        assert!(sent.get("temperature").is_none(), "{model}: {sent}");
        assert!(sent.get("top_k").is_none(), "{model}: {sent}");
        assert_eq!(sent["stop_sequences"], json!(["END"]), "{model}");
    }

    for (model, settings) in [
        ("claude-sonnet-5", thinking("disabled")),
        ("claude-sonnet-5-5", thinking("disabled")),
        ("claude-sonnet-5", json!({})),
        // Effort changes no strip rule.
        ("claude-sonnet-5", effort("high")),
    ] {
        let sent = body(model, settings.clone());
        assert_eq!(sent["temperature"], json!(0.7), "{model} {settings}");
        assert_eq!(sent["top_k"], json!(5), "{model} {settings}");
    }
}

// ── Replay ───────────────────────────────────────────────────────────────────

fn signed() -> Value {
    json!({"type": "thinking", "thinking": "signed thought", "signature": "sig-abc"})
}

/// The assistant turn of a request whose history holds a signed and an unsigned thinking block
/// ahead of a tool call.
fn assistant_turn(model: &str, settings: Value) -> Vec<Value> {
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
        &request_with(model, 8192, messages, json!({}), settings.clone()),
        None,
        None,
    )
    .unwrap_or_else(|err| panic!("{model} {settings}: {err}"))
    .body;
    body["messages"][1]["content"].as_array().unwrap().clone()
}

#[test]
fn signed_thinking_is_replayed_ahead_of_the_tool_use_while_the_model_thinks() {
    for (model, settings) in [
        ("claude-sonnet-5", thinking("enabled")),
        ("claude-haiku-4-5", thinking("enabled")),
        ("claude-sonnet-5-5", thinking("disabled")),
        ("claude-opus-5-5", json!({})),
        ("claude-opus-5-5", effort("low")),
    ] {
        let content = assistant_turn(model, settings.clone());
        assert_eq!(content.len(), 2, "{model} {settings}: {content:?}");
        assert_eq!(content[0], signed(), "{model} {settings}");
        assert_eq!(content[1]["type"], "tool_use", "{model} {settings}");
        assert_eq!(content[1]["id"], "toolu_1", "{model} {settings}");
    }
}

#[test]
fn no_thinking_block_is_replayed_while_the_model_does_not_think() {
    for (model, settings) in [
        ("claude-sonnet-5", thinking("disabled")),
        ("claude-opus-4-8", json!({})),
        ("claude-opus-4-8", effort("high")),
        ("claude-opus-4-1", json!({})),
    ] {
        let content = assistant_turn(model, settings.clone());
        assert_eq!(content.len(), 1, "{model} {settings}: {content:?}");
        assert_eq!(content[0]["type"], "tool_use", "{model} {settings}");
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
        &request_with(
            "claude-opus-5-5",
            8192,
            messages,
            json!({}),
            thinking("enabled"),
        ),
        None,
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

// ── S6: drift ────────────────────────────────────────────────────────────────

#[test]
fn the_settings_table_holds_exactly_the_manifest_ids_in_order() {
    let table: Vec<&str> = MODEL_SETTINGS.iter().map(|(id, _)| *id).collect();
    assert_eq!(table, manifest_model_ids());
}

#[test]
fn every_manifest_model_declares_the_effort_and_thinking_of_its_table_row() {
    let manifest: serde_norway::Value =
        serde_norway::from_str(include_str!("../murmur.yaml")).unwrap();
    assert!(
        manifest.get("inference_settings").is_none(),
        "driver-anthropic declares nothing for an unlisted model"
    );
    let models = manifest["models"].as_mapping().unwrap();
    let list = |entry: &serde_norway::Value, key: &str, id: &str| -> Vec<String> {
        entry
            .get(key)
            .unwrap_or_else(|| panic!("models.{id} declares no {key}"))
            .as_sequence()
            .unwrap_or_else(|| panic!("models.{id}.{key} is not a list"))
            .iter()
            .map(|value| value.as_str().unwrap().to_string())
            .collect()
    };
    let declared: Vec<(String, Vec<String>, Vec<String>)> = models
        .iter()
        .map(|(id, entry)| {
            let id = id.as_str().unwrap();
            (
                id.to_string(),
                list(entry, "effort", id),
                list(entry, "thinking", id),
            )
        })
        .collect();
    let table: Vec<(String, Vec<String>, Vec<String>)> = MODEL_SETTINGS
        .iter()
        .map(|(id, row)| {
            (
                id.to_string(),
                row.effort.iter().map(|e| e.to_string()).collect(),
                row.thinking()
                    .iter()
                    .map(|t| t.as_str().to_string())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(declared, table);
}

// ── S2: refusals ─────────────────────────────────────────────────────────────

#[test]
fn disabled_is_refused_on_a_model_that_always_thinks() {
    for model in ["claude-opus-5-5", "claude-fable-5-1", "claude-fable-5"] {
        for settings in [
            thinking("disabled"),
            json!({"thinking": "disabled", "effort": "low"}),
        ] {
            assert_eq!(
                build_with(model, None, settings).map(|_| ()),
                Err(refuse_disabled(model))
            );
        }
    }
    assert_eq!(
        refuse_disabled("claude-opus-5-5"),
        "driver: thinking: disabled is not available on claude-opus-5-5, which always thinks; \
         remove inference.thinking"
    );
}

#[test]
fn disabled_above_effort_high_is_refused_where_the_off_shape_needs_high_or_below() {
    for model in ["claude-haiku-5-5", "claude-opus-5", "claude-sonnet-5-5"] {
        for level in ["xhigh", "max"] {
            assert_eq!(
                build_with(
                    model,
                    None,
                    json!({"thinking": "disabled", "effort": level})
                )
                .map(|_| ()),
                Err(refuse_off_above_high(model, level))
            );
        }
        for level in ["low", "medium", "high"] {
            let body = build_with(
                model,
                None,
                json!({"thinking": "disabled", "effort": level}),
            )
            .unwrap_or_else(|err| panic!("{model} {level}: {err}"));
            assert_eq!(body["output_config"], json!({"effort": level}));
            let off = if model == "claude-sonnet-5-5" {
                "between_tools"
            } else {
                "disabled"
            };
            assert_eq!(body["thinking"], json!({"type": off}), "{model} {level}");
        }
        // On these rows `enabled` takes every level.
        for level in ["xhigh", "max"] {
            build_with(model, None, json!({"thinking": "enabled", "effort": level})).unwrap();
        }
    }
    // Rows whose off-shape takes every level.
    for model in ["claude-sonnet-5", "claude-opus-4-8", "claude-opus-4-6"] {
        let body = build_with(
            model,
            None,
            json!({"thinking": "disabled", "effort": "max"}),
        )
        .unwrap_or_else(|err| panic!("{model}: {err}"));
        assert_eq!(body["thinking"], json!({"type": "disabled"}));
    }
    assert_eq!(
        refuse_off_above_high("claude-opus-5", "max"),
        "driver: thinking: disabled is not available on claude-opus-5 at effort max; \
         claude-opus-5 takes thinking: disabled only at effort high or below — lower \
         inference.effort or remove inference.thinking"
    );
}

#[test]
fn a_setting_is_refused_on_a_model_outside_the_table() {
    let model = "claude-opus-4-1";
    for setting in ["enabled", "disabled"] {
        assert_eq!(
            build_with(model, None, thinking(setting)).map(|_| ()),
            Err(refuse_unlisted("thinking", setting, model))
        );
    }
    assert_eq!(
        build_with(model, None, effort("high")).map(|_| ()),
        Err(refuse_unlisted("effort", "high", model))
    );
    // Thinking is named first when both are set.
    assert_eq!(
        build_with(
            model,
            None,
            json!({"effort": "high", "thinking": "enabled"})
        )
        .map(|_| ()),
        Err(refuse_unlisted("thinking", "enabled", model))
    );
    assert_eq!(
        refuse_unlisted("effort", "high", model),
        "driver: effort high is not available on claude-opus-4-1, which is not in \
         driver-anthropic's model table; remove inference.effort"
    );
    assert_eq!(
        refuse_unlisted("thinking", "enabled", model),
        "driver: thinking enabled is not available on claude-opus-4-1, which is not in \
         driver-anthropic's model table; remove inference.thinking"
    );
}

#[test]
fn a_value_other_than_enabled_or_disabled_is_refused_naming_it() {
    for value in ["adaptive", "Enabled", " disabled"] {
        // Refused on listed and unlisted models alike.
        for model in ["claude-sonnet-5", "claude-opus-4-1"] {
            assert_eq!(
                build_with(model, None, thinking(value)).map(|_| ()),
                Err(format!(
                    "driver: thinking must be enabled or disabled, got \"{value}\""
                ))
            );
        }
    }
    assert_eq!(
        build_with("claude-sonnet-5", None, thinking("adaptive")).map(|_| ()),
        Err(r#"driver: thinking must be enabled or disabled, got "adaptive""#.to_string())
    );
}

#[test]
fn a_thinking_budget_is_refused_on_an_adaptive_row_whatever_thinking_says() {
    assert_eq!(
        build_with(
            "claude-sonnet-5",
            Some(r#"{"thinking_budget_tokens":2048}"#),
            thinking("enabled"),
        )
        .map(|_| ()),
        Err(refuse_budget("claude-sonnet-5"))
    );
    assert_eq!(
        build_with(
            "claude-opus-5-5",
            Some(r#"{"thinking_budget_tokens":2048}"#),
            json!({}),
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
    for model in ["claude-haiku-4-5", "claude-opus-4-1"] {
        let body =
            build_with(model, Some(r#"{"thinking_budget_tokens":2048}"#), json!({})).unwrap();
        assert!(body.get("thinking").is_none(), "{model}: {body}");
    }
    assert_eq!(
        build_with(
            "claude-haiku-4-5",
            Some(r#"{"thinking_budget_tokens":2048}"#),
            thinking("disabled"),
        )
        .unwrap()["thinking"],
        json!({"type": "disabled"})
    );
}

#[test]
fn each_moved_config_key_is_refused_naming_its_manifest_field() {
    for (config, key, field) in [
        (
            r#"{"thinking":"enabled"}"#,
            "thinking",
            "inference.thinking",
        ),
        (
            r#"{"reasoning_effort":"high"}"#,
            "reasoning_effort",
            "inference.effort",
        ),
    ] {
        assert_eq!(
            build_with("claude-sonnet-5", Some(config), json!({})).map(|_| ()),
            Err(format!(
                "driver: inference.driver.config key {key} is not read; set {field} in the \
                 capsule's murmur.yaml instead"
            ))
        );
    }
}

#[test]
fn an_unknown_config_key_and_a_config_that_is_not_an_object_are_refused() {
    assert_eq!(
        build_with(
            "claude-sonnet-5",
            Some(r#"{"store":true,"top_k":3}"#),
            json!({})
        )
        .map(|_| ()),
        Err(
            "driver: unrecognised inference.driver.config key(s): store, top_k. Accepted keys: \
             beta_features, thinking_budget_tokens"
                .to_string()
        )
    );
    assert_eq!(
        build_with("claude-sonnet-5", Some("[]"), json!({})).map(|_| ()),
        Err("driver: inference.driver.config must be a JSON object".to_string())
    );
    let not_json = build_with("claude-sonnet-5", Some("not json"), json!({})).unwrap_err();
    assert!(
        not_json.starts_with("driver: inference.driver.config is not valid JSON: "),
        "{not_json}"
    );
}

#[test]
fn a_config_refusal_comes_before_a_settings_refusal() {
    assert_eq!(
        build_with(
            "claude-opus-5-5",
            Some(r#"{"thinking":"enabled"}"#),
            thinking("disabled"),
        )
        .map(|_| ()),
        Err(
            "driver: inference.driver.config key thinking is not read; set inference.thinking \
             in the capsule's murmur.yaml instead"
                .to_string()
        )
    );
    assert_eq!(
        build_with("claude-opus-4-1", Some(r#"{"x":1}"#), effort("high")).map(|_| ()),
        Err(
            "driver: unrecognised inference.driver.config key(s): x. Accepted keys: \
             beta_features, thinking_budget_tokens"
                .to_string()
        )
    );
}

#[test]
fn a_thinking_refusal_comes_before_any_other_failure_of_the_request() {
    // The `system` role fails translation; the thinking refusal is reported instead.
    let raw = |settings: Value| {
        request_with(
            "claude-opus-5-5",
            8192,
            json!([{"role": "system", "content": [{"type": "text", "text": "x"}]}]),
            json!({}),
            settings,
        )
    };
    assert_eq!(
        build_provider_body(&raw(thinking("disabled")), None, None).map(|_| ()),
        Err(refuse_disabled("claude-opus-5-5"))
    );
    assert_eq!(
        build_provider_body(&raw(json!({})), None, None).map(|_| ()),
        Err("driver: unsupported message role 'system'".to_string())
    );
}
