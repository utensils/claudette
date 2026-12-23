use std::sync::{Arc, Mutex};

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind, AgentBackendModel};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::super::gateway_translate::*;
use super::*;

fn backend(id: &str, base_url: Option<String>) -> AgentBackendConfig {
    AgentBackendConfig {
        id: id.to_string(),
        label: "Test OpenAI".to_string(),
        enabled: true,
        base_url,
        manual_models: vec![AgentBackendModel {
            id: "gpt-test".to_string(),
            label: "GPT Test".to_string(),
            context_window_tokens: 0,
            discovered: false,
        }],
        ..AgentBackendConfig::builtin_openai_api()
    }
}

fn anthropic_req() -> Value {
    json!({
        "model": "gpt-test",
        "max_tokens": 1024,
        "system": [{"type": "text", "text": "Be brief."}],
        "tools": [{
            "name": "Read",
            "description": "Read a file",
            "input_schema": {"type": "object", "properties": {"path": {"type": "string"}}},
        }],
        "tool_choice": {"type": "auto"},
        "messages": [
            {"role": "user", "content": [
                {"type": "text", "text": "look at this"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}},
            ]},
            {"role": "assistant", "content": [
                {"type": "text", "text": "Reading."},
                {"type": "tool_use", "id": "toolu_1", "name": "Read", "input": {"path": "a.rs"}},
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": [
                    {"type": "text", "text": "fn main() {}"},
                    {"type": "image", "source": {"type": "url", "url": "https://x/y.png"}},
                ]},
                {"type": "text", "text": "now explain"},
            ]},
        ],
    })
}

// ---------------------------------------------------------------------------
// Request translation
// ---------------------------------------------------------------------------

#[test]
fn responses_request_carries_system_tools_images_and_tool_round_trip() {
    let out = responses_request(&anthropic_req(), "gpt-test", true);
    assert_eq!(out["model"], "gpt-test");
    assert_eq!(out["instructions"], "Be brief.");
    assert_eq!(out["max_output_tokens"], 1024);
    assert_eq!(out["stream"], true);
    assert_eq!(out["tool_choice"], "auto");
    assert_eq!(out["tools"][0]["type"], "function");
    assert_eq!(out["tools"][0]["name"], "Read");
    assert_eq!(
        out["tools"][0]["parameters"]["properties"]["path"]["type"],
        "string"
    );
    let input = out["input"].as_array().unwrap();
    // user(text+image), assistant text, function_call, function_call_output,
    // user(tool-result image + text).
    assert_eq!(input.len(), 5, "{input:#?}");
    assert_eq!(input[0]["role"], "user");
    assert_eq!(input[0]["content"][0]["type"], "input_text");
    assert_eq!(
        input[0]["content"][1]["image_url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(input[1]["content"][0]["type"], "output_text");
    assert_eq!(input[1]["content"][0]["text"], "Reading.");
    assert_eq!(input[2]["type"], "function_call");
    assert_eq!(input[2]["call_id"], "toolu_1");
    let args: Value = serde_json::from_str(input[2]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args, json!({"path": "a.rs"}));
    assert_eq!(input[3]["type"], "function_call_output");
    assert_eq!(input[3]["call_id"], "toolu_1");
    assert_eq!(input[3]["output"], "fn main() {}");
    assert_eq!(input[4]["content"][0]["image_url"], "https://x/y.png");
    assert_eq!(input[4]["content"][1]["text"], "now explain");
}

#[test]
fn chat_request_maps_roles_tool_calls_and_tool_messages() {
    let mut req = anthropic_req();
    req["tool_choice"] = json!({"type": "tool", "name": "Read"});
    req["stop_sequences"] = json!(["END"]);
    let out = chat_request(&req, "gpt-test", true);
    assert_eq!(out["stream_options"]["include_usage"], true);
    assert_eq!(out["max_tokens"], 1024);
    assert_eq!(out["stop"], json!(["END"]));
    assert_eq!(out["tool_choice"]["function"]["name"], "Read");
    assert_eq!(out["tools"][0]["function"]["name"], "Read");
    let msgs = out["messages"].as_array().unwrap();
    assert_eq!(msgs[0], json!({"role": "system", "content": "Be brief."}));
    assert_eq!(
        msgs[1]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(msgs[2]["role"], "assistant");
    assert_eq!(msgs[2]["content"], "Reading.");
    assert_eq!(msgs[2]["tool_calls"][0]["id"], "toolu_1");
    assert_eq!(msgs[2]["tool_calls"][0]["function"]["name"], "Read");
    assert_eq!(msgs[3]["role"], "tool");
    assert_eq!(msgs[3]["tool_call_id"], "toolu_1");
    assert_eq!(msgs[3]["content"], "fn main() {}");
    // The tool result's image and the trailing text share one user message.
    assert_eq!(msgs[4]["content"][0]["type"], "image_url");
    assert_eq!(msgs[4]["content"][1]["text"], "now explain");
}

#[test]
fn plain_string_content_and_error_tool_results() {
    let req = json!({
        "messages": [
            {"role": "user", "content": "hi"},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "boom", "is_error": true}]},
        ],
    });
    let chat = chat_request(&req, "m", false);
    assert_eq!(
        chat["messages"][0],
        json!({"role": "user", "content": "hi"})
    );
    assert_eq!(chat["messages"][1]["content"], "Error: boom");
    assert!(chat.get("stream").is_none());
    let resp = responses_request(&req, "m", false);
    assert!(resp.get("instructions").is_none());
    assert!(resp.get("tools").is_none());
    assert_eq!(resp["input"][1]["output"], "Error: boom");
}

