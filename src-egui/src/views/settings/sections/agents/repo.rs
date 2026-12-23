//! The per-repository settings page: name, base branch and remote, setup /
//! archive scripts (beside the read-only `.claudette.json` values), Claude
//! accounts, custom instructions, the repository's pinned prompts and CLI
//! flag overrides, branch rename preferences, MCP servers, archive-on-merge
//! and CI auto-fix overrides.
//!
//! Required inputs (`required_inputs`), worktree discovery (the Import
//! worktrees dialog) and Remove repository (with its confirmation) go
//! through `repo_ops`.
//!
//! Archived workspaces share the dashboard and Storage cleanup dialog.

use claudette::model::{ClaudeAccount, Repository, RepositoryClaudeAccounts};
use egui::{Id, Ui};

use super::kit::{self, s_t, send};
use crate::backend::settings::agents::ops::RepoFields;
use crate::backend::settings::agents::{Cmd, RepoData, Update};
use crate::i18n::tf;
use crate::repo_ops::RepoAction;
use crate::state::{Action, AppState};
use crate::theme::fonts::Weight;
use crate::views::Cx;
use crate::views::settings::widgets::{self, Row, row};

#[derive(Debug, Default)]
pub struct RepoUi {
    requested: Option<String>,
    pub(super) data: Option<(String, RepoData)>,
    form: Option<Form>,
    error: Option<String>,
    /// The account assignment to restore if a save fails.
    accounts_before: Option<RepositoryClaudeAccounts>,
    pub(super) review: super::review::ReviewForm,
}

impl RepoUi {
    pub fn remount(&mut self) {
        self.requested = None;
        self.form = None;
        self.error = None;
    }
}

/// Save text still in a field when the page is left.
pub(super) fn flush(s: &mut AppState) {
    if let Some(repo) = s.settings_ui.agents.repo.requested.clone() {
        super::review::save(s, &repo);
    }
    let Some(f) = s.settings_ui.agents.repo.form.as_mut() else {
        return;
    };
    let changed = f.commit_text();
    let key = format!("repo:{}:ci_auto_fix_prompt", f.fields.id);
    let prompt = f.ci_prompt.clone();
    if changed {
        save(s);
    }
    if s.settings.get(&key).map_or("", String::as_str) != prompt {
        s.set_setting(&key, prompt);
    }
}

#[derive(Debug, Clone)]
struct Form {
    fields: RepoFields,
    name: String,
    setup: String,
    archive: String,
    instructions: String,
    branch_prefs: String,
    ci_prompt: String,
}

impl Form {
    /// Move the text buffers into the fields; true when one differed.
    fn commit_text(&mut self) -> bool {
        let name = self.name.trim();
        let mut changed = !name.is_empty() && name != self.fields.name;
        let setup = normalize_script(&self.setup);
        let archive = normalize_script(&self.archive);
        for (text, field) in [
            (&setup, &mut self.fields.setup_script),
            (&archive, &mut self.fields.archive_script),
            (&self.instructions, &mut self.fields.custom_instructions),
            (
                &self.branch_prefs,
                &mut self.fields.branch_rename_preferences,
            ),
        ] {
            if opt(text) != field.as_deref().and_then(opt) {
                *field = opt(text);
                changed = true;
            }
        }
        changed
    }

    fn of(r: &Repository, ci_prompt: String) -> Self {
        Self {
            fields: RepoFields::of(r),
            name: r.name.clone(),
            setup: r.setup_script.clone().unwrap_or_default(),
            archive: r.archive_script.clone().unwrap_or_default(),
            instructions: r.custom_instructions.clone().unwrap_or_default(),
            branch_prefs: r.branch_rename_preferences.clone().unwrap_or_default(),
            ci_prompt,
        }
    }
}

/// `normalizeShellScriptInput`: straight quotes for pasted smart quotes.
pub fn normalize_script(v: &str) -> String {
    v.replace(['\u{201c}', '\u{201d}'], "\"")
        .replace(['\u{2018}', '\u{2019}'], "'")
}

