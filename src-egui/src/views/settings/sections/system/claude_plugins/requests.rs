//! Serialize mutations with their refreshes. A response belongs only to
//! the selection that requested it, including config for a particular scope.
use super::*;
use backend::{Reply, Request};

#[derive(Debug)]
pub(super) enum Pending {
    List,
    Configure,
    Change(String),
    Install(String, String),
    Save(String, String, Option<String>),
    Bulk,
}

impl Pending {
    fn for_task(task: &Task, tab: Tab) -> Self {
        match task {
            Task::List => Self::List,
            Task::Configure(_) => Self::Configure,
            Task::Change(op, id, scope) => {
                let key = match op {
                    PluginOp::Install => {
                        return Self::Install(
                            id.clone(),
                            tf(
                                "settings",
                                "ccp_message_installed",
                                &[("target", id), ("scope", &scope.as_cli_arg())],
                            ),
                        );
                    }
                    PluginOp::Enable => "ccp_message_action_enable",
                    PluginOp::Disable => "ccp_message_action_disable",
                    PluginOp::Uninstall => "ccp_message_action_uninstall",
                    PluginOp::Update => "ccp_message_action_update",
                };
                Self::Change(tf("settings", key, &[("id", id)]))
            }
            Task::Bulk => Self::Bulk,
            Task::Marketplace(op) => Self::Change(match op {
                Market::Add { source, .. } => tf(
                    "settings",
                    "ccp_message_marketplace_added",
                    &[("source", source)],
                ),
                Market::Remove(name) => tf(
                    "settings",
                    "ccp_message_marketplace_removed",
                    &[("name", name)],
                ),
                Market::Update(Some(name)) => tf(
                    "settings",
                    "ccp_message_marketplace_updated",
                    &[("name", name)],
                ),
                Market::Update(None) => s_t(match tab {
                    Tab::Available => "ccp_message_marketplaces_refreshed",
                    Tab::Marketplaces => "ccp_message_all_marketplaces_updated",
                    Tab::Installed => "ccp_message_marketplaces_refreshed_for_updates",
                })
                .into(),
            }),
            Task::Save { id, server, .. } => {
                let text = match server {
                    Some(name) => tf(
                        "settings",
                        "ccp_message_channel_config_saved",
                        &[("server", name)],
                    ),
                    None => tf("settings", "ccp_message_config_saved", &[("id", id)]),
                };
                Self::Save(text, id.clone(), server.clone())
            }
        }
    }
}

impl State {
    pub(super) fn set_repo(&mut self, s: &mut AppState, repo: Option<String>) {
        self.repo = repo;
        self.intent = None;
        self.error = None;
        self.message = None;
        self.config = None;
        self.expanded = None;
        self.plugins = None;
        self.submit(s, Task::List);
    }

    fn validate(&self, task: &Task) -> Result<(), String> {
        let scope = match task {
            Task::Change(PluginOp::Install, id, scope) => {
                if id.trim().is_empty() {
                    return Err(s_t("ccp_error_enter_plugin_identifier").into());
                }
                if backend::requires_repo(*scope)
                    && let Some(Ok(data)) = &self.plugins
                    && let Some(other) = data.catalog.installed.iter().find(|p| {
                        !backend::requires_repo(p.scope)
                            && (p.plugin_id.eq_ignore_ascii_case(id)
                                || p.name.eq_ignore_ascii_case(id))
                    })
                {
                    return Err(tf(
                        "settings",
                        "ccp_error_already_installed_global",
                        &[
                            ("id", &other.plugin_id),
                            ("scope", &other.scope.as_cli_arg()),
                        ],
                    ));
                }
                *scope
            }
            Task::Marketplace(Market::Add { source, scope }) => {
                if source.trim().is_empty() {
                    return Err(s_t("ccp_error_enter_marketplace_source").into());
                }
                *scope
            }
            Task::Change(_, _, scope) => *scope,
            _ => return Ok(()),
        };
        if backend::requires_repo(scope) && self.repo.is_none() {
            return Err(s_t("ccp_error_select_local_repo").into());
        }
        Ok(())
    }