#[test]
fn model_resolution_maps_claude_aliases_to_the_backend_model() {
    let mut cfg = backend("m", None);
    cfg.default_model = Some("gpt-default".into());
    assert_eq!(
        request_model(&cfg, &json!({"model": "gpt-test"})).unwrap(),
        "gpt-test"
    );
    assert_eq!(
        request_model(&cfg, &json!({"model": "claude-haiku-4-5"})).unwrap(),
        "gpt-default"
    );
    assert_eq!(
        request_model(&cfg, &json!({"model": "sonnet[1m]"})).unwrap(),
        "gpt-default"
    );
    assert_eq!(
        request_model(&cfg, &json!({"model": "llama3"})).unwrap(),
        "llama3"
    );
    cfg.default_model = None;
    assert_eq!(
        request_model(&cfg, &json!({"model": "opus"})).unwrap(),
        "gpt-test"
    );
}

#[test]
fn preflight_rejects_requests_over_the_known_context_window() {
    let mut cfg = backend("p", None);
    cfg.manual_models[0].context_window_tokens = 10;
    let big = json!({"input": "x".repeat(400)});
    let err = preflight_context(&cfg, "gpt-test", &big).unwrap();
    assert_eq!(err.status, 400);
    assert!(preflight_context(&cfg, "other", &big).is_none());
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[test]
fn upstream_errors_keep_4xx_and_demote_permanent_5xx() {
    let e = GatewayError::from_upstream(429, r#"{"error":{"message":"slow down"}}"#);
    assert_eq!((e.status, e.message.as_str()), (429, "slow down"));
    assert_eq!(e.envelope()["error"]["type"], "rate_limit_error");
    let e = GatewayError::from_upstream(500, r#"{"error":{"message":"context length exceeded"}}"#);
    assert_eq!(e.status, 400);
    let e = GatewayError::from_upstream(503, "");
    assert_eq!(e.status, 502);
    assert!(e.message.contains("no body"));
    assert_eq!(e.envelope()["type"], "error");
    assert_eq!(e.envelope()["error"]["type"], "api_error");
    let long = "é".repeat(600);
    assert!(truncate_for_error(&long).contains("truncated"));
}

// ---------------------------------------------------------------------------
// Non-streaming responses
// ---------------------------------------------------------------------------

#[test]
fn responses_message_translates_text_tool_calls_and_usage() {
    let value = json!({
        "id": "resp_1",
        "output": [
            {"type": "reasoning", "summary": []},
            {"type": "message", "content": [{"type": "output_text", "text": "Hello"}]},
            {"type": "function_call", "call_id": "call_9", "name": "Read", "arguments": "{\"path\":\"x\"}"},
        ],
        "usage": {"input_tokens": 100, "output_tokens": 7, "input_tokens_details": {"cached_tokens": 40}},
    });
    let msg = message_from_responses("gpt-test", &value);
    assert_eq!(msg["id"], "msg_resp_1");
    assert_eq!(msg["model"], "gpt-test");
    assert_eq!(msg["content"][0], json!({"type": "text", "text": "Hello"}));
    assert_eq!(msg["content"][1]["type"], "tool_use");
    assert_eq!(msg["content"][1]["id"], "call_9");
    assert_eq!(msg["content"][1]["input"], json!({"path": "x"}));
    assert_eq!(msg["stop_reason"], "tool_use");
    assert_eq!(msg["usage"]["input_tokens"], 60);
    assert_eq!(msg["usage"]["cache_read_input_tokens"], 40);
    assert_eq!(msg["usage"]["output_tokens"], 7);

    let capped = json!({"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}, "output_text": "partial"});
    let msg = message_from_responses("m", &capped);
    assert_eq!(msg["stop_reason"], "max_tokens");
    assert_eq!(msg["content"][0]["text"], "partial");
}

#[test]
fn chat_message_translates_tool_calls_and_finish_reasons() {
    let value = json!({
        "id": "chatcmpl-1",
        "choices": [{"message": {"content": null, "tool_calls": [
            {"id": "c1", "type": "function", "function": {"name": "Bash", "arguments": "{\"cmd\":\"ls\"}"}},
        ]}, "finish_reason": "tool_calls"}],
        "usage": {"prompt_tokens": 12, "completion_tokens": 3},
    });
    let msg = message_from_chat("m", &value);
    assert_eq!(msg["content"].as_array().unwrap().len(), 1);
    assert_eq!(msg["content"][0]["name"], "Bash");
    assert_eq!(msg["content"][0]["input"]["cmd"], "ls");
    assert_eq!(msg["stop_reason"], "tool_use");
    assert_eq!(msg["usage"]["input_tokens"], 12);
    let value = json!({"choices": [{"message": {"content": "cut"}, "finish_reason": "length"}]});
    let msg = message_from_chat("m", &value);
    assert_eq!(msg["stop_reason"], "max_tokens");
    assert_eq!(msg["content"][0]["text"], "cut");
    // An empty reply still carries one (empty) text block.
    let msg = message_from_chat("m", &json!({"choices": []}));
    assert_eq!(msg["content"][0], json!({"type": "text", "text": ""}));
}

// ---------------------------------------------------------------------------
// Streaming
// ---------------------------------------------------------------------------

fn sse(events: &[Value]) -> String {
    events.iter().map(|e| format!("data: {e}\n\n")).collect()
}

fn responses_stream() -> String {
    sse(&[
        json!({"type": "response.created", "response": {"id": "resp_s"}}),
        json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "message"}}),
        json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Hel"}),
        json!({"type": "response.output_text.delta", "output_index": 0, "delta": "lo"}),
        json!({"type": "response.output_item.added", "output_index": 1, "item": {"type": "function_call", "call_id": "call_1", "name": "Read", "arguments": ""}}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 1, "delta": "{\"pa"}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 1, "delta": "th\":\"a\"}"}),
        json!({"type": "response.output_item.done", "output_index": 1, "item": {"type": "function_call", "call_id": "call_1", "name": "Read", "arguments": "{\"path\":\"a\"}"}}),
        json!({"type": "response.completed", "response": {"id": "resp_s", "usage": {"input_tokens": 20, "output_tokens": 5}}}),
    ])
}

