//! The composer uses the core native registry for names, aliases and
//! usage ordering. UI actions never become paid agent messages.
mod info;
mod options;
mod prompts;
pub(crate) mod registry;
mod schedule;

use crate::backend::{
    Command, Event,
    chat_ops::slash::{Job, Outcome},
    rollback::ClearRequest,
};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState, Transcript};
use crate::views::settings;
use claudette::slash_commands::{SlashCommand, resolve_native};

#[derive(Debug, Clone)]
pub(crate) struct Reply {
    pub id: String,
    pub text: String,
    pub after: Option<String>,
}

impl Transcript {
    pub(crate) fn add_local_note(&mut self, text: String) {
        self.local.push(Reply {
            id: uuid::Uuid::new_v4().to_string(),
            text,
            after: self.messages.last().map(|m| m.id.clone()),
        });
    }
}

fn reply(s: &mut AppState, cs: &str, text: String) {
    s.transcripts
        .entry(cs.into())
        .or_default()
        .add_local_note(text);
}

pub(crate) fn apply(s: &mut AppState, result: Outcome) {
    match result {
        Outcome::Advertised {
            workspace,
            session,
            provider,
            source,
            commands,
        } => {
            if s.workspace(&workspace).is_some() {
                s.agents
                    .slash_registry
                    .advertise(workspace, session, provider, source, commands);
            }
        }
        Outcome::Message { session, text } => {
            if s.workspace_of_session(&session).is_some() {
                reply(s, &session, text);
            }
        }
        Outcome::Usage { workspace, counts } => {
            if let Some(commands) = s.agents.slash.get_mut(&workspace) {
                s.agents.slash_registry.update(&workspace, commands, counts);
            }
        }
        Outcome::Scheduled(session) => {
            // Creation writes a system note in the target chat. A running
            // turn reloads its own messages when it completes.
            if !s.session_running(&session) && s.transcripts.contains_key(&session) {
                s.send(Command::LoadMessages {
                    chat_session_id: session,
                    before_message_id: None,
                });
            }
            crate::scheduler_state::apply_update(s, crate::backend::scheduler::SchedUpdate::Fired);
        }
        Outcome::Cleared(req) => {
            let ws = &req.workspace;
            let cs = &req.session;
            if s.workspace_of_session(cs).is_none_or(|w| w.id != *ws) {
                return;
            }
            if let Some(entries) = s.agents.prompts.get(cs) {
                for entry in entries {
                    s.agents.forms.remove(&entry.info.tool_use_id);
                }
            }
            s.apply_event(Event::SessionReset(cs.clone()));
            s.agents.find.remove(ws);
            s.agents.subagents.remove(cs);
            s.agents.cards.remove(cs);
            s.agents.children.remove(cs);
            s.agents.harness.remove(cs);
            if s.last_messages
                .get(ws)
                .is_some_and(|m| m.chat_session_id == *cs)
            {
                s.last_messages.remove(ws);
            }
            s.transcripts.insert(
                cs.clone(),
                Transcript {
                    loaded: true,
                    ..Default::default()
                },
            );
            s.changes.entry(ws.clone()).or_default().checkpoints = None;
            s.refresh_changes(ws);
            reply(s, cs, t("chat", "slash_clear_done").into());
        }
    }
}

fn shadow(commands: &[SlashCommand], token: &str, canonical: &str) -> bool {
    commands.iter().any(|c| {
        matches!(c.source.as_str(), "user" | "project")
            && (c.name.eq_ignore_ascii_case(token) || c.name.eq_ignore_ascii_case(canonical))
    })
}

/// A command that works on this machine's own rows.
fn refuse_remote(s: &mut AppState, cs: &str, command: &str) -> bool {
    let remote = crate::backend::remote::ids::is_remote(cs);
    if remote {
        let error = "Not yet supported for a workspace on a paired machine";
        let args: [(&str, &dyn std::fmt::Display); 2] = [("command", &command), ("error", &error)];
        reply(s, cs, tf("chat", "slash_failed", &args));
    }
    remote
}