/// `toggleRepositoryAccount`: disabling the default resets it to the
/// system login, so the stored default is always enabled.
pub fn toggle_account(
    cur: &RepositoryClaudeAccounts,
    id: &str,
    on: bool,
) -> RepositoryClaudeAccounts {
    let mut ids: Vec<String> = cur
        .account_ids
        .iter()
        .filter(|x| *x != id)
        .cloned()
        .collect();
    if on {
        ids.push(id.to_string());
    }
    let default = if !on && cur.default_account_id.as_deref() == Some(id) {
        None
    } else {
        cur.default_account_id.clone()
    };
    RepositoryClaudeAccounts {
        account_ids: ids,
        default_account_id: default,
    }
}

fn opt(v: &str) -> Option<String> {
    let t = v.trim();
    (!t.is_empty()).then(|| t.to_string())
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let r = &mut s.settings_ui.agents.repo;
    match u {
        Update::Repo { repo_id, data } if r.requested.as_ref() == Some(&repo_id) => {
            r.data = Some((repo_id, *data));
        }
        Update::RepoSaved(Ok(repo)) => {
            r.error = None;
            let id = repo.id.clone();
            if let Some(slot) = s.repos.iter_mut().find(|x| x.id == id) {
                let valid = slot.path_valid;
                *slot = *repo;
                slot.path_valid = valid;
            }
            // Re-resolve the base branch the workspace chrome caches.
            s.base_branches.remove(&id);
        }
        Update::RepoSaved(Err(e)) | Update::RepoError(e) => r.error = Some(e),
        Update::RepoAccounts { repo_id, result } => {
            let before = r.accounts_before.take();
            let failed = result.is_err();
            if let Some((id, d)) = r.data.as_mut()
                && *id == repo_id
                && let Some(a) = result.ok().or(before)
            {
                d.accounts = Some(a);
            }
            if failed {
                s.toasts.push(
                    crate::backend::ToastKind::Error,
                    s_t("repo_claude_accounts_save_failed"),
                );
            }
        }
        _ => {}
    }
}