fn translate_all(upstream: Upstream, body: &str, split: usize) -> Vec<Value> {
    let mut parser = SseParser::default();
    let mut tr = StreamTranslator::new(upstream, "gpt-test");
    let mut out = Vec::new();
    for piece in body.as_bytes().chunks(split) {
        for data in parser.push(piece) {
            out.extend(tr.push(&data).unwrap());
        }
    }
    if let Some(data) = parser.finish() {
        out.extend(tr.push(&data).unwrap());
    }
    tr.finish(&mut out).unwrap();
    out
}

fn kinds(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["type"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn responses_stream_translates_text_streamed_tool_args_usage_and_stop() {
    // Odd chunk size: events straddle network reads.
    let events = translate_all(Upstream::Responses, &responses_stream(), 7);
    assert_eq!(
        kinds(&events),
        [
            "message_start",
            "content_block_start",
            "content_block_delta",
            "content_block_delta",
            "content_block_stop",
            "content_block_start",
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop",
        ]
    );
    assert_eq!(events[0]["message"]["id"], "msg_resp_s");
    assert_eq!(events[5]["content_block"]["type"], "tool_use");
    assert_eq!(events[5]["content_block"]["id"], "call_1");
    assert_eq!(events[6]["delta"]["type"], "input_json_delta");
    assert_eq!(events[6]["delta"]["partial_json"], "{\"path\":\"a\"}");
    // `output_item.done` does not repeat arguments that were streamed.
    assert_eq!(events[8]["delta"]["stop_reason"], "tool_use");
    assert_eq!(events[8]["usage"]["input_tokens"], 20);
    assert_eq!(events[8]["usage"]["output_tokens"], 5);
    let msg = fold_events(&events);
    assert_eq!(msg["content"][0]["text"], "Hello");
    assert_eq!(msg["content"][1]["input"], json!({"path": "a"}));
}

#[test]
fn responses_stream_sends_whole_arguments_when_no_deltas_arrive() {
    let body = sse(&[
        json!({"type": "response.output_item.done", "output_index": 0, "item": {"type": "function_call", "call_id": "c", "name": "Glob", "arguments": "{\"p\":1}"}}),
        json!({"type": "response.completed", "response": {}}),
    ]);
    let events = translate_all(Upstream::Responses, &body, 4096);
    let msg = fold_events(&events);
    assert_eq!(msg["content"][0]["name"], "Glob");
    assert_eq!(msg["content"][0]["input"], json!({"p": 1}));
    assert_eq!(msg["stop_reason"], "tool_use");
}

#[test]
fn responses_stream_failure_is_an_error() {
    let mut tr = StreamTranslator::new(Upstream::Responses, "m");
    let err = tr
        .push(
            &json!({"type": "response.failed", "response": {"error": {"message": "quota"}}})
                .to_string(),
        )
        .unwrap_err();
    assert_eq!(err.message, "quota");
    assert_eq!(err.envelope()["type"], "error");
}

#[test]
fn chat_stream_translates_text_tool_calls_usage_and_done() {
    let body = sse(&[
        json!({"id": "chatcmpl-9", "choices": [{"delta": {"role": "assistant", "content": ""}}]}),
        json!({"id": "chatcmpl-9", "choices": [{"delta": {"content": "On it"}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_a", "function": {"name": "Bash", "arguments": ""}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": "{\"cmd\":"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "function": {"arguments": "\"ls\"}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 1, "id": "call_b", "function": {"name": "Read", "arguments": "{}"}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
        json!({"choices": [], "usage": {"prompt_tokens": 30, "completion_tokens": 9, "prompt_tokens_details": {"cached_tokens": 10}}}),
    ]) + "data: [DONE]\n\n";
    let events = translate_all(Upstream::ChatCompletions, &body, 13);
    assert_eq!(events[0]["message"]["id"], "msg_chatcmpl-9");
    assert_eq!(kinds(&events).last().unwrap(), "message_stop");
    assert_eq!(
        kinds(&events)
            .iter()
            .filter(|k| *k == "message_stop")
            .count(),
        1
    );
    let msg = fold_events(&events);
    assert_eq!(msg["content"][0]["text"], "On it");
    assert_eq!(msg["content"][1]["id"], "call_a");
    assert_eq!(msg["content"][1]["input"], json!({"cmd": "ls"}));
    assert_eq!(msg["content"][2]["name"], "Read");
    assert_eq!(msg["stop_reason"], "tool_use");
    // The usage chunk follows finish_reason; [DONE] closes the message.
    assert_eq!(msg["usage"]["input_tokens"], 20);
    assert_eq!(msg["usage"]["cache_read_input_tokens"], 10);
    assert_eq!(msg["usage"]["output_tokens"], 9);
}

fn tc(index: u64, id: Option<&str>, name: Option<&str>, args: &str) -> Value {
    let mut call = json!({"index": index, "function": {"arguments": args}});
    if let Some(id) = id {
        call["id"] = json!(id);
    }
    if let Some(name) = name {
        call["function"]["name"] = json!(name);
    }
    json!({"choices": [{"delta": {"tool_calls": [call]}}]})
}

/// Asserts blocks are strictly sequential (start, deltas, stop, never
/// interleaved) with indices 0..n, and returns the tool_use blocks as
/// (index, id, name, concatenated partial_json).
fn tool_blocks(events: &[Value]) -> Vec<(u64, String, String, String)> {
    let mut open: Option<u64> = None;
    let mut next = 0;
    let mut out = Vec::new();
    for e in events {
        let i = e["index"].as_u64();
        match e["type"].as_str().unwrap() {
            "content_block_start" => {
                assert!(open.is_none(), "block opened while another is open");
                assert_eq!(i, Some(next));
                next += 1;
                open = i;
                let b = &e["content_block"];
                if b["type"] == "tool_use" {
                    assert_eq!(b["input"], json!({}));
                    out.push((
                        i.unwrap(),
                        b["id"].as_str().unwrap().to_string(),
                        b["name"].as_str().unwrap().to_string(),
                        String::new(),
                    ));
                }
            }
            "content_block_delta" => {
                assert_eq!(open, i, "delta for a block that is not open");
                if let Some(p) = e["delta"]["partial_json"].as_str() {
                    out.last_mut().unwrap().3.push_str(p);
                }
            }
            "content_block_stop" => {
                assert_eq!(open, i);
                open = None;
            }
            _ => {}
        }
    }
    assert!(open.is_none());
    out
}

#[test]
fn chat_stream_interleaved_parallel_tool_calls_keep_full_args() {
    let body = sse(&[
        tc(0, Some("call_a"), Some("Bash"), ""),
        tc(1, Some("call_b"), Some("Read"), ""),
        tc(0, None, None, "{\"cmd\":"),
        tc(1, None, None, "{\"path\":"),
        tc(0, None, None, "\"ls -la\""),
        tc(1, None, None, "\"/tmp/x\"}"),
        tc(0, None, None, "}"),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]) + "data: [DONE]\n\n";
    for chunk in [1, 7, 4096] {
        let events = translate_all(Upstream::ChatCompletions, &body, chunk);
        let blocks = tool_blocks(&events);
        assert_eq!(
            blocks,
            vec![
                (
                    0,
                    "call_a".into(),
                    "Bash".into(),
                    "{\"cmd\":\"ls -la\"}".into()
                ),
                (
                    1,
                    "call_b".into(),
                    "Read".into(),
                    "{\"path\":\"/tmp/x\"}".into()
                ),
            ]
        );
        let msg = fold_events(&events);
        assert_eq!(msg["content"][0]["input"], json!({"cmd": "ls -la"}));
        assert_eq!(msg["content"][1]["input"], json!({"path": "/tmp/x"}));
        assert_eq!(msg["stop_reason"], "tool_use");
    }
}

#[test]
fn chat_stream_three_calls_and_late_id_name_and_text_first() {
    let body = sse(&[
        json!({"id": "c1", "choices": [{"delta": {"content": "Working"}}]}),
        tc(2, Some("call_c"), Some("C"), "{\"c\""),
        tc(0, None, None, "{\"a\":"),
        tc(1, Some("call_b"), Some("B"), "{\"b\":2"),
        tc(0, Some("call_a"), Some("A"), "1}"),
        tc(2, None, None, ":3}"),
        tc(1, None, None, "}"),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]) + "data: [DONE]\n\n";
    let events = translate_all(Upstream::ChatCompletions, &body, 4096);
    let blocks = tool_blocks(&events);
    assert_eq!(
        blocks,
        vec![
            (1, "call_a".into(), "A".into(), "{\"a\":1}".into()),
            (2, "call_b".into(), "B".into(), "{\"b\":2}".into()),
            (3, "call_c".into(), "C".into(), "{\"c\":3}".into()),
        ]
    );
    let msg = fold_events(&events);
    assert_eq!(msg["content"][0]["type"], "text");
    assert_eq!(msg["content"][0]["text"], "Working");
    assert_eq!(msg["content"][3]["input"], json!({"c": 3}));
    assert_eq!(msg["stop_reason"], "tool_use");
    assert_eq!(kinds(&events).last().unwrap(), "message_stop");
}

#[test]
fn chat_stream_length_stop_and_empty_stream() {
    let body = sse(&[json!({"choices": [{"delta": {"content": "x"}, "finish_reason": "length"}]})]);
    let msg = fold_events(&translate_all(Upstream::ChatCompletions, &body, 4096));
    assert_eq!(msg["stop_reason"], "max_tokens");
    let events = translate_all(Upstream::ChatCompletions, "", 1);
    assert_eq!(
        kinds(&events),
        ["message_start", "message_delta", "message_stop"]
    );
}

#[test]
fn sse_parser_handles_crlf_multiline_and_unterminated_tail() {
    let mut p = SseParser::default();
    assert!(p.push(b"event: x\r\ndata: {\"a\":").is_empty());
    assert_eq!(
        p.push(b"1}\r\n\r\n: comment\n\ndata: a\ndata: b\n\n"),
        ["{\"a\":1}", "a\nb"]
    );
    assert!(p.push(b"data: [DONE]").is_empty());
    assert_eq!(p.finish().as_deref(), Some("[DONE]"));
    assert_eq!(
        sse_frame(&json!({"type": "ping"})),
        "event: ping\ndata: {\"type\":\"ping\"}\n\n"
    );
}

// ---------------------------------------------------------------------------
// HTTP plumbing
// ---------------------------------------------------------------------------

fn request(headers: &[(&str, &str)]) -> Request {
    Request {
        method: "POST".into(),
        path: "/v1/messages".into(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: Vec::new(),
    }
}

#[test]
fn local_token_is_required_except_for_health_checks() {
    assert!(auth_matches(
        &request(&[("authorization", "Bearer tok")]),
        "tok"
    ));
    assert!(auth_matches(
        &request(&[("authorization", "bearer tok")]),
        "tok"
    ));
    assert!(auth_matches(&request(&[("x-api-key", "tok")]), "tok"));
    assert!(!auth_matches(
        &request(&[("authorization", "Bearer other")]),
        "tok"
    ));
    assert!(!auth_matches(
        &request(&[("authorization", "Bearer tok extra")]),
        "tok"
    ));
    assert!(!auth_matches(&request(&[]), "tok"));
    assert!(!route_requires_auth("GET", "/health"));
    assert!(!route_requires_auth("HEAD", "/"));
    assert!(route_requires_auth("GET", "/v1/models"));
    assert!(route_requires_auth("POST", "/v1/messages"));
}

#[test]
fn upstream_auth_and_urls() {
    let cfg = backend("u", Some("https://openrouter.ai/api/v1/".into()));
    assert_eq!(
        upstream_url(&cfg, Upstream::Responses),
        "https://openrouter.ai/api/v1/responses"
    );
    let headers = upstream_headers(&cfg, Some("sk-secret"));
    assert!(headers.contains(&("authorization", "Bearer sk-secret".to_string())));
    assert!(headers.iter().any(|(k, _)| *k == "x-title"));
    let plain = backend("u", None);
    assert_eq!(
        upstream_url(&plain, Upstream::ChatCompletions),
        "https://api.openai.com/v1/chat/completions"
    );
    assert!(upstream_headers(&plain, None).is_empty());
}

#[test]
fn chunked_bodies_decode_only_when_complete() {
    assert_eq!(
        decode_chunked(b"4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n")
            .unwrap()
            .unwrap(),
        b"Wikipedia"
    );
    assert!(decode_chunked(b"4\r\nWi").unwrap().is_none());
    assert!(decode_chunked(b"zz\r\n").is_err());
}

#[test]
fn runtime_requires_a_key_for_openai_and_points_claude_at_the_gateway() {
    let cfg = backend("rt-nokey", None);
    assert!(runtime(&cfg, Some("gpt-test"), None).is_err());
    let env = runtime_env(&cfg, "http://127.0.0.1:1", "tok", Some("gpt-test"));
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(get("ANTHROPIC_BASE_URL"), Some("http://127.0.0.1:1"));
    assert_eq!(get("ANTHROPIC_AUTH_TOKEN"), Some("tok"));
    assert_eq!(get("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY"), Some("1"));
    assert_eq!(get("ANTHROPIC_CUSTOM_MODEL_OPTION"), Some("gpt-test"));
    // The upstream key never reaches Claude Code.
    assert!(get("ANTHROPIC_API_KEY").is_none());
}

// ---------------------------------------------------------------------------
// End to end: Claude Code → gateway → fake upstream
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Seen {
    path: String,
    auth: Option<String>,
    body: Value,
}

/// A fake OpenAI endpoint. `respond(path)` returns `(status, content_type, body)`.
async fn fake_upstream(
    respond: fn(&str) -> (u16, &'static str, String),
) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                break;
            };
            let log = log.clone();
            tokio::spawn(async move {
                let Ok(Some(req)) = read_request(&mut s).await else {
                    return;
                };
                log.lock().unwrap().push(Seen {
                    path: req.path.clone(),
                    auth: req.header("authorization").map(str::to_string),
                    body: serde_json::from_slice(&req.body).unwrap_or(Value::Null),
                });
                let (status, ctype, body) = respond(&req.path);
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nConnection: close\r\n\r\n"
                );
                let _ = s.write_all(head.as_bytes()).await;
                // Two writes so the gateway sees a split stream.
                let (a, b) = body.split_at(body.len() / 2);
                let _ = s.write_all(a.as_bytes()).await;
                let _ = s.flush().await;
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                let _ = s.write_all(b.as_bytes()).await;
                let _ = s.shutdown().await;
            });
        }
    });
    (base, seen)
}

/// Send one raw request to the gateway; returns (status, decoded body).
async fn call(
    base: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: &Value,
) -> (u16, String) {
    let addr = base.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "{method} {path}?beta=true HTTP/1.1\r\nHost: x\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..end]).to_string();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let rest = &raw[end + 4..];
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(rest)
            .unwrap()
            .expect("complete chunked body")
    } else {
        rest.to_vec()
    };
    (status, String::from_utf8(body).unwrap())
}

fn parse_sse(body: &str) -> Vec<Value> {
    let mut p = SseParser::default();
    let mut out: Vec<Value> = p
        .push(body.as_bytes())
        .iter()
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();
    if let Some(d) = p.finish() {
        out.push(serde_json::from_str(&d).unwrap());
    }
    out
}

fn stream_req() -> Value {
    json!({"model": "claude-sonnet-4-5", "stream": true, "max_tokens": 64,
           "messages": [{"role": "user", "content": "hi"}]})
}

#[tokio::test]
async fn end_to_end_responses_stream_with_auth_injection() {
    fn respond(path: &str) -> (u16, &'static str, String) {
        assert_eq!(path, "/v1/responses");
        (200, "text/event-stream", responses_stream())
    }
    let (base, seen) = fake_upstream(respond).await;
    let cfg = backend("e2e-responses", Some(base));
    let rt = runtime(&cfg, Some("gpt-test"), Some("sk-upstream".into())).unwrap();
    let url = rt
        .env
        .iter()
        .find(|(k, _)| k == "ANTHROPIC_BASE_URL")
        .unwrap()
        .1
        .clone();
    let token = rt
        .env
        .iter()
        .find(|(k, _)| k == "ANTHROPIC_AUTH_TOKEN")
        .unwrap()
        .1
        .clone();
    assert!(url.starts_with("http://127.0.0.1:"));
    assert_ne!(token, "sk-upstream");

    // Without Claudette's token: rejected before anything goes upstream.
    let (status, body) = call(&url, "POST", "/v1/messages", None, &stream_req()).await;
    assert_eq!(status, 401);
    assert!(body.contains("authentication_error"));
    let (status, _) = call(&url, "POST", "/v1/messages", Some("wrong"), &stream_req()).await;
    assert_eq!(status, 401);
    assert!(seen.lock().unwrap().is_empty());
    // Health needs no token.
    assert_eq!(call(&url, "GET", "/health", None, &json!({})).await.0, 200);

    let (status, body) = call(&url, "POST", "/v1/messages", Some(&token), &stream_req()).await;
    assert_eq!(status, 200);
    let events = parse_sse(&body);
    assert_eq!(events.first().unwrap()["type"], "message_start");
    assert_eq!(events.last().unwrap()["type"], "message_stop");
    let msg = fold_events(&events);
    assert_eq!(msg["content"][0]["text"], "Hello");
    assert_eq!(msg["content"][1]["input"], json!({"path": "a"}));
    assert_eq!(msg["usage"]["output_tokens"], 5);

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].auth.as_deref(), Some("Bearer sk-upstream"));
    // The Claude alias is mapped to the selected backend model.
    assert_eq!(seen[0].body["model"], "gpt-test");
    assert_eq!(seen[0].body["stream"], true);

    // Same config → same server; a different model → a fresh one.
    let again = runtime(&cfg, Some("gpt-test"), Some("sk-upstream".into())).unwrap();
    assert_eq!(again.env, rt.env);
    assert_eq!(again.hash, rt.hash);
    let other = runtime(&cfg, Some("gpt-other"), Some("sk-upstream".into())).unwrap();
    assert_ne!(other.hash, rt.hash);
    let other_token = &other
        .env
        .iter()
        .find(|(k, _)| k == "ANTHROPIC_AUTH_TOKEN")
        .unwrap()
        .1;
    assert_ne!(other_token, &token);
}

