//! The display name of the OpenAI API card.
//!
//! The card can be pointed at any compatible endpoint, and one that is not
//! OpenAI should not be listed as "OpenAI API" in Settings and in the chat
//! model picker. So while the user has not chosen a name, the card is named
//! after the endpoint's host, and the name follows the Base URL.
//!
//! No flag records "the user renamed this": a label counts as automatic
//! while it is still the built-in default or the name derived from the
//! card's current Base URL. Anything else is the user's and is left alone.

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};

use super::discovery::is_official_openai_base;

/// The card's built-in name, kept for OpenAI's own API.
pub(super) const DEFAULT_OPENAI_API_LABEL: &str = "OpenAI API";

/// The automatic name for a card pointed at `base_url`: the built-in name
/// for OpenAI itself (or a URL with no usable host), otherwise the host
/// without a leading `api.` / `www.`, plus the port when one is given.
pub(super) fn endpoint_label(base_url: Option<&str>) -> String {
    if is_official_openai_base(base_url) {
        return DEFAULT_OPENAI_API_LABEL.to_string();
    }
    let Some(url) = base_url.and_then(|base| reqwest::Url::parse(base.trim()).ok()) else {
        return DEFAULT_OPENAI_API_LABEL.to_string();
    };
    let Some(host) = url.host_str().filter(|host| !host.is_empty()) else {
        return DEFAULT_OPENAI_API_LABEL.to_string();
    };
    let host = host.to_ascii_lowercase();
    let name = host
        .strip_prefix("api.")
        .or_else(|| host.strip_prefix("www."))
        .filter(|rest| rest.contains('.'))
        .unwrap_or(&host);
    match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_string(),
    }
}

/// Name a card that still carries the built-in name after its endpoint.
/// Runs on every load and save, so a card set up before automatic names
/// existed picks one up, and a cleared name falls back to the automatic one.
pub(super) fn apply_automatic_label(backend: &mut AgentBackendConfig) {
    if backend.kind == AgentBackendKind::OpenAiApi && backend.label == DEFAULT_OPENAI_API_LABEL {
        backend.label = endpoint_label(backend.base_url.as_deref());
    }
}

