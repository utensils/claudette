//! The composer tracks exactly one chat. Ignore late replies after a
//! provider, model or tab switch. Never poll per streaming fragment.
use std::time::{Duration, Instant};

use claudette::{
    agent_backend::{AgentBackendConfig, AgentBackendKind as Kind},
    usage::{UsageSnapshot, anthropic_oauth, codex_account, local_aggregate, openrouter},
};

use super::{Event, Worker, now_ms, with_db};
use crate::backend::{TurnOptions, settings::agents::backends::SECRET_BUCKET};

const INTERVAL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    workspace: String,
    chat: String,
    id: String,
    kind: Kind,
    model: Option<String>,
    source: String,
    router: bool,
    endpoint: Option<String>,
}

pub(crate) struct Active<'a> {
    pub workspace: &'a str,
    pub chat: &'a str,
    pub backend: &'a AgentBackendConfig,
    pub model: Option<&'a str>,
}

pub(crate) fn provider<'a>(
    backends: &'a [AgentBackendConfig],
    options: &TurnOptions,
    default: Option<&str>,
) -> Option<&'a AgentBackendConfig> {
    let find = |id: &str| {
        let id = if id == "experimental-codex" {
            "codex"
        } else {
            id
        };
        backends.iter().find(|backend| backend.id == id)
    };
    options
        .backend_id
        .as_deref()
        .and_then(find)
        .or_else(|| default.and_then(find))
        .or_else(|| backends.first())
}