#[tokio::test]
async fn end_to_end_falls_back_to_chat_completions_and_lists_models() {
    fn respond(path: &str) -> (u16, &'static str, String) {
        match path {
            "/v1/responses" => (
                404,
                "application/json",
                r#"{"error":{"message":"nope"}}"#.into(),
            ),
            _ => {
                let body = sse(&[
                    json!({"id": "c1", "choices": [{"delta": {"content": "from chat"}}]}),
                    json!({"choices": [{"delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 3, "completion_tokens": 2}}),
                ]) + "data: [DONE]\n\n";
                (200, "text/event-stream", body)
            }
        }
    }
    let (base, seen) = fake_upstream(respond).await;
    let mut cfg = backend("e2e-chat", Some(format!("{base}/v1")));
    cfg.kind = AgentBackendKind::CustomOpenAi;
    let (url, token, _) = ensure(&cfg, Some("k".into()), Some("gpt-test")).unwrap();

    let (status, body) = call(&url, "POST", "/v1/messages", Some(&token), &stream_req()).await;
    assert_eq!(status, 200);
    let msg = fold_events(&parse_sse(&body));
    assert_eq!(msg["content"][0]["text"], "from chat");
    assert_eq!(msg["stop_reason"], "end_turn");
    assert_eq!(msg["usage"]["input_tokens"], 3);
    // Second call goes straight to chat completions.
    call(&url, "POST", "/v1/messages", Some(&token), &stream_req()).await;
    let paths: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.path.clone())
        .collect();
    assert_eq!(
        paths,
        [
            "/v1/responses",
            "/v1/chat/completions",
            "/v1/chat/completions"
        ]
    );
    assert_eq!(seen.lock().unwrap()[1].body["messages"][0]["content"], "hi");

    let (status, body) = call(&url, "GET", "/v1/models", Some(&token), &json!({})).await;
    assert_eq!(status, 200);
    let models: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(models["data"][0]["id"], "gpt-test");
    let (status, body) = call(
        &url,
        "POST",
        "/v1/messages/count_tokens",
        Some(&token),
        &stream_req(),
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains("input_tokens"));
    assert_eq!(
        call(&url, "GET", "/nope", Some(&token), &json!({})).await.0,
        404
    );
}

#[tokio::test]
async fn end_to_end_non_streaming_and_upstream_errors() {
    fn respond(_: &str) -> (u16, &'static str, String) {
        (200, "application/json", json!({
            "id": "resp_n",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "plain"}]}],
            "usage": {"input_tokens": 4, "output_tokens": 1},
        }).to_string())
    }
    let (base, _) = fake_upstream(respond).await;
    let cfg = backend("e2e-plain", Some(base));
    let (url, token, _) = ensure(&cfg, Some("k".into()), None).unwrap();
    let mut req = stream_req();
    req["stream"] = json!(false);
    let (status, body) = call(&url, "POST", "/v1/messages", Some(&token), &req).await;
    assert_eq!(status, 200);
    let msg: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(msg["type"], "message");
    assert_eq!(msg["content"][0]["text"], "plain");
    assert_eq!(msg["usage"]["input_tokens"], 4);

    fn fail(_: &str) -> (u16, &'static str, String) {
        (
            401,
            "application/json",
            r#"{"error":{"message":"bad key"}}"#.into(),
        )
    }
    let (base, _) = fake_upstream(fail).await;
    let cfg = backend("e2e-fail", Some(base));
    let (url, token, _) = ensure(&cfg, Some("k".into()), None).unwrap();
    let (status, body) = call(&url, "POST", "/v1/messages", Some(&token), &stream_req()).await;
    assert_eq!(status, 401);
    let err: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(err["error"]["type"], "authentication_error");
    assert_eq!(err["error"]["message"], "bad key");
}