/// Keep an automatic name in step with a Base URL edit. `incoming` is the
/// card being saved and `existing` what is stored: when the incoming label
/// is still the name derived from the stored URL, the user has not renamed
/// the card, so it is re-derived for the new URL.
pub(super) fn follow_base_url(
    existing: Option<&AgentBackendConfig>,
    incoming: &mut AgentBackendConfig,
) {
    if incoming.kind != AgentBackendKind::OpenAiApi {
        return;
    }
    let Some(existing) = existing else {
        return;
    };
    if incoming.label == endpoint_label(existing.base_url.as_deref()) {
        incoming.label = endpoint_label(incoming.base_url.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::super::api_protocol::detects_api_protocol;
    use super::super::config::{load_backend_configs, save_backend_configs};
    use super::*;
    use claudette::db::Database;

    fn card(base_url: &str, label: &str) -> AgentBackendConfig {
        let mut backend = AgentBackendConfig::builtin_openai_api();
        backend.base_url = Some(base_url.to_string());
        backend.label = label.to_string();
        backend
    }

    #[test]
    fn added_endpoints_are_stored_beside_the_builtin_one() {
        // Users can add any number of API endpoint cards. Each is an
        // `OpenAiApi` backend under its own id, next to the built-in
        // `openai-api`, and must survive a save/load round trip as itself.
        let db = Database::open_in_memory().expect("test db should open");
        let mut backends = load_backend_configs(&db).expect("defaults load");
        for (id, base_url) in [
            ("endpoint-refracthub-com", "https://refracthub.com/v1"),
            ("endpoint-openrouter-ai", "https://openrouter.ai/api/v1"),
        ] {
            let mut added = AgentBackendConfig::builtin_openai_api();
            added.id = id.to_string();
            added.base_url = Some(base_url.to_string());
            added.enabled = true;
            added.hidden_models = vec![format!("hidden-on-{id}")];
            backends.push(added);
        }
        save_backend_configs(&db, &backends).expect("save should succeed");

        let loaded = load_backend_configs(&db).expect("reload");
        let endpoint = |id: &str| {
            loaded
                .iter()
                .find(|backend| backend.id == id)
                .unwrap_or_else(|| panic!("{id} should be stored"))
        };
        // The built-in card is untouched and still OpenAI's.
        let builtin = endpoint("openai-api");
        assert_eq!(builtin.label, DEFAULT_OPENAI_API_LABEL);
        assert!(!detects_api_protocol(builtin));
        assert!(builtin.hidden_models.is_empty());

        // Each added card keeps its own URL and settings, gets its own
        // host-derived name, and is probed for its protocol.
        let refract = endpoint("endpoint-refracthub-com");
        assert_eq!(refract.kind, AgentBackendKind::OpenAiApi);
        assert_eq!(refract.label, "refracthub.com");
        assert_eq!(
            refract.base_url.as_deref(),
            Some("https://refracthub.com/v1")
        );
        assert_eq!(
            refract.hidden_models,
            vec!["hidden-on-endpoint-refracthub-com"]
        );
        assert!(refract.enabled);
        assert!(detects_api_protocol(refract));

        let openrouter = endpoint("endpoint-openrouter-ai");
        assert_eq!(openrouter.label, "openrouter.ai");
        assert_eq!(
            openrouter.hidden_models,
            vec!["hidden-on-endpoint-openrouter-ai"]
        );
        assert_eq!(
            loaded
                .iter()
                .filter(|backend| backend.kind == AgentBackendKind::OpenAiApi)
                .count(),
            3
        );
    }

    #[test]
    fn endpoints_are_named_after_their_host() {
        assert_eq!(
            endpoint_label(Some("https://refracthub.com/v1")),
            "refracthub.com"
        );
        assert_eq!(
            endpoint_label(Some("https://openrouter.ai/api/v1")),
            "openrouter.ai"
        );
        assert_eq!(
            endpoint_label(Some("https://api.example.com/v1")),
            "example.com"
        );
        assert_eq!(
            endpoint_label(Some("https://WWW.Example.com")),
            "example.com"
        );
        assert_eq!(
            endpoint_label(Some("http://localhost:4000/v1")),
            "localhost:4000"
        );
        assert_eq!(
            endpoint_label(Some("http://10.0.0.5:8080")),
            "10.0.0.5:8080"
        );
        // A bare `api.` host would leave nothing recognisable once stripped.
        assert_eq!(endpoint_label(Some("http://api.internal")), "api.internal");
    }

    #[test]
    fn openai_itself_and_unusable_urls_keep_the_builtin_name() {
        for base in [
            None,
            Some(""),
            Some("https://api.openai.com"),
            Some("https://api.openai.com/v1"),
            Some("not a url"),
            Some("example.com/v1"),
        ] {
            assert_eq!(endpoint_label(base), DEFAULT_OPENAI_API_LABEL, "{base:?}");
        }
    }

    #[test]
    fn a_card_with_the_builtin_name_is_named_after_its_endpoint() {
        let mut compatible = card("https://refracthub.com/v1", DEFAULT_OPENAI_API_LABEL);
        apply_automatic_label(&mut compatible);
        assert_eq!(compatible.label, "refracthub.com");

        let mut official = card("https://api.openai.com", DEFAULT_OPENAI_API_LABEL);
        apply_automatic_label(&mut official);
        assert_eq!(official.label, DEFAULT_OPENAI_API_LABEL);

        // A name the user chose is theirs.
        let mut renamed = card("https://refracthub.com/v1", "Work gateway");
        apply_automatic_label(&mut renamed);
        assert_eq!(renamed.label, "Work gateway");

        // Other kinds are never renamed, whatever their label says.
        let mut ollama = AgentBackendConfig::builtin_ollama();
        ollama.label = DEFAULT_OPENAI_API_LABEL.to_string();
        apply_automatic_label(&mut ollama);
        assert_eq!(ollama.label, DEFAULT_OPENAI_API_LABEL);
    }

    #[test]
    fn an_automatic_name_follows_the_base_url_and_a_chosen_one_does_not() {
        let stored = card("https://refracthub.com/v1", "refracthub.com");

        // The URL changed and the name was not touched: it follows.
        let mut moved = card("https://openrouter.ai/api/v1", "refracthub.com");
        follow_base_url(Some(&stored), &mut moved);
        assert_eq!(moved.label, "openrouter.ai");

        // Back to OpenAI: the built-in name returns.
        let mut official = card("https://api.openai.com", "refracthub.com");
        follow_base_url(Some(&stored), &mut official);
        assert_eq!(official.label, DEFAULT_OPENAI_API_LABEL);

        // The user typed a name in the same save: it wins.
        let mut renamed = card("https://openrouter.ai/api/v1", "Work gateway");
        follow_base_url(Some(&stored), &mut renamed);
        assert_eq!(renamed.label, "Work gateway");

        // And a name chosen earlier survives later URL edits.
        let chosen = card("https://refracthub.com/v1", "Work gateway");
        let mut later = card("https://openrouter.ai/api/v1", "Work gateway");
        follow_base_url(Some(&chosen), &mut later);
        assert_eq!(later.label, "Work gateway");
    }
}
