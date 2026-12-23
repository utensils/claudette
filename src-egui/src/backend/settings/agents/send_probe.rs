//! What the first send does for a custom OpenAI-compatible endpoint
//! (`runtime_dispatch.rs`): learn which protocol it speaks, and fetch its
//! models when the card has none or lacks the selected one.

use claudette::agent_backend::{
    AgentBackendApiProtocol as Protocol, AgentBackendConfig as Config, AgentBackendKind as Kind,
};
use claudette::db::Database;

use super::{backends, discovery};
use crate::backend::{BackendGates, Worker, with_db};

fn lists(b: &Config, model: &str) -> bool {
    let mut models = b.manual_models.iter().chain(&b.discovered_models);
    models.any(|m| m.id == model)
}

/// Update `b` in place; `true` when there is something new to store.
pub async fn hydrate(b: &mut Config, model: Option<&str>, secret: &str) -> Result<bool, String> {
    if b.kind != Kind::OpenAiApi {
        return Ok(false);
    }
    let mut changed = false;
    if b.api_protocol.is_none() && b.detected_api_protocol.is_none() {
        discovery::refresh_detected_api_protocol(b, Some(secret)).await;
        changed = b.detected_api_protocol.is_some();
    }
    // A Messages endpoint is Claude Code's own: nothing to translate.
    if discovery::detects_api_protocol(b)
        && b.effective_api_protocol() == Protocol::AnthropicMessages
    {
        return Ok(changed);
    }
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    let has_models = !b.manual_models.is_empty() || !b.discovered_models.is_empty();
    if has_models && model.is_none_or(|m| lists(b, m)) {
        return Ok(changed);
    }
    let found = discovery::discover_models(b, Some(secret)).await?;
    if !found.is_empty() {
        discovery::apply_discovered_models(b, found);
        changed = true;
    }
    match model {
        Some(model) if !lists(b, model) => Err(format!(
            "Selected model `{model}` was not reported by the {} backend. Refresh models or pick an available model.",
            b.label
        )),
        _ => Ok(changed),
    }
}

/// [`hydrate`] for a send about to start, storing what it learned.
pub async fn before_send(
    w: &Worker,
    mut b: Config,
    model: Option<&str>,
    secret: &Option<String>,
    gates: BackendGates,
) -> Result<Config, String> {
    // `runtime_for` reports a switched-off card or a missing key.
    let Some(secret) = secret.as_deref().filter(|_| b.enabled && gates.allows(&b)) else {
        return Ok(b);
    };
    if hydrate(&mut b, model, secret).await? {
        let learned = b.clone();
        with_db(w, move |db| store(db, &learned)).await?;
    }
    Ok(b)
}

/// Store the answer on the card, unless the card changed or cannot be read.
pub fn store(db: &Database, learned: &Config) -> Result<(), String> {
    let mut list = backends::load(db, &|_| false)?;
    if !list.warnings.is_empty() {
        return Ok(());
    }
    let same = |b: &&mut Config| b.id == learned.id && b.base_url == learned.base_url;
    if let Some(slot) = list.backends.iter_mut().find(same) {
        *slot = learned.clone();
        backends::save_all(db, &list.backends)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::fake_http::{json, serve};

    #[tokio::test]
    async fn a_first_send_learns_the_protocol_and_models() {
        let srv = serve(vec![(
            "GET /v1/models",
            json(200, r#"{"data":[{"id":"quartz-1"}]}"#),
        )])
        .await;
        let mut b = Config::builtin_openai_api();
        b.id = "endpoint".into();
        b.base_url = Some(format!("{}/v1", srv.base));
        b.manual_models.clear();
        b.discovered_models.clear();
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("t.db")).unwrap();
        backends::save_all(&db, std::slice::from_ref(&b)).unwrap();

        assert!(hydrate(&mut b, Some("quartz-1"), "key").await.unwrap());
        assert_eq!(b.detected_api_protocol, Some(Protocol::OpenAiResponses));
        store(&db, &b).unwrap();
        let saved = backends::load(&db, &|_| false).unwrap().backends;
        let saved = saved.iter().find(|b| b.id == "endpoint").unwrap();
        assert!(lists(saved, "quartz-1"));
        assert_eq!(saved.detected_api_protocol, b.detected_api_protocol);

        assert!(!hydrate(&mut b, Some("quartz-1"), "key").await.unwrap());
        let missing = hydrate(&mut b, Some("other"), "key").await.unwrap_err();
        assert!(missing.contains("was not reported"), "{missing}");
    }
}