#[tokio::test]
async fn runtime_for_routes_gateway_backends_through_the_proxy() {
    let cfg = backend("e2e-runtime-for", Some("http://127.0.0.1:9".into()));
    let gates = crate::backend::BackendGates {
        alternative: true,
        codex: true,
        antigravity: true,
    };
    let rt =
        super::super::agent_runtime::runtime_for(&cfg, Some("gpt-test"), Some("k".into()), gates)
            .unwrap();
    assert_eq!(rt.harness, AgentBackendRuntimeHarness::ClaudeCode);
    let base = &rt
        .env
        .iter()
        .find(|(k, _)| k == "ANTHROPIC_BASE_URL")
        .unwrap()
        .1;
    assert!(base.starts_with("http://127.0.0.1:"), "{base}");
    assert_ne!(base, "http://127.0.0.1:9");
}

#[test]
fn responses_interleaved_parallel_tool_calls_keep_all_arguments() {
    let body = sse(&[
        json!({"type": "response.output_item.added", "output_index": 0, "item": {"type": "function_call", "call_id": "c0", "name": "Read", "arguments": ""}}),
        json!({"type": "response.output_item.added", "output_index": 1, "item": {"type": "function_call", "call_id": "c1", "name": "Glob", "arguments": ""}}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0, "delta": "{\"path\":"}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 1, "delta": "{\"pattern\":\"*.rs\"}"}),
        json!({"type": "response.function_call_arguments.delta", "output_index": 0, "delta": "\"lib.rs\"}"}),
        json!({"type": "response.completed", "response": {"id": "resp_par"}}),
    ]);
    let events = translate_all(Upstream::Responses, &body, 32);
    let msg = fold_events(&events);
    assert_eq!(msg["content"][0]["id"], "c0");
    assert_eq!(msg["content"][0]["input"], json!({"path": "lib.rs"}));
    assert_eq!(msg["content"][1]["id"], "c1");
    assert_eq!(msg["content"][1]["input"], json!({"pattern": "*.rs"}));
}