    pub(super) fn submit(&mut self, s: &mut AppState, task: Task) {
        if let Some(cmd) = self.start(task) {
            send(s, cmd);
        }
    }

    pub(in crate::views::settings::sections::system) fn start(
        &mut self,
        task: Task,
    ) -> Option<Cmd> {
        if self.pending.is_some() {
            return None;
        }
        if !matches!(task, Task::List | Task::Configure(_)) {
            self.error = None;
            self.message = None;
        }
        if let Err(e) = self.validate(&task) {
            self.error = Some(e);
            return None;
        }
        self.pending = Some(Pending::for_task(&task, self.tab));
        self.serial = self.serial.wrapping_add(1);
        Some(Cmd::ClaudePlugins(Request {
            serial: self.serial,
            repo: self.repo.clone(),
            task,
        }))
    }

    pub(in crate::views::settings::sections::system) fn finish(
        &mut self,
        serial: u64,
        result: Result<Reply, String>,
    ) -> Option<Cmd> {
        if self.serial != serial {
            return None;
        }
        let pending = self.pending.take()?;
        if result.is_ok() && !matches!(pending, Pending::List | Pending::Configure) {
            self.intent = None;
        }
        match result {
            Err(e) => {
                if let Pending::Save(_, _, server) = &pending
                    && let Some(editor) = &mut self.config
                {
                    editor.feedback(server.as_deref(), Err(e));
                } else if matches!(pending, Pending::List) {
                    self.plugins = Some(Err(e));
                } else {
                    self.error = Some(e);
                }
                return None;
            }
            Ok(Reply::Listings(data)) => {
                if self.expanded.as_ref().is_some_and(|(id, scope)| {
                    !data
                        .catalog
                        .installed
                        .iter()
                        .any(|p| &p.plugin_id == id && &p.scope == scope)
                }) {
                    self.expanded = None;
                    self.config = None;
                }
                self.card_heights = Default::default();
                self.plugins = Some(Ok(data));
                return None;
            }
            Ok(Reply::Configuration(config)) => {
                if self
                    .expanded
                    .as_ref()
                    .is_some_and(|(id, _)| id == &config.plugin_id)
                {
                    self.config = Some(configuration::Editor::new(*config, self.config.take()));
                }
                return None;
            }
            Ok(Reply::Bulk(r)) => {
                self.message = Some(if r.attempted == 0 {
                    s_t("ccp_message_no_updates_needed").into()
                } else {
                    let plugins = tf("settings", "ccp_count_plugin", &[("count", &r.attempted)]);
                    let updates = tf("settings", "ccp_count_update", &[("count", &r.succeeded)]);
                    tf(
                        "settings",
                        "ccp_message_update_all_result",
                        &[("plugins", &plugins), ("updates", &updates)],
                    )
                });
                if !r.failed.is_empty() {
                    let mut errors = r.failed.iter().take(3).cloned().collect::<Vec<_>>();
                    if r.failed.len() > 3 {
                        errors.push(tf(
                            "settings",
                            "ccp_failures_more",
                            &[("count", &(r.failed.len() - 3))],
                        ));
                    }
                    self.error = Some(format!(
                        "{}\n{}",
                        s_t("ccp_error_updates_failed"),
                        errors.join("\n")
                    ));
                }
            }
            Ok(Reply::Changed) => match pending {
                Pending::Install(target, message) => {
                    if self.available.target.trim() == target {
                        self.available.target.clear();
                    }
                    self.message = Some(message);
                }
                Pending::Change(message) => self.message = Some(message),
                Pending::Save(message, id, server) => {
                    if let Some(editor) = &mut self.config {
                        editor.feedback(server.as_deref(), Ok(message));
                    }
                    return self.start(Task::Configure(id));
                }
                _ => {}
            },
        }
        self.start(Task::List)
    }
}