impl Active<'_> {
    fn router(&self) -> bool {
        self.backend.kind == Kind::CustomOpenAi
            && openrouter::is_openrouter_base_url(self.backend.base_url.as_deref())
    }

    fn source(&self, router: bool) -> &str {
        match self.backend.kind {
            Kind::Anthropic | Kind::CustomAnthropic => "Claude",
            Kind::CodexNative | Kind::CodexSubscription => "Codex",
            Kind::Antigravity => "Antigravity",
            Kind::Ollama => "Ollama",
            Kind::CustomOpenAi if router => "OpenRouter",
            Kind::OpenAiApi | Kind::CustomOpenAi => "OpenAI",
            Kind::CustomAcp => &self.backend.label,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Request {
    serial: u64,
    target: Target,
    interactive: bool,
}

#[derive(Default, Debug, Clone)]
pub(crate) struct State {
    target: Option<Target>,
    serial: u64,
    due: Option<Instant>,
    pub snapshot: Option<UsageSnapshot>,
    interactive: bool,
}

impl State {
    pub fn clear(&mut self) {
        self.target = None;
        self.snapshot = None;
    }

    pub fn opened(&mut self) {
        if !self.interactive {
            self.interactive = true;
            self.due = None;
        }
    }

    pub fn finished(&mut self, chat: &str) {
        if let Some(target) = &self.target
            && target.chat == chat
        {
            self.interactive = true;
            self.due = None;
        }
    }

    pub fn update(&mut self, active: Active<'_>, now: Instant, focused: bool) -> Option<Request> {
        let backend = active.backend;
        let model = active.model.or(backend.default_model.as_deref());
        let changed = self.target.as_ref().is_none_or(|old| {
            old.workspace != active.workspace
                || old.chat != active.chat
                || old.id != backend.id
                || old.kind != backend.kind
                || old.model.as_deref() != model
                || old.source != active.source(old.router)
                || old.endpoint != backend.base_url
        });
        if changed {
            let router = active.router();
            let source = active.source(router);
            self.target = Some(Target {
                workspace: active.workspace.into(),
                chat: active.chat.into(),
                id: backend.id.clone(),
                kind: backend.kind,
                model: model.map(str::to_owned),
                source: source.into(),
                router,
                endpoint: backend.base_url.clone(),
            });
            self.snapshot = Some(UsageSnapshot {
                provider_kind: backend.kind,
                source_label: source.into(),
                buckets: Vec::new(),
                note: None,
                fetched_at_ms: 0,
            });
            self.due = None;
            self.interactive = false;
        }
        // Resolve the local reading on a switch even if the window is in
        // the background. Periodic refreshes wait until focus returns.
        if self.due.is_some_and(|d| !focused || now < d) {
            return None;
        }
        self.due = Some(now + INTERVAL);
        self.serial = self.serial.wrapping_add(1);
        Some(Request {
            serial: self.serial,
            target: self.target.clone()?,
            interactive: self.interactive && focused,
        })
    }

    pub fn accept(&mut self, serial: u64, snapshot: UsageSnapshot) {
        if self.serial == serial && self.target.is_some() {
            self.snapshot = Some(snapshot);
        }
    }

    pub fn new_reading(&mut self, provider: super::UsageProvider) {
        use super::UsageProvider::*;
        if let Some(t) = &self.target
            && matches!(
                (provider, t.kind),
                (Claude, Kind::Anthropic | Kind::CustomAnthropic)
                    | (Codex, Kind::CodexNative | Kind::CodexSubscription)
                    | (Antigravity, Kind::Antigravity)
            )
        {
            self.due = None;
        }
    }
}

async fn subscription(w: &Worker, kind: Kind, probe: bool) -> Option<UsageSnapshot> {
    match kind {
        Kind::Anthropic | Kind::CustomAnthropic => {
            let usage = if probe {
                super::claude_usage().await.ok()?
            } else {
                super::CLAUDE_CACHE
                    .read()
                    .await
                    .as_ref()?
                    .last_usage
                    .clone()?
            };
            Some(anthropic_oauth::snapshot_from_usage(&usage, kind, now_ms()))
        }
        Kind::CodexNative | Kind::CodexSubscription => super::read_codex(w, false, probe)
            .await
            .map(|s| codex_account::snapshot_from_rate_limits(kind, &s, "Codex", now_ms())),
        Kind::Antigravity => super::read_antigravity(false, probe).await,
        _ => None,
    }
}

pub(in crate::backend) async fn load(w: &Worker, request: Request) {
    let target = request.target;
    // Opening a restored tab must not open a credential prompt. Use cached
    // subscription data until the user interacts or a turn completes.
    let probe = crate::os::background::enabled() && request.interactive;
    let deliver = |snapshot| {
        w.emitter.emit(Event::SessionUsage {
            serial: request.serial,
            snapshot,
        })
    };
    if let Some(snapshot) = subscription(w, target.kind, probe).await {
        deliver(snapshot);
        return;
    }
    let totals = with_db(w, move |db| {
        let session = db
            .usage_session_totals(&target.chat)
            .map_err(|e| e.to_string())?;
        let today = db
            .usage_workspace_24h_totals(&target.workspace)
            .map_err(|e| e.to_string())?;
        Ok((session, today))
    })
    .await;
    let Ok((session, today)) = totals else {
        return;
    };
    let mut extras = Vec::new();
    if probe
        && target.router
        && let Ok(Ok(Some(key))) = crate::backend::blocking(move || {
            claudette::plugin::load_secure_secret(SECRET_BUCKET, &target.id)
        })
        .await
        && !key.is_empty()
        && let Ok(Some(bucket)) = openrouter::fetch_credit_bucket(&key).await
    {
        extras.push(bucket);
    }
    deliver(local_aggregate::snapshot_from_locals(
        target.kind,
        target.source,
        session,
        today,
        target.model.as_deref(),
        extras,
        now_ms(),
    ));
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_usage_rejects_late_responses_on_switch_and_preserves_values_during_a_refresh() {
        let claude = AgentBackendConfig::builtin_anthropic();
        let codex = AgentBackendConfig::builtin_codex_native();
        let active = |chat, backend, model| Active {
            workspace: "workspace",
            chat,
            backend,
            model,
        };
        let mut state = State::default();
        let now = Instant::now();
        let first = state.update(active("a", &claude, None), now, true).unwrap();
        assert!(!first.interactive);
        let mut reading = state.snapshot.clone().unwrap();
        reading.note = Some("old".into());
        state.accept(first.serial, reading.clone());
        state.finished("b");
        assert!(
            state
                .update(active("a", &claude, None), now, true)
                .is_none()
        );
        state.finished("a");
        let next = state.update(active("a", &claude, None), now, true).unwrap();
        assert!(next.interactive);
        assert_eq!(
            state.snapshot.as_ref().unwrap().note.as_deref(),
            Some("old")
        );
        let other = state
            .update(active("b", &claude, None), now, false)
            .unwrap();
        state.accept(next.serial, reading.clone());
        assert_eq!(state.snapshot.as_ref().unwrap().note, None);
        let switched = state
            .update(active("b", &codex, Some("one")), now, true)
            .unwrap();
        assert!(!switched.interactive);
        state.accept(other.serial, reading);
        assert_eq!(state.snapshot.as_ref().unwrap().source_label, "Codex");
        assert!(
            state
                .update(active("b", &codex, Some("two")), now, true)
                .is_some()
        );
        let later = now + INTERVAL;
        assert!(
            state
                .update(active("b", &codex, Some("two")), later, false)
                .is_none()
        );
        assert!(
            state
                .update(active("b", &codex, Some("two")), later, true)
                .is_some()
        );
        state.clear();
        assert!(state.snapshot.is_none());
    }

    #[test]
    fn session_usage_matches_the_selected_provider_and_model() {
        let providers = [
            AgentBackendConfig::builtin_anthropic(),
            AgentBackendConfig::builtin_ollama(),
        ];
        let mut opts = TurnOptions::default();
        assert!(provider(&[], &opts, None).is_none());
        assert_eq!(
            provider(&providers, &opts, Some("ollama")).unwrap().kind,
            Kind::Ollama
        );
        opts.backend_id = Some("anthropic".into());
        assert_eq!(
            provider(&providers, &opts, Some("ollama")).unwrap().kind,
            Kind::Anthropic
        );
        opts.backend_id = Some("removed".into());
        assert_eq!(
            provider(&providers, &opts, None).unwrap().kind,
            Kind::Anthropic
        );
        let mut custom = AgentBackendConfig::builtin_openai_api();
        custom.kind = Kind::CustomOpenAi;
        custom.base_url = Some("https://openrouter.ai/api/v1".into());
        let mut state = State::default();
        let now = Instant::now();
        let first = state
            .update(
                Active {
                    workspace: "ws",
                    chat: "chat",
                    backend: &custom,
                    model: Some("picked"),
                },
                now,
                true,
            )
            .unwrap();
        assert_eq!(first.target.model.as_deref(), Some("picked"));
        assert!(first.target.router);
        assert_eq!(first.target.source, "OpenRouter");
        custom.base_url = Some("https://api.openai.com/v1".into());
        let other = state
            .update(
                Active {
                    workspace: "ws",
                    chat: "chat",
                    backend: &custom,
                    model: None,
                },
                now,
                true,
            )
            .unwrap();
        assert!(!other.target.router);
        assert_eq!(other.target.source, "OpenAI");
    }
}