fn save(s: &mut AppState) {
    let Some(f) = s.settings_ui.agents.repo.form.as_mut() else {
        return;
    };
    let name = f.name.trim().to_string();
    if name.is_empty() {
        return;
    }
    f.fields.name = name;
    let fields = f.fields.clone();
    send(s, Cmd::SaveRepo(Box::new(fields)));
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str) {
    let t_ = cx.t;
    let Some(repo) = s.repos.iter().find(|r| r.id == repo_id).cloned() else {
        widgets::section_title(ui, t_, s_t("repo_not_found"));
        return;
    };
    if s.settings_ui.agents.repo.requested.as_deref() != Some(repo_id) {
        let ci_prompt = s
            .settings
            .get(&format!("repo:{repo_id}:ci_auto_fix_prompt"))
            .cloned()
            .unwrap_or_default();
        let r = &mut s.settings_ui.agents.repo;
        r.requested = Some(repo_id.to_string());
        r.form = Some(Form::of(&repo, ci_prompt));
        r.error = None;
        send(s, Cmd::LoadRepo(repo_id.to_string()));
        send(s, Cmd::LoadAccounts);
        super::review::load(s, repo_id);
    }
    let data = s
        .settings_ui
        .agents
        .repo
        .data
        .as_ref()
        .filter(|(id, _)| id == repo_id)
        .map(|(_, d)| d.clone())
        .unwrap_or_default();

    header(ui, s, cx, &repo);
    branch_rows(ui, s, cx, &data);
    scripts(ui, s, cx, &data);

    // `<EnvPanel target={{ kind: "repo", repo_id }} />` sits here, under
    // the "Environment" field label.
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_environment"));
        ui.add_space(8.0);
        crate::views::settings::sections::workspace::env_panel::show(ui, s, cx, repo_id);
    });

    super::required_inputs::show(ui, s, cx, repo_id);
    accounts(ui, s, cx, repo_id, &data);
    instructions(ui, s, cx, &data);

    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("pinned_prompts_repo_label"));
        kit::hint(ui, t_, s_t("pinned_prompts_repo_description"));
        ui.add_space(8.0);
        super::pinned_prompts::manager(ui, s, cx, Some(repo_id), &repo.name);
        super::pinned_prompts::inherited_globals(ui, s, cx, repo_id);
    });
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("claude_flags_repo_label"));
        kit::hint(ui, t_, s_t("claude_flags_repo_description"));
        ui.add_space(8.0);
        super::claude_flags::editor(ui, s, cx, Some(repo_id));
    });
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_branch_rename"));
        kit::hint(ui, t_, s_t("repo_branch_rename_hint"));
        ui.add_space(8.0);
        if let Some(f) = s.settings_ui.agents.repo.form.as_mut() {
            let r = widgets::text_area(
                ui,
                t_,
                Id::unique("repo-branch-prefs"),
                &mut f.branch_prefs,
                3,
                true,
                s_t("repo_branch_rename_placeholder"),
            );
            if r.lost_focus() {
                f.fields.branch_rename_preferences = opt(&f.branch_prefs);
                save(s);
            }
        }
    });
    mcp(ui, s, cx, repo_id, &data);
    overrides(ui, s, cx, repo_id);
    super::review::show(ui, s, cx, repo_id);

    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_worktree_discovery"));
        kit::hint(ui, t_, s_t("repo_worktree_discovery_hint"));
        ui.add_space(8.0);
        let scanning = s
            .repo_ops
            .import
            .as_ref()
            .is_some_and(|d| d.repo_id == repo_id);
        ui.horizontal(|ui| {
            if kit::button(ui, t_, s_t("repo_worktree_discover"), !scanning).clicked() {
                s.act(Action::Repo(RepoAction::Discover(repo_id.to_string())));
            }
        });
    });
    let archived = s
        .workspaces
        .iter()
        .filter(|w| {
            w.repository_id == repo_id && w.status == claudette::model::WorkspaceStatus::Archived
        })
        .count();
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_workspace_cleanup_label"));
        let key = if archived == 1 {
            "repo_workspace_cleanup_hint_singular"
        } else {
            "repo_workspace_cleanup_hint_plural"
        };
        kit::hint(ui, t_, &tf("settings", key, &[("count", &archived)]));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if kit::button(ui, t_, s_t("repo_workspace_cleanup_button"), archived > 0).clicked() {
                crate::cleanup::open(s, Some(repo_id.to_owned()));
            }
        });
    });
    ui.add_space(20.0);
    kit::text(
        ui,
        s_t("repo_danger_zone"),
        14.0,
        Weight::Medium,
        t_.c.status_stopped,
    );
    ui.add_space(8.0);
    let removing = s.repo_ops.removing.contains(repo_id);
    ui.horizontal(|ui| {
        let label = if removing {
            crate::i18n::t("modals", "remove_repo_removing")
        } else {
            s_t("repo_remove_repo")
        };
        if kit::danger_button(ui, t_, label, !removing).clicked() {
            s.act(Action::Repo(RepoAction::AskRemove(repo_id.to_string())));
        }
    });
    if let Some(e) = s.settings_ui.agents.repo.error.clone() {
        kit::error(ui, t_, &e);
    }
}

