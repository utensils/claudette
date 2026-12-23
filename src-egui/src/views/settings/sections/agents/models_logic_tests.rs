use std::collections::HashMap;

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind, AgentBackendModel};

use super::*;

fn settings(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn model(id: &str) -> AgentBackendModel {
    AgentBackendModel {
        id: id.into(),
        label: String::new(),
        context_window_tokens: 0,
        discovered: true,
    }
}

#[test]
fn reasoning_levels_follow_model_and_variant() {
    assert_eq!(
        reasoning_levels("opus", Variant::Claude),
        ["auto", "low", "medium", "high", "xhigh", "max"]
    );
    assert_eq!(
        reasoning_levels("claude-opus-4-6", Variant::Claude),
        ["auto", "low", "medium", "high", "max"]
    );
    assert_eq!(
        reasoning_levels("haiku", Variant::Claude),
        ["auto", "low", "medium", "high"]
    );
    assert_eq!(
        reasoning_levels("gpt-6", Variant::Codex),
        ["low", "medium", "high", "xhigh"]
    );
    assert_eq!(normalize_level("", "opus", Variant::Claude), "auto");
    assert_eq!(normalize_level("auto", "gpt", Variant::Codex), "high");
    assert_eq!(normalize_level("max", "g", Variant::Antigravity), "xhigh");
    assert_eq!(normalize_level("max", "haiku", Variant::Claude), "high");
    assert_eq!(normalize_level("bogus", "opus", Variant::Claude), "auto");
    assert_eq!(variant_for(Some("codex"), None), Variant::Codex);
    assert_eq!(
        variant_for(Some("x"), Some(AgentBackendKind::Antigravity)),
        Variant::Antigravity
    );
}

#[test]
fn defaults_normalize_for_the_new_model() {
    assert_eq!(
        normalize_defaults("haiku", None, "high", true),
        ("auto".to_string(), false)
    );
    assert_eq!(
        normalize_defaults("claude-opus-5-5", None, "xhigh", true),
        ("xhigh".to_string(), true)
    );
    for id in [
        "opus",
        "sonnet",
        "claude-opus-5-6",
        "claude-sonnet-5-6",
        "claude-sonnet-5-5",
        "claude-sonnet-5",
    ] {
        assert_eq!(
            normalize_defaults(id, None, "xhigh", true),
            ("xhigh".to_string(), false)
        );
        assert!(reasoning_levels(id, Variant::Claude).contains(&"max"));
    }
    assert_eq!(
        normalize_defaults("opus", None, "xhigh", true),
        ("xhigh".to_string(), false)
    );
    let codex = ModelCaps {
        effort: true,
        fast: false,
        variant: Variant::Codex,
    };
    assert_eq!(
        normalize_defaults("gpt-6", Some(codex), "auto", true),
        ("high".to_string(), false)
    );
}

#[test]
fn disabling_alternative_backends_resets_default_and_sessions() {
    let s = settings(&[
        ("default_model", "llama3"),
        ("default_agent_backend", "ollama"),
        ("model:s1", "llama3"),
        ("model_provider:s1", "ollama"),
        ("model:s2", "sonnet"),
        ("model_provider:s3", "codex"),
    ]);
    let plan = plan_alt_disable(&s);
    assert_eq!(
        plan.writes,
        [
            ("default_model".to_string(), "opus".to_string()),
            ("default_agent_backend".into(), "anthropic".into()),
            ("model:s1".into(), "opus".into()),
            ("model_provider:s1".into(), "anthropic".into()),
        ]
    );
    // A Claude default stays put.
    let s = settings(&[("default_model", "sonnet")]);
    assert!(plan_alt_disable(&s).writes.is_empty());
}

#[test]
fn antigravity_and_codex_gate_plans() {
    let s = settings(&[
        ("default_agent_backend", "antigravity"),
        ("model_provider:b", "antigravity"),
        ("model_provider:a", "ollama"),
    ]);
    let plan = plan_antigravity_disable(&s);
    assert_eq!(plan.writes.len(), 4);
    assert!(
        plan.writes
            .contains(&("model_provider:b".into(), "anthropic".into()))
    );

    let s = settings(&[
        ("default_agent_backend", "codex"),
        ("model_provider:x", "codex"),
    ]);
    let off = plan_codex_gate(false, &s, &[]);
    assert!(
        off.writes
            .contains(&("default_model".into(), "opus".into()))
    );
    assert!(off.writes.contains(&("model:x".into(), "opus".into())));

    let mut codex = AgentBackendConfig::builtin_codex_native();
    codex.discovered_models = vec![model("gpt-a"), model("gpt-b")];
    codex.default_model = Some("gpt-b".into());
    let s = settings(&[
        ("model_provider:y", "experimental-codex"),
        ("model:y", "gpt-a"),
        ("model_provider:z", "codex-subscription"),
    ]);
    let on = plan_codex_gate(true, &s, &[codex]);
    assert!(on.writes.contains(&("model:y".into(), "gpt-a".into())));
    assert!(on.writes.contains(&("model:z".into(), "gpt-b".into())));
    assert!(
        on.writes
            .contains(&("model_provider:z".into(), "codex".into()))
    );
}

#[test]
fn visible_cards_follow_the_switches() {
    let all = vec![
        AgentBackendConfig::builtin_anthropic(),
        AgentBackendConfig::builtin_ollama(),
        AgentBackendConfig::builtin_codex_native(),
        AgentBackendConfig::builtin_antigravity(),
    ];
    let ids = |v: Vec<AgentBackendConfig>| v.into_iter().map(|b| b.id).collect::<Vec<_>>();
    assert_eq!(ids(visible_backends(&all, false, true, false)), ["codex"]);
    assert_eq!(
        ids(visible_backends(&all, true, false, true)),
        ["ollama", "antigravity"]
    );
}

#[test]
fn endpoint_form_builds_unique_ids() {
    assert_eq!(normalize_endpoint_url("  "), "");
    assert_eq!(
        normalize_endpoint_url("openrouter.ai/api/v1"),
        "https://openrouter.ai/api/v1"
    );
    assert_eq!(
        normalize_endpoint_url("http://localhost:1234"),
        "http://localhost:1234"
    );
    let existing = vec!["endpoint-openrouter-ai".to_string()];
    let b = build_api_endpoint("openrouter.ai/api/v1", &existing);
    assert_eq!(b.id, "endpoint-openrouter-ai-2");
    assert_eq!(
        b.auth_ref.as_deref(),
        Some("agent-backend:endpoint-openrouter-ai-2")
    );
    assert_eq!(b.kind, AgentBackendKind::OpenAiApi);
    assert_eq!(b.context_window_default, 400_000);
    assert_eq!(
        api_endpoint_id("http://localhost:8080/v1", &[]),
        "endpoint-localhost-8080"
    );
    assert_eq!(api_endpoint_id("garbage", &[]), "endpoint-custom");
}

#[test]
fn endpoints_group_into_one_card_builtin_first() {
    let mut added = AgentBackendConfig::builtin_openai_api();
    added.id = "endpoint-x".into();
    let list = vec![
        AgentBackendConfig::builtin_ollama(),
        added,
        AgentBackendConfig::builtin_openai_api(),
        AgentBackendConfig::builtin_antigravity(),
    ];
    let cards = group_cards(&list);
    assert_eq!(cards.len(), 3);
    match &cards[1] {
        CardItem::Endpoints(e) => {
            assert_eq!(e[0].id, "openai-api");
            assert_eq!(e[1].id, "endpoint-x");
        }
        CardItem::Backend(_) => panic!("expected the endpoints card"),
    }
    let labels = distinct_labels(&list[1..3]);
    assert_eq!(labels["openai-api"], "OpenAI API (2)");
}

#[test]
fn acp_form_parses_args_and_slugs_ids() {
    assert_eq!(parse_acp_args("  acp  --x "), ["acp", "--x"]);
    let b = build_custom_acp(
        " My Agent! ",
        " goose ",
        vec!["acp".into()],
        &["acp-my-agent".into()],
    );
    assert_eq!(b.id, "acp-my-agent-2");
    assert_eq!(b.label, "My Agent!");
    assert_eq!(b.command.as_deref(), Some("goose"));
    assert_eq!(build_custom_acp("!!!", "x", vec![], &[]).id, "acp-agent");
}

#[test]
fn card_model_helpers() {
    let mut b = AgentBackendConfig::builtin_openai_api();
    b.discovered_models = vec![model("a"), model("b"), model("a")];
    b.manual_models = vec![model("custom")];
    b.hidden_models = vec!["b".into()];
    assert_eq!(count_models(&b), 3);
    let curated: Vec<String> = curated_models(&b).into_iter().map(|(id, _)| id).collect();
    assert_eq!(curated, ["custom", "a"]);
    b.default_model = Some("b".into());
    assert_eq!(curated_models(&b).len(), 3, "the default is always listed");
    let m = manual_models_from_text("x, y ,, z", 1000);
    assert_eq!(m.len(), 3);
    assert_eq!(m[1].id, "y");
    assert_eq!(m[1].context_window_tokens, 1000);
    assert!(
        !protocol_is_selectable(&b),
        "the official base has one protocol"
    );
    b.base_url = Some("http://localhost:1234/v1".into());
    assert!(protocol_is_selectable(&b));
    b.base_url = None;
    assert!(protocol_is_selectable(&b), "a blank base is selectable");
    b.kind = AgentBackendKind::Ollama;
    assert!(!protocol_is_selectable(&b));
}

#[test]
fn naming_options_keep_the_saved_value() {
    let claude = vec![("haiku".to_string(), "Haiku 4.5".to_string())];
    let anthropic = AgentBackendConfig::builtin_anthropic();
    let opts = naming_options(&anthropic, "claude-custom", &claude);
    assert_eq!(opts[0], ("haiku".to_string(), "Haiku 4.5".to_string()));
    assert_eq!(opts[1].0, "claude-custom");
    assert_eq!(
        auto_naming_model(&anthropic, &claude).as_deref(),
        Some("Haiku 4.5")
    );
    assert_eq!(
        auto_naming_model(&AgentBackendConfig::builtin_ollama(), &claude),
        None
    );
}

#[test]
fn model_checklist_select_add_remove() {
    let mut b = AgentBackendConfig::builtin_openai_api();
    b.discovered_models = vec![model("a"), model("b")];
    b.default_model = Some("a".into());
    let all = vec!["a".to_string(), "b".to_string()];
    b.hidden_models = set_models_selected(&b, &all, false);
    assert_eq!(b.hidden_models, ["b"], "the default is never hidden");
    add_custom_models(&mut b, "c, b,\nc");
    let rows = model_rows(&b);
    assert_eq!(rows[0].id, "c");
    assert!(rows[0].custom && rows[0].selected);
    assert!(
        rows.iter().find(|r| r.id == "b").unwrap().selected,
        "typed ids are checked"
    );
    assert_eq!(filter_rows(&rows, "C", false).len(), 1);
    remove_custom_model(&mut b, "c");
    assert!(b.manual_models.is_empty());
    b.hidden_models = set_models_selected(&b, &["b".into()], false);
    assert_eq!(filter_rows(&model_rows(&b), "", true).len(), 1);
}