#[test]
fn truncated_tool_call_arguments_fail_on_finish() {
    let mut tr = StreamTranslator::new(Upstream::ChatCompletions, "gpt-test");
    tr.push(
        &json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "Read", "arguments": "{\"path\":"}}]}}]}).to_string(),
    )
    .unwrap();
    // No finish_reason yet -> premature EOF must not be treated as complete.
    assert!(!tr.can_finish_on_eof());
    let mut out = Vec::new();
    assert!(tr.finish(&mut out).is_err());
}

#[test]
fn chat_tool_calls_without_index_do_not_merge_distinct_ids() {
    let body = sse(&[
        json!({"choices": [{"delta": {"tool_calls": [{"id": "c1", "function": {"name": "Read", "arguments": "{\"a\":1}"}}]}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"id": "c2", "function": {"name": "Glob", "arguments": "{\"b\":2}"}}]}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}]}),
    ]);
    let events = translate_all(Upstream::ChatCompletions, &body, 128);
    let msg = fold_events(&events);
    assert_eq!(msg["content"].as_array().unwrap().len(), 2);
    assert_eq!(msg["content"][0]["id"], "c1");
    assert_eq!(msg["content"][1]["id"], "c2");
}

#[tokio::test]
async fn health_probe_ignores_declared_body_without_waiting() {
    let cfg = backend("e2e-health-nobody", Some("http://127.0.0.1:9".into()));
    let (url, _, _) = ensure(&cfg, Some("k".into()), None).unwrap();
    let addr = url.strip_prefix("http://").unwrap();
    let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
    // Declare a 50 MiB body but send zero body bytes — health route must
    // answer immediately without reading the body.
    sock.write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 52428800\r\n\r\n")
        .await
        .unwrap();
    let mut resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(2), sock.read_to_end(&mut resp))
        .await
        .expect("health must answer immediately without reading body")
        .unwrap();
    let text = String::from_utf8_lossy(&resp);
    assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
    assert!(text.contains(r#""ok":true"#), "{text}");
}