fn header(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: &Repository) {
    let t_ = cx.t;
    let mut commit = false;
    let open_id = Id::unique(("repo-icon-picker", &repo.id));
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    // The form's copy is the latest pick (the saved repo follows on reply).
    let icon = s
        .settings_ui
        .agents
        .repo
        .form
        .as_ref()
        .map_or(repo.icon.clone(), |f| f.fields.icon.clone())
        .unwrap_or_default();
    let mut anchor = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::click());
        crate::views::settings::a11y::button(&resp, s_t("repo_change_icon_aria"));
        ui.painter().rect(
            rect,
            crate::ui::primitives::radius(8.0),
            if resp.hovered() {
                t_.c.hover_bg
            } else {
                t_.c.selected_bg
            },
            egui::Stroke::new(1.0, t_.c.divider),
            egui::StrokeKind::Inside,
        );
        if icon.trim().is_empty() {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "+",
                crate::theme::fonts::sans(18.0, Weight::Regular),
                t_.c.text_muted,
            );
        } else {
            super::repo_icon::paint(
                ui.painter(),
                egui::Rect::from_center_size(rect.center(), egui::vec2(20.0, 20.0)),
                &icon,
                t_.c.text_primary,
            );
        }
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(s_t("repo_change_icon_title"));
        if resp.clicked() {
            open = !open;
        }
        anchor = Some(resp);
        if let Some(f) = s.settings_ui.agents.repo.form.as_mut() {
            let w = ui.available_width();
            let r = ui.add_sized(
                egui::vec2(w, 32.0),
                egui::TextEdit::singleline(&mut f.name)
                    .id(Id::unique("repo-name"))
                    .frame(egui::Frame::NONE)
                    .font(crate::theme::fonts::sans(22.0, Weight::Medium))
                    .text_color(t_.c.text_primary),
            );
            crate::views::settings::a11y::label(ui.ctx(), r.id, s_t("repo_display_name_aria"));
            commit = r.lost_focus();
        }
    });
    // `.iconPickerPopover`: floats over the page, closes on an outside click.
    if let Some(anchor) = anchor {
        let frame = egui::Frame::NONE
            .fill(t_.c.sidebar_bg)
            .stroke(egui::Stroke::new(1.0, t_.c.divider))
            .corner_radius(crate::ui::primitives::radius(t_.radii.lg))
            .shadow(t_.shadow_md.to_egui())
            .inner_margin(egui::Margin::same(8));
        let picked = egui::Popup::from_response(&anchor)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .gap(4.0)
            .frame(frame)
            .show(|ui| super::repo_icon::picker(ui, cx, &icon))
            .and_then(|r| r.inner);
        if let Some(pick) = picked {
            open = false;
            if let Some(f) = s.settings_ui.agents.repo.form.as_mut() {
                f.fields.icon = opt(&pick);
                commit = true;
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
    ui.add_space(32.0);
    if commit {
        save(s);
    }
}

/// WebKit measures .settingControl select at 30.2 points at 15/13 zoom.
const REPO_SELECT_H: f32 = 26.;

fn branch_rows(ui: &mut Ui, s: &mut AppState, cx: &Cx, data: &RepoData) {
    let t_ = cx.t;
    let Some(f) = s.settings_ui.agents.repo.form.as_ref() else {
        return;
    };
    let base = f.fields.base_branch.clone().unwrap_or_default();
    let remote = f.fields.default_remote.clone().unwrap_or_default();
    let mut picked_base = None;
    let mut picked_remote = None;
    for (which, id, label, desc, current, list) in [
        (
            0,
            "",
            "repo_branch_from",
            "repo_branch_from_desc",
            &base,
            &data.branches,
        ),
        (
            1,
            "",
            "repo_remote_origin",
            "repo_remote_origin_desc",
            &remote,
            &data.remotes,
        ),
    ] {
        // Empty fields mean Git auto-detection. Let a user get back to
        // that state after choosing a specific remote or branch.
        let mut opts = vec![(String::new(), s_t("general_tray_auto").to_string())];
        if !current.is_empty() && !list.contains(current) {
            opts.push((
                current.clone(),
                tf("settings", "repo_branch_missing", &[("branch", current)]),
            ));
        }
        opts.extend(list.iter().map(|b| (b.clone(), b.clone())));
        let opts: Vec<_> = opts
            .iter()
            .map(|(value, label)| (value.as_str(), label.as_str()))
            .collect();
        let labels: Vec<&str> = opts.iter().map(|(_, label)| *label).collect();
        let w = widgets::select_width(ui, &labels);
        let mut pick = None;
        row(
            ui,
            t_,
            Row::new(id, s_t(label))
                .setting_row()
                .desc(s_t(desc))
                .control(w, REPO_SELECT_H),
            |ui| {
                pick = widgets::select_sized(
                    ui,
                    t_,
                    Id::unique(("repo-branch-row", which)),
                    current,
                    &opts,
                    egui::vec2(w, REPO_SELECT_H),
                )
                .map(str::to_owned)
            },
        );
        if which == 0 {
            picked_base = pick;
        } else {
            picked_remote = pick;
        }
    }
    let f = s.settings_ui.agents.repo.form.as_mut().expect("form");
    let mut changed = false;
    if let Some(b) = picked_base {
        f.fields.base_branch = opt(&b);
        changed = true;
    }
    if let Some(r) = picked_remote {
        f.fields.default_remote = opt(&r);
        changed = true;
    }
    if changed {
        save(s);
    }
}

fn scripts(ui: &mut Ui, s: &mut AppState, cx: &Cx, data: &RepoData) {
    let t_ = cx.t;
    let cfg = &data.config;
    for archive in [false, true] {
        let (label, notice, personal, personal_over, hint, auto) = if archive {
            (
                "repo_archive_script",
                "repo_archive_script_override_notice",
                "repo_personal_archive_script",
                "repo_personal_archive_script_overridden",
                "repo_archive_script_hint",
                "repo_archive_autorun_label",
            )
        } else {
            (
                "repo_setup_script",
                "repo_script_override_notice",
                "repo_personal_script",
                "repo_personal_script_overridden",
                "repo_setup_script_hint",
                "repo_autorun_label",
            )
        };
        let from_file = if archive {
            &cfg.archive_script
        } else {
            &cfg.setup_script
        };
        let overrides = cfg.has_config_file && from_file.is_some();
        kit::field_group(ui, t_, |ui| {
            kit::field_label(ui, t_, s_t(label));
            if !archive && let Some(e) = &cfg.parse_error {
                kit::error(ui, t_, e);
            }
            if overrides {
                kit::text(ui, s_t(notice), 12.0, Weight::Regular, t_.c.text_dim);
                ui.add_space(8.0);
            }
            if let Some(v) = from_file
                .as_ref()
                .filter(|v| cfg.has_config_file && !v.is_empty())
            {
                kit::small_label(ui, t_, s_t("repo_from_config"));
                kit::read_only_pre(ui, t_, v);
            }
            kit::small_label(
                ui,
                t_,
                s_t(if overrides { personal_over } else { personal }),
            );
            let Some(f) = s.settings_ui.agents.repo.form.as_mut() else {
                return;
            };
            let buf = if archive {
                &mut f.archive
            } else {
                &mut f.setup
            };
            let example = s_t(if archive {
                "repo_archive_script_placeholder"
            } else {
                "repo_setup_script_placeholder"
            });
            let id = Id::unique(("repo-script", archive));
            let r = ui
                .scope(|ui| {
                    // `.overriddenInput`
                    if overrides {
                        ui.multiply_opacity(0.5);
                    }
                    widgets::text_area(ui, t_, id, buf, 3, true, example)
                })
                .inner;
            if r.changed() {
                *buf = normalize_script(buf);
            }
            let mut dirty = false;
            if r.lost_focus() {
                let v = opt(&normalize_script(buf));
                if archive {
                    f.fields.archive_script = v;
                } else {
                    f.fields.setup_script = v;
                }
                dirty = true;
            }
            kit::hint(ui, t_, s_t(hint));
            ui.add_space(8.0);
            let on = if archive {
                f.fields.archive_script_auto_run
            } else {
                f.fields.setup_script_auto_run
            };
            if kit::checkbox(ui, t_, on, s_t(auto), true) {
                if archive {
                    f.fields.archive_script_auto_run = !on;
                } else {
                    f.fields.setup_script_auto_run = !on;
                }
                dirty = true;
            }
            if dirty {
                save(s);
            }
        });
    }
}

fn accounts(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str, data: &RepoData) {
    let t_ = cx.t;
    let Some(assign) = data.accounts.clone() else {
        return;
    };
    let accounts: Vec<ClaudeAccount> = s.settings_ui.agents.models.accounts.clone();
    let mut next: Option<RepositoryClaudeAccounts> = None;
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_claude_accounts_label"));
        if accounts.is_empty() {
            kit::hint(ui, t_, s_t("repo_claude_accounts_none"));
            return;
        }
        for a in &accounts {
            let on = assign.account_ids.contains(&a.id);
            ui.add_space(8.0);
            if kit::checkbox(ui, t_, on, &a.label, true) {
                next = Some(toggle_account(&assign, &a.id, !on));
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            kit::text_inline(ui, t_, s_t("repo_claude_accounts_default"));
            let mut opts = vec![(
                String::new(),
                s_t("repo_claude_accounts_system_login").to_string(),
            )];
            opts.extend(
                accounts
                    .iter()
                    .filter(|a| assign.account_ids.contains(&a.id))
                    .map(|a| (a.id.clone(), a.label.clone())),
            );
            let current = assign.default_account_id.clone().unwrap_or_default();
            if let Some(v) = kit::select_owned(
                ui,
                t_,
                Id::unique("repo-default-account"),
                &current,
                &opts,
                widgets::INPUT_MIN_W,
            ) {
                next = Some(RepositoryClaudeAccounts {
                    account_ids: assign.account_ids.clone(),
                    default_account_id: (!v.is_empty()).then_some(v),
                });
            }
        });
        kit::hint(ui, t_, s_t("repo_claude_accounts_desc"));
    });
    if let Some(a) = next {
        let r = &mut s.settings_ui.agents.repo;
        if let Some((_, d)) = r.data.as_mut() {
            r.accounts_before = d.accounts.replace(a.clone());
        }
        send(
            s,
            Cmd::SetRepoAccounts {
                repo_id: repo_id.to_string(),
                assignment: a,
            },
        );
    }
}

