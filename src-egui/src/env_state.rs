//! Track preparation by resolve id. A late progress event must never block a
//! composer or open a trust dialog in the next workspace.
mod dialog;
use crate::backend::settings::workspace::{
    Cmd, EnvSourceInfo, Update,
    providers::{Action, Message, Provider, Request, Target},
};
use crate::backend::{Command, ToastKind, settings::SettingsCmd};
use crate::state::{AppState, View};
use crate::views::settings::sections::workspace::env_panel;
pub(crate) use dialog::{banner, show};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Attempt {
    id: String,
    start: Instant,
    plugin: Option<(String, Instant)>,
}

#[derive(Default, Debug)]
pub(crate) struct State {
    selected: Option<Target>,
    running: HashMap<String, Attempt>,
    paths: HashMap<Target, PathBuf>,
    changed: HashMap<Target, Instant>,
    pending_terminal: HashSet<String>,
    errors: HashMap<String, String>,
    dialog: Option<dialog::Dialog>,
}

impl State {
    pub fn preparing(&self, ws: &str) -> bool {
        self.running
            .get(ws)
            .is_some_and(|a| a.start.elapsed() >= Duration::from_millis(150))
    }

    /// The plugin being resolved (if one reported) and the seconds it has run.
    pub fn progress(&self, ws: &str) -> Option<(Option<&str>, u64)> {
        if !self.preparing(ws) {
            return None;
        }
        let attempt = &self.running[ws];
        Some(match &attempt.plugin {
            Some((plugin, when)) => (Some(plugin), when.elapsed().as_secs()),
            None => (None, attempt.start.elapsed().as_secs()),
        })
    }

    pub fn defer_terminal(&mut self, ws: &str) -> bool {
        if self.preparing(ws) {
            self.pending_terminal.insert(ws.to_owned());
            return true;
        }
        false
    }

    pub fn hint(&self, key: &str) -> Option<String> {
        if !self.preparing(key) {
            return None;
        }
        let Some((plugin, when)) = self.running[key].plugin.as_ref() else {
            return Some(crate::i18n::t("chat", "empty_preparing_env").into());
        };
        let name = plugin.strip_prefix("env-").unwrap_or(plugin);
        let secs = when.elapsed().as_secs();
        let args: &[(&str, &dyn std::fmt::Display)] = &[("plugin", &name), ("seconds", &secs)];
        Some(if key.starts_with("repo:") {
            let line = crate::i18n::tf("settings", "env_panel_resolving", args)
                .replace("<strong>", "")
                .replace("</strong>", "");
            if secs > 30 {
                let cold = crate::i18n::t("settings", "env_panel_cold_flakes");
                format!("{line} · {cold}")
            } else {
                line
            }
        } else {
            crate::i18n::tf("chat", "empty_preparing_env_with_plugin", args)
        })
    }
}

fn selected(s: &AppState) -> Option<Target> {
    let ws = s.selected_local()?;
    (s.view == View::Workspace
        && !ws.sleeping
        && ws.status == claudette::model::WorkspaceStatus::Active
        && ws.worktree_path.is_some())
    .then(|| Target {
        repo: ws.repository_id.clone(),
        workspace: Some(ws.id.clone()),
    })
}

fn visible(s: &AppState, target: &Target) -> bool {
    if target.workspace.is_some() {
        selected(s).as_ref() == Some(target)
    } else {
        s.view == View::Settings
            && s.settings_ui.section.strip_prefix("repo:") == Some(&target.repo)
    }
}

pub(crate) fn start(s: &mut AppState, request: Request) {
    let key = request.target.key();
    if s.environment.running.contains_key(&key) && !matches!(request.action, Action::Toggle { .. })
    {
        return;
    }
    if request.target.workspace.is_none() {
        let panel = s
            .settings_ui
            .workspace
            .env
            .entry(request.target.repo.clone())
            .or_default();
        panel.loading = true;
        panel.fetch_error = None;
    }
    s.environment.changed.remove(&request.target);
    s.environment.errors.remove(&key);
    s.environment.running.insert(
        key,
        Attempt {
            id: request.id.clone(),
            start: Instant::now(),
            plugin: None,
        },
    );
    s.send(Command::Settings(SettingsCmd::Workspace(Cmd::Environment(
        request,
    ))));
}