pub(crate) fn clear(s: &mut AppState, ws: &str, cs: &str) {
    if refuse_remote(s, cs, "/clear") {
        return;
    }
    if s.session_running(cs) || s.agents.prompts.contains_key(cs) {
        reply(
            s,
            cs,
            tf(
                "chat",
                "slash_failed",
                &[
                    ("command", &"/clear"),
                    (
                        "error",
                        &"Cannot clear conversation while the agent is running.",
                    ),
                ],
            ),
        );
        return;
    }
    let last_id = s
        .transcripts
        .get(cs)
        .and_then(|tr| tr.messages.last())
        .map(|m| m.id.clone());
    s.confirm=Some(crate::ui::modal::Confirm{
        title:"Clear this conversation?".into(),
        body:"This permanently deletes the messages and checkpoints in this chat. Your files and other chats stay as they are.".into(),
        confirm:"Clear conversation".into(),
        danger:true,
        action:Action::ClearConversation(ClearRequest{workspace:ws.into(),session:cs.into(),last_id}),
    });
}

fn factory(s: &mut AppState, ws: &str, cs: &str, args: &str) {
    use crate::factory_state::{self, FactoryAction, FactoryTab};
    use claudette::model::FactoryStatus;
    let Some(repo) = s.workspace(ws).map(|w| w.repository_id.clone()) else {
        return reply(s, cs, t("factoryStart", "command.no_workspace").to_owned());
    };
    if !s.repos.iter().any(|r| r.id == repo) {
        return reply(s, cs, t("factoryStart", "command.remote").to_owned());
    }
    if args.eq_ignore_ascii_case("status") {
        let member = s
            .workspaces
            .iter()
            .filter(|w| w.repository_id == repo)
            .filter_map(|w| {
                s.factory
                    .member(&w.id)
                    .filter(|m| m.lead_workspace_id == w.id && m.status != FactoryStatus::Archived)
            })
            .min_by_key(|m| m.status != FactoryStatus::Active);
        if let Some(m) = member {
            s.act(Action::Factory(FactoryAction::OpenFactory {
                factory_id: m.factory_id.clone(),
                lead_workspace_id: m.lead_workspace_id.clone(),
                tab: FactoryTab::Board,
            }));
        } else {
            s.toasts.push(
                crate::backend::ToastKind::Info,
                t("factoryStart", "command.no_factories"),
            );
        }
    } else {
        s.send(Command::Slash(Job::ResetFactoryRefusal(cs.to_owned())));
        factory_state::apply(s, FactoryAction::ShowSetup(Some(repo)));
        if let Some(sheet) = s.factory.setup.as_mut() {
            sheet.goal = args.to_owned();
            sheet.source_chat_session_id = Some(cs.to_owned());
        }
    }
}

fn config(s: &mut AppState, args: &str) {
    let value = args
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let section = match value.as_str() {
        "usage" => return s.act(Action::OpenUsage),
        "models" | "new-chat-defaults" | "appearance" | "notifications" | "git" | "plugins"
        | "experimental" => &value,
        _ => "general",
    };
    settings::open_at(s, section);
}

fn record(s: &mut AppState, workspace: &str, name: &str) {
    if crate::backend::remote::ids::is_remote(workspace) {
        return;
    }
    s.send(Command::Slash(Job::Record {
        workspace: workspace.into(),
        name: name.into(),
    }));
}

pub(super) enum Dispatch {
    Handled,
    Prompt(String),
    Pass,
}

/// A listed command, or `@add-dir`: document pills wait for the next message.
pub(crate) fn is_command(s: &AppState, ws: &str, cs: &str, raw: &str) -> bool {
    let token = raw.split(char::is_whitespace).next().unwrap_or_default();
    if token.eq_ignore_ascii_case("@add-dir") {
        return true;
    }
    let Some(name) = token.strip_prefix('/') else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    let options = s.composers.get(cs).map(|c| &c.options);
    let provider = options.and_then(|o| o.backend_id.as_deref());
    let commands = registry::commands(&s.agents, ws, cs, provider);
    resolve_native(&name, &registry::BUILTINS).is_some()
        || commands
            .iter()
            .any(|c| c.name.trim_start_matches('/').eq_ignore_ascii_case(&name))
}