fn instructions(ui: &mut Ui, s: &mut AppState, cx: &Cx, data: &RepoData) {
    let t_ = cx.t;
    let cfg = &data.config;
    let overrides = cfg.has_config_file && cfg.instructions.is_some();
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_custom_instructions"));
        if overrides {
            kit::text(
                ui,
                s_t("repo_instructions_override_notice"),
                12.0,
                Weight::Regular,
                t_.c.text_dim,
            );
            ui.add_space(8.0);
        }
        if let Some(v) = cfg
            .instructions
            .as_ref()
            .filter(|v| cfg.has_config_file && !v.is_empty())
        {
            kit::small_label(ui, t_, s_t("repo_from_config"));
            kit::read_only_pre(ui, t_, v);
        }
        let label = if overrides {
            "repo_personal_instructions_overridden"
        } else {
            "repo_personal_instructions"
        };
        kit::small_label(ui, t_, s_t(label));
        let Some(f) = s.settings_ui.agents.repo.form.as_mut() else {
            return;
        };
        let r = ui
            .scope(|ui| {
                if overrides {
                    ui.multiply_opacity(0.5);
                }
                widgets::text_area(
                    ui,
                    t_,
                    Id::unique("repo-instructions"),
                    &mut f.instructions,
                    4,
                    true,
                    s_t("repo_custom_instructions_placeholder"),
                )
            })
            .inner;
        let blur = r.lost_focus();
        if blur {
            f.fields.custom_instructions = opt(&f.instructions);
        }
        kit::hint(ui, t_, s_t("repo_custom_instructions_hint"));
        if blur {
            save(s);
        }
    });
}

