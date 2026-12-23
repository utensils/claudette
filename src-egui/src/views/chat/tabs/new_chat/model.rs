//! Derive visible choices from the same model registry as the composer.
use crate::backend::sessions::Launch;
use crate::chat_state::launch;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::terminal::TermAction;
use crate::views::{
    chat::{model_picker, open_in},
    settings,
};
use claudette::agent_backend::AgentBackendKind;
use claudette::model::PinnedPrompt;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Choice {
    Terminal,
    File,
    Editor(String),
    Default,
    Agent { provider: String, id: String },
    Pin(i64),
    Settings,
}

impl Choice {
    fn priority(&self) -> u8 {
        match self {
            Self::Agent { .. } | Self::Default => 0,
            Self::Pin(_) => 1,
            Self::Terminal | Self::File | Self::Editor(_) => 2,
            Self::Settings => 3,
        }
    }

    pub(super) fn run(self, s: &mut AppState, ws: &str) {
        match self {
            Self::Terminal => s.act(Action::Terminal(TermAction::New(ws.into()))),
            Self::File => s.act(Action::OpenFinder),
            Self::Editor(app) => {
                if let Some(path) = s.workspace(ws).and_then(|w| w.worktree_path.clone()) {
                    open_in::open(s, app, &path);
                }
            }
            Self::Default => s.act(Action::NewSession(ws.into())),
            Self::Agent { provider, id } => launch::start(s, ws, Launch::Model { id, provider }),
            Self::Pin(id) => {
                let prompt = pins(s, ws).find(|p| p.id == id).cloned();
                if let Some(prompt) = prompt {
                    let active = s.active_session.get(ws).cloned().unwrap_or_default();
                    launch::pin(s, ws, &active, prompt);
                }
            }
            Self::Settings => settings::open_at(s, "models"),
        }
    }
}

fn pins<'a>(s: &'a AppState, ws: &str) -> impl Iterator<Item = &'a PinnedPrompt> {
    s.workspace(ws)
        .and_then(|w| s.pinned_prompts.get(&w.repository_id))
        .into_iter()
        .flatten()
        .filter(|p| p.new_session)
}

pub(super) struct Item {
    pub choice: Choice,
    pub name: String,
    pub detail: String,
    pub glyph: &'static str,
    pub tip: Option<String>,
}

impl Item {
    fn new(choice: Choice, name: &str, glyph: &'static str) -> Self {
        Self {
            choice,
            name: name.into(),
            detail: String::new(),
            glyph,
            tip: None,
        }
    }
    pub fn opener(&self) -> bool {
        self.choice.priority() == 2
    }
    pub fn agent(&self) -> bool {
        self.choice.priority() == 0
    }
}

/// Enter in the filter favors an agent, then a prompt, then an opener.
/// Arrow navigation follows display order, including the top opener row.
pub(super) fn first(items: &[Item]) -> Option<usize> {
    items
        .iter()
        .enumerate()
        .min_by_key(|(_, v)| v.choice.priority())
        .map(|(i, _)| i)
}

pub(super) fn items(s: &AppState, ws: &str, query: &str) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    let matches = |v: &str| q.is_empty() || v.to_lowercase().contains(&q);
    let mut rows = vec![
        Item::new(
            Choice::Terminal,
            tr("chat", "new_chat_open_terminal"),
            "terminal",
        ),
        Item::new(Choice::File, tr("chat", "new_chat_open_file"), "search"),
    ];
    if s.workspace(ws).is_some_and(|w| w.worktree_path.is_some())
        && !crate::backend::remote::ids::is_remote(ws)
        && let Some(app) = open_in::primary(s)
    {
        rows.push(Item::new(
            Choice::Editor(app.id.clone()),
            &app.name,
            app.category.glyph(),
        ));
    }
    rows.retain(|item| matches(&item.name));
    let setting = |key: &str| {
        s.settings
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    };
    let provider = setting("default_agent_backend").unwrap_or("anthropic");
    let model = setting("default_model").unwrap_or("opus");
    let models = model_picker::registry(&s.agents.backends, s.agents.gates);
    let mut default = Item::new(Choice::Default, tr("chat", "new_chat_default_agent"), "");
    if let Some(entry) = model_picker::find(&models, Some(model), Some(provider)) {
        default.detail = entry.label.clone();
    }
    let mut agents = vec![default];
    for b in &s.agents.backends {
        if !b.enabled
            || (b.id != "anthropic" && !s.agents.gates.is_some_and(|g| model_picker::exposes(b, g)))
        {
            continue;
        }
        let name = if b.kind == AgentBackendKind::CodexNative {
            "Codex"
        } else {
            &b.label
        };
        if b.id == provider {
            agents[0].name = name.into();
            continue;
        }
        let own = || {
            models
                .iter()
                .filter(|v| v.backend_id.as_deref().unwrap_or("anthropic") == b.id)
        };
        let start = b
            .default_model
            .as_deref()
            .and_then(|id| launch::qualified(&models, id, Some(&b.id)))
            .or_else(|| own().find(|v| !v.legacy))
            .or_else(|| own().next());
        if let Some(start) = start {
            let mut item = Item::new(
                Choice::Agent {
                    provider: b.id.clone(),
                    id: start.id.clone(),
                },
                name,
                "",
            );
            item.detail = start.label.clone();
            agents.push(item);
        }
    }
    rows.extend(
        agents
            .into_iter()
            .filter(|v| matches(&v.name) || matches(&v.detail)),
    );
    for pin in pins(s, ws).filter(|p| matches(&p.display_name) || matches(&p.prompt)) {
        let mut item = Item::new(Choice::Pin(pin.id), &pin.display_name, "");
        item.tip = Some(pin.prompt.clone());
        if let Some(model) = pin
            .model
            .as_deref()
            .and_then(|m| launch::qualified(&models, m, pin.model_provider.as_deref()))
        {
            item.detail = model.label.clone();
        }
        rows.push(item);
    }
    let settings = tr("chat", "new_chat_agent_settings");
    if matches(settings) {
        rows.push(Item::new(Choice::Settings, settings, "adjust"));
    }
    rows
}