pub(super) fn dispatch(s: &mut AppState, ws: &str, cs: &str, raw: &str) -> Dispatch {
    use Dispatch::*;
    let Some(body) = raw.strip_prefix('/').or_else(|| {
        raw.strip_prefix('@').filter(|s| {
            s.get(..7)
                .is_some_and(|v| v.eq_ignore_ascii_case("add-dir"))
        })
    }) else {
        return Pass;
    };
    let (token, args) = body
        .split_once(char::is_whitespace)
        .map_or((body, ""), |(name, args)| (name, args.trim()));
    let token = token.to_ascii_lowercase();
    let provider = s
        .composers
        .get(cs)
        .and_then(|c| c.options.backend_id.as_deref());
    let commands = registry::commands(&s.agents, ws, cs, provider);
    let name = resolve_native(&token, &registry::BUILTINS).map_or(token.as_str(), |cmd| &cmd.name);
    if !matches!(name, "plugin" | "marketplace" | "login" | "factory")
        && shadow(commands, &token, name)
    {
        record(
            s,
            ws,
            if shadow(commands, &token, &token) {
                &token
            } else {
                name
            },
        );
        return Pass;
    }
    let msg = match name {
        "plugin" | "marketplace" => {
            if !settings::sections::system::plugin_shortcut(s, ws, raw) {
                return Pass;
            }
            None
        }
        "config" | "settings" => {
            config(s, args);
            None
        }
        "usage" | "extra-usage" => {
            s.act(Action::OpenUsage);
            if name == "extra-usage" {
                s.act(Action::OpenUrl(
                    crate::views::usage::CLAUDE_USAGE_URL.into(),
                ));
            }
            None
        }
        "release-notes" => {
            s.act(Action::OpenUrl(
                crate::backend::updater::manifest::RELEASES_URL.into(),
            ));
            None
        }
        "version" => Some(tf(
            "chat",
            "slash_version",
            &[("version", &crate::app::VERSION)],
        )),
        "help" => Some(info::help(commands)),
        "status" => Some(info::status(s, ws, cs)),
        "model" => Some(options::model(s, cs, args)),
        "permissions" => Some(options::permissions(s, cs, args)),
        "plan" => options::plan(s, cs, args),
        "login" if !args.is_empty() => Some(t("chat", "slash_login_no_args").into()),
        "login" => {
            let provider = s
                .composer(cs)
                .options
                .backend_id
                .clone()
                .unwrap_or_default();
            Some(settings::sections::agents::login_from_chat(
                s, cs, &provider,
            ))
        }
        "compact" | "clear" if !args.is_empty() => Some(tf(
            "chat",
            "slash_no_args",
            &[("command", &format!("/{name}"))],
        )),
        "schedule" | "loop" => schedule::run(s, cs, name, args),
        "factory" => {
            factory(s, ws, cs, args);
            None
        }
        "review" | "security-review" | "pr-comments" | "init" => {
            record(s, ws, name);
            return Prompt(prompts::expand(s, ws, name, args));
        }
        "compact" => {
            record(s, ws, name);
            return Prompt("/compact".into());
        }
        "clear" => {
            clear(s, ws, cs);
            None
        }
        "new" => {
            s.act(Action::NewSession(ws.into()));
            None
        }
        "fork" => {
            s.act(Action::Fork {
                workspace_id: ws.into(),
                chat_session_id: Some(cs.into()),
            });
            None
        }
        "add-dir" => {
            let Some(op) = crate::chat_state::parse_add_dir(raw) else {
                return Pass;
            };
            match op {
                Ok(op) => {
                    let worktree = s
                        .workspace(ws)
                        .and_then(|w| w.worktree_path.clone())
                        .unwrap_or_default();
                    s.send(Command::SessionDirs {
                        chat_session_id: cs.into(),
                        worktree,
                        op,
                    });
                    None
                }
                Err(usage) => Some(usage.into()),
            }
        }
        _ => {
            if commands.iter().any(|c| c.name.eq_ignore_ascii_case(name)) {
                record(s, ws, name);
            }
            return Pass;
        }
    };
    record(s, ws, name);
    if let Some(text) = msg {
        reply(s, cs, text);
    }
    Handled
}