/// `MCP_SOURCE_LABELS`.
pub fn source_label(s: &str) -> &str {
    match s {
        "user_global_config" => "User (~/.claude.json)",
        "user_project_config" => "User project",
        "project_mcp_json" => "Project (.mcp.json)",
        "repo_local_config" => "Local (.claude.json)",
        "plugin" => "Built-in (always available)",
        other => other,
    }
}

/// The transport badge: `stdio` / `http` / the config's `type`.
pub fn transport(config_json: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(config_json) else {
        return "unknown".into();
    };
    if let Some(t) = v.get("type").and_then(|t| t.as_str()) {
        return t.to_string();
    }
    if v.get("command").is_some() {
        "stdio".into()
    } else if v.get("url").is_some() {
        "http".into()
    } else {
        "unknown".into()
    }
}

mod mcp_row;

fn mcp(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str, data: &RepoData) {
    let t_ = cx.t;
    let mut toggle = None;
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_mcp_servers"));
        kit::hint(ui, t_, s_t("repo_mcp_servers_hint"));
        ui.add_space(8.0);
        if data.mcps.is_empty() {
            kit::hint(ui, t_, s_t("repo_mcp_no_servers"));
        }
        let mut sources: Vec<&str> = Vec::new();
        for m in &data.mcps {
            if !sources.contains(&m.source.as_str()) {
                sources.push(&m.source);
            }
        }
        for (i, src) in sources.into_iter().enumerate() {
            ui.add_space(if i == 0 { 8. } else { 10. });
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(source_label(src))
                                .font(crate::theme::fonts::sans(11., Weight::SemiBold))
                                .extra_letter_spacing(0.22)
                                .line_height(Some(17.))
                                .color(t_.c.text_dim),
                        )
                        .wrap(),
                    );
                });
            ui.add_space(4.);
            for m in data.mcps.iter().filter(|m| m.source == src) {
                if mcp_row::show(ui, s, cx, repo_id, m) {
                    toggle = Some((m.id.clone(), m.name.clone(), !m.enabled));
                }
            }
        }
        ui.add_space(8.0);
        super::net_ui::mcp_actions(ui, s, cx, repo_id, !data.mcps.is_empty());
    });
    if let Some((server_id, name, enabled)) = toggle {
        super::net_ui::toggle(s, repo_id, server_id, name, enabled);
    }
}