pub(crate) fn sync(s: &mut AppState, ctx: &egui::Context) {
    let current = selected(s);
    if s.environment.selected != current {
        s.environment.selected = current.clone();
        if crate::os::background::enabled()
            && let Some(target) = current
        {
            start(s, Request::new(target, Action::Inspect));
        }
    }
    if s.environment
        .dialog
        .as_ref()
        .is_some_and(|d| !visible(s, &d.target))
    {
        s.environment.dialog = None;
    }
    if !s.environment.changed.is_empty() {
        let ready = s
            .environment
            .changed
            .iter()
            .find(|(target, time)| {
                time.elapsed() >= Duration::from_millis(500)
                    && visible(s, target)
                    && !s.environment.running.contains_key(&target.key())
            })
            .map(|(t, _)| t.clone());
        if let Some(target) = ready {
            start(s, Request::new(target, Action::Inspect));
        } else if s.environment.changed.keys().any(|t| visible(s, t)) {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    if !s.environment.running.is_empty() {
        ctx.request_repaint_after(Duration::from_millis(150));
    }
}

pub(crate) fn resolve_prompt(s: &mut AppState, repo: &str, src: &EnvSourceInfo) {
    let target = Target::checkout(repo);
    s.environment.dialog = dialog::Dialog::new(target, std::slice::from_ref(src));
}

/// The dialog with `rows` in it, for the debug driver.
pub(crate) fn open_sample(s: &mut AppState, repo: &str, rows: &[EnvSourceInfo]) {
    let target = selected(s).unwrap_or_else(|| Target::checkout(repo));
    s.environment.dialog = dialog::Dialog::new(target, rows);
}

/// The resolve found no row for the workspace (`looksLikeMissingWorkspace`).
fn workspace_is_gone(error: &str) -> bool {
    error == "Workspace not found"
}

pub(crate) fn trust_error(src: &EnvSourceInfo) -> Option<Provider> {
    if src.enabled
        && !src.unavailable
        && src
            .error
            .as_deref()
            .is_some_and(claudette::env_provider::is_trust_error_str)
    {
        Provider::parse(&src.plugin_name)
    } else {
        None
    }
}

pub(crate) fn apply(s: &mut AppState, message: Message) {
    match message {
        Message::Progress(p) => {
            if let Some(a) = s.environment.running.get_mut(&p.workspace_id)
                && a.id == p.resolve_id
            {
                match p.phase {
                    "started" => a.plugin = Some((p.plugin, Instant::now())),
                    "finished" | "complete" => a.plugin = None,
                    _ => {}
                }
            }
        }
        Message::Changed(path) => {
            for (target, p) in &s.environment.paths {
                if p == &path {
                    s.environment.changed.insert(target.clone(), Instant::now());
                }
            }
        }
        Message::Done(req, result) => {
            let target = &req.target;
            let key = target.key();
            if s.environment
                .running
                .get(&key)
                .is_none_or(|a| a.id != req.id)
            {
                return;
            }
            s.environment.running.remove(&key);
            let rows = result.map(|(path, rows)| {
                s.environment.paths.insert(target.clone(), path);
                rows
            });
            let in_dialog = s
                .environment
                .dialog
                .as_mut()
                .is_some_and(|d| d.finish(&req, &rows));
            if !in_dialog
                && visible(s, target)
                && let Ok(sources) = &rows
            {
                if target.workspace.is_some() {
                    s.environment.dialog = dialog::Dialog::new(target.clone(), sources);
                } else if let Action::Toggle {
                    plugin,
                    enabled: true,
                } = &req.action
                    && let Some(row) = sources.iter().find(|r| &r.plugin_name == plugin)
                {
                    resolve_prompt(s, &target.repo, row);
                }
            }
            if let Some(ws) = target.workspace.as_ref() {
                let error = match &rows {
                    Ok(sources) => sources
                        .iter()
                        .find(|r| {
                            r.enabled
                                && !r.unavailable
                                && r.error.is_some()
                                && r.error.as_deref() != Some("disabled")
                                // The workspace's banner says so.
                                && r.error.as_deref()
                                    != Some(claudette::code_trust::SOURCE_BLOCKED)
                                && trust_error(r).is_none()
                        })
                        .map(|r| {
                            format!(
                                "{} — {}",
                                r.display_name,
                                r.error.as_deref().unwrap_or_default()
                            )
                        }),
                    Err(e) if !in_dialog => Some(e.clone()),
                    _ => None,
                };
                if let Some(e) = error {
                    let current = s.selected_workspace.as_ref() == Some(ws);
                    if workspace_is_gone(&e) {
                        crate::workspace_ops::remove_workspace(s, ws);
                        let message = crate::i18n::t("modals", "workspace_missing_toast");
                        s.toasts.push(ToastKind::Info, message);
                        return;
                    }
                    if current && !claudette::env_provider::is_trust_error_str(&e) {
                        let message =
                            crate::i18n::tf("modals", "env_failed_toast", &[("message", &e)]);
                        s.toasts.push(ToastKind::Error, message);
                    }
                    s.environment.errors.insert(key, e);
                }
                if !matches!(req.action, Action::Inspect | Action::Reload(_))
                    && let Some(panel) = s.settings_ui.workspace.env.get_mut(&target.repo)
                {
                    panel.requested = false;
                    panel.overrides_loaded.clear();
                }
                if s.environment.pending_terminal.remove(ws)
                    && s.workspace(ws).is_some_and(|w| {
                        !w.sleeping && w.status == claudette::model::WorkspaceStatus::Active
                    })
                {
                    crate::terminal::actions::apply(
                        s,
                        crate::terminal::TermAction::New(ws.clone()),
                    );
                }
                let ids: Vec<_> = s
                    .sessions
                    .get(ws)
                    .into_iter()
                    .flatten()
                    .map(|c| c.id.clone())
                    .collect();
                for id in ids {
                    s.dispatch_queued(&id)
                }
            } else {
                let repo_id = target.repo.clone();
                if rows.is_err()
                    && let Action::Toggle { plugin, enabled } = &req.action
                {
                    env_panel::apply_update(
                        s,
                        Update::EnvToggleFailed {
                            repo_id: repo_id.clone(),
                            plugin: plugin.clone(),
                            enabled: !*enabled,
                        },
                    );
                }
                env_panel::apply_update(
                    s,
                    Update::EnvSources {
                        repo_id,
                        result: rows,
                    },
                );
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::workspace::providers::Progress;
    use crate::state::tests_support::{session, workspace};
    use crate::terminal::{TermAction, actions::apply as terminal};

    fn fixture() -> (AppState, Request) {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            workspaces: vec![workspace("w"), workspace("b")],
            ..Default::default()
        };
        s.sessions.insert("w".into(), vec![session("cs", "w")]);
        let req = Request::new(selected(&s).unwrap(), Action::Inspect);
        start(&mut s, req.clone());
        (s, req)
    }

    fn blocked(name: &str) -> EnvSourceInfo {
        EnvSourceInfo {
            plugin_name: name.into(),
            display_name: name.into(),
            detected: true,
            enabled: true,
            unavailable: false,
            vars_contributed: 0,
            cached: false,
            evaluated_at_ms: 0,
            error: Some("file is blocked".into()),
        }
    }

    /// The workspace's own banner says its environment is off.
    #[test]
    fn an_untrusted_workspaces_env_is_no_error() {
        let (mut s, req) = fixture();
        let mut row = blocked("direnv");
        row.error = Some(claudette::code_trust::SOURCE_BLOCKED.into());
        apply(&mut s, Message::Done(req, Ok(("/w".into(), vec![row]))));
        let mut toasts = 0;
        s.toasts.each_message(|_| toasts += 1);
        assert!(toasts == 0 && s.environment.errors.is_empty());
    }

    #[test]
    fn a_failed_preparation_toasts_and_a_missing_workspace_leaves_the_sidebar() {
        let toasts = |s: &mut AppState| {
            let mut out = Vec::new();
            s.toasts.each_message(|m| out.push(m.clone()));
            out
        };
        let (mut s, req) = fixture();
        apply(&mut s, Message::Done(req, Err("boom".into())));
        let want = crate::i18n::tf("modals", "env_failed_toast", &[("message", &"boom")]);
        assert_eq!(toasts(&mut s), [want]);
        assert!(s.workspace("w").is_some());

        let (mut s, req) = fixture();
        apply(
            &mut s,
            Message::Done(req, Err("Workspace not found".into())),
        );
        assert!(s.workspace("w").is_none());
        assert_eq!(
            toasts(&mut s),
            [crate::i18n::t("modals", "workspace_missing_toast")]
        );
    }

    #[test]
    fn env_preparation_retains_draft_and_releases_one_terminal_on_error() {
        let (mut s, req) = fixture();
        assert!(!s.environment.preparing("w"));
        s.environment.running.get_mut("w").unwrap().start -= Duration::from_secs(1);
        apply(
            &mut s,
            Message::Progress(Progress {
                workspace_id: "w".into(),
                resolve_id: req.id.clone(),
                plugin: "env-mise".into(),
                phase: "started",
                elapsed_ms: 0,
                ok: None,
            }),
        );
        assert!(s.environment.hint("w").unwrap().contains("mise"));
        s.composer("cs").text = "preserve draft".into();
        assert!(!s.submit("w", "cs", false));
        assert_eq!(s.composer("cs").text, "preserve draft");
        let creates = |s: &AppState| {
            s.outbox
                .iter()
                .filter(|c| matches!(c, Command::CreateTerminalTab { .. }))
                .count()
        };
        for _ in 0..2 {
            terminal(&mut s, TermAction::New("w".into()));
        }
        assert_eq!(creates(&s), 0);
        apply(&mut s, Message::Done(req, Err("timeout".into())));
        assert_eq!(s.environment.errors["w"], "timeout");
        assert!(!s.environment.preparing("w"));
        assert_eq!(creates(&s), 1);
        assert_eq!(s.composer("cs").text, "preserve draft");
    }

    #[test]
    fn env_stale_fails_and_offscreen_results_cannot_interrupt_a_different_chat() {
        let (mut s, req) = fixture();
        let stale = Request::new(req.target.clone(), Action::Inspect);
        apply(&mut s, Message::Done(stale, Err("old error".into())));
        assert!(!s.environment.errors.contains_key("w"));
        assert_eq!(s.environment.running["w"].id, req.id);
        s.selected_workspace = Some("b".into());
        apply(
            &mut s,
            Message::Done(req, Ok(("w".into(), vec![blocked("env-direnv")]))),
        );
        assert!(s.environment.dialog.is_none());
        assert!(s.environment.errors.is_empty());
    }

    #[test]
    fn env_trust_requires_an_enabled_available_known_provider() {
        let (mut s, req) = fixture();
        let mut other = blocked("env-local");
        assert!(trust_error(&other).is_none());
        other.plugin_name = "env-mise".into();
        other.enabled = false;
        assert!(trust_error(&other).is_none());
        other.enabled = true;
        other.unavailable = true;
        assert!(trust_error(&other).is_none());
        let rows = vec![blocked("env-mise"), blocked("env-direnv"), other];
        apply(&mut s, Message::Done(req, Ok(("w".into(), rows))));
        assert!(s.environment.dialog.is_some());
        assert!(s.environment.errors.is_empty());
        s.view = View::Dashboard;
        sync(&mut s, &egui::Context::default());
        assert!(s.environment.dialog.is_none());
    }

    #[test]
    fn env_file_refresh_debounces_and_retries_only_the_visible_target() {
        let (mut s, req) = fixture();
        let target = req.target.clone();
        s.environment.selected = Some(target.clone());
        apply(&mut s, Message::Done(req, Ok(("w".into(), vec![]))));
        s.outbox.clear();
        apply(&mut s, Message::Changed("unrelated".into()));
        assert!(s.environment.changed.is_empty());
        for _ in 0..2 {
            apply(&mut s, Message::Changed("w".into()));
        }
        let ctx = egui::Context::default();
        sync(&mut s, &ctx);
        assert!(s.outbox.is_empty());
        *s.environment.changed.get_mut(&target).unwrap() -= Duration::from_secs(1);
        sync(&mut s, &ctx);
        sync(&mut s, &ctx);
        assert_eq!(s.outbox.len(), 1);
    }

    #[test]
    fn a_slow_repository_resolve_explains_cold_flakes() {
        let ago = |s| Instant::now().checked_sub(Duration::from_secs(s)).unwrap();
        let mut state = State::default();
        for (secs, warned) in [(30, false), (31, true)] {
            let attempt = Attempt {
                id: "r".into(),
                start: ago(secs),
                plugin: Some(("env-nix-devshell".into(), ago(secs))),
            };
            state.running.insert("repo:r".into(), attempt);
            let hint = state.hint("repo:r").unwrap();
            assert_eq!(hint.contains("cold flakes"), warned, "{hint}");
        }
    }
}