/// Archive-on-merge and CI auto-fix overrides (`repo:<id>:…`; "" inherits).
fn overrides(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo_id: &str) {
    let t_ = cx.t;
    let opts = [
        ("inherit", s_t("repo_archive_inherit")),
        ("true", s_t("repo_archive_enabled")),
        ("false", s_t("repo_archive_disabled")),
    ];
    let w = widgets::select_width(ui, &opts.iter().map(|(_, l)| *l).collect::<Vec<_>>());
    let mut ci = "inherit";
    for (key_suffix, label, desc) in [
        (
            "archive_on_merge",
            "repo_archive_on_merge",
            "repo_archive_on_merge_desc",
        ),
        (
            "ci_auto_fix_enabled",
            "repo_ci_auto_fix",
            "repo_ci_auto_fix_desc",
        ),
    ] {
        let key = format!("repo:{repo_id}:{key_suffix}");
        let current = match s.settings.get(&key).map(String::as_str) {
            Some("true") => "true",
            Some("false") => "false",
            _ => "inherit",
        };
        if key_suffix == "ci_auto_fix_enabled" {
            ci = current;
        }
        let mut pick = None;
        row(
            ui,
            t_,
            Row::new("", s_t(label))
                .setting_row()
                .desc(s_t(desc))
                .control(w, REPO_SELECT_H),
            |ui| {
                pick = widgets::select_sized(
                    ui,
                    t_,
                    Id::unique(("repo-override", key_suffix)),
                    current,
                    &opts,
                    egui::vec2(w, REPO_SELECT_H),
                )
            },
        );
        if let Some(v) = pick {
            s.set_setting(&key, if v == "inherit" { "" } else { v });
            if key_suffix == "ci_auto_fix_enabled" {
                ci = v;
            }
        }
    }
    if ci == "false" {
        return;
    }
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("repo_ci_prompt_override"));
        kit::hint(ui, t_, s_t("repo_ci_prompt_override_hint"));
        ui.add_space(8.0);
        let Some(f) = s.settings_ui.agents.repo.form.as_mut() else {
            return;
        };
        let r = widgets::text_area(
            ui,
            t_,
            Id::unique("repo-ci-prompt"),
            &mut f.ci_prompt,
            6,
            true,
            s_t("repo_ci_prompt_override_placeholder"),
        );
        if r.lost_focus() {
            let v = f.ci_prompt.clone();
            s.set_setting(&format!("repo:{repo_id}:ci_auto_fix_prompt"), v);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_late_project_load_keeps_current_page_intact() {
        let mut s = AppState::default();
        let r = &mut s.settings_ui.agents.repo;
        r.requested = Some("new".into());
        r.data = Some(("new".into(), RepoData::default()));
        apply_update(
            &mut s,
            Update::Repo {
                repo_id: "old".into(),
                data: Box::default(),
            },
        );
        assert_eq!(s.settings_ui.agents.repo.data.unwrap().0, "new");
    }

    #[test]
    fn leaving_commits_only_edited_text() {
        let fields = RepoFields {
            id: "r".into(),
            name: "n".into(),
            icon: None,
            setup_script: Some("make\n".into()),
            archive_script: None,
            custom_instructions: None,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
        };
        let mut f = Form {
            fields,
            name: "n".into(),
            setup: "make\n".into(),
            archive: String::new(),
            instructions: String::new(),
            branch_prefs: String::new(),
            ci_prompt: String::new(),
        };
        assert!(!f.commit_text());
        f.instructions = " be brief ".into();
        assert!(f.commit_text());
        assert_eq!(f.fields.custom_instructions.as_deref(), Some("be brief"));
    }

    #[test]
    fn a_failed_account_save_restores_the_assignment() {
        let mut s = AppState::default();
        let r = &mut s.settings_ui.agents.repo;
        let data = RepoData {
            accounts: Some(RepositoryClaudeAccounts {
                account_ids: vec!["new".into()],
                default_account_id: None,
            }),
            ..RepoData::default()
        };
        r.data = Some(("r".into(), data));
        r.accounts_before = Some(RepositoryClaudeAccounts {
            account_ids: Vec::new(),
            default_account_id: None,
        });
        apply_update(
            &mut s,
            Update::RepoAccounts {
                repo_id: "r".into(),
                result: Err("no".into()),
            },
        );
        let d = s.settings_ui.agents.repo.data.unwrap().1;
        assert!(d.accounts.unwrap().account_ids.is_empty());
    }

    #[test]
    fn account_toggles_keep_the_default_enabled() {
        let cur = RepositoryClaudeAccounts {
            account_ids: vec!["a".into(), "b".into()],
            default_account_id: Some("a".into()),
        };
        let off = toggle_account(&cur, "a", false);
        assert_eq!(off.account_ids, ["b"]);
        assert_eq!(
            off.default_account_id, None,
            "default falls back to the system login"
        );
        let on = toggle_account(&off, "c", true);
        assert_eq!(on.account_ids, ["b", "c"]);
        let other = toggle_account(&cur, "b", false);
        assert_eq!(other.default_account_id.as_deref(), Some("a"));
    }

    #[test]
    fn scripts_and_transports() {
        assert_eq!(
            normalize_script("echo \u{201c}hi\u{201d} \u{2018}x\u{2019}"),
            "echo \"hi\" 'x'"
        );
        assert_eq!(transport(r#"{"command":"npx"}"#), "stdio");
        assert_eq!(transport(r#"{"url":"https://x"}"#), "http");
        assert_eq!(transport(r#"{"url":"https://x","type":"sse"}"#), "sse");
        assert_eq!(transport("nope"), "unknown");
        assert_eq!(source_label("project_mcp_json"), "Project (.mcp.json)");
    }
}
