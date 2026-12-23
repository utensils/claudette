//! Workspaces › Git and branches: branch prefix mode,
//! delete branch on archive, CI auto-fix (model, prompt template,
//! cooldown), and the project view's issues & PRs switch.

use egui::{Id, Ui, pos2};

use super::{Cmd, kit, send};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::fonts::{Weight, mono};
use crate::views::Cx;
use crate::views::settings::registry::{default_of, is_key_modified};
use crate::views::settings::widgets::{self, INPUT_H, INPUT_MIN_W, Row, row, select, select_width};

#[derive(Debug, Default)]
pub struct GitState {
    /// `get_git_username` (`Some(None)`: no git user).
    pub username: Option<Option<String>>,
    pub requested: bool,
    pub custom_prefix: String,
    pub ci_prompt: String,
    pub ci_cooldown: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixMode {
    Username,
    Custom,
    None,
}

impl PrefixMode {
    /// Unknown or missing values read as the default (`username`).
    pub fn from_setting(v: Option<&str>) -> Self {
        match v {
            Some("custom") => Self::Custom,
            Some("none") => Self::None,
            _ => Self::Username,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Username => "username",
            Self::Custom => "custom",
            Self::None => "none",
        }
    }
}

/// `usernameLabel`.
pub fn username_label(username: Option<&str>) -> String {
    match username {
        Some(u) => tf("settings", "git_prefix_username", &[("username", &u)]),
        None => t("settings", "git_prefix_username_no_git").to_string(),
    }
}

/// JS `parseInt(text, 10)`: optional sign and leading digits after
/// whitespace; `None` for NaN.
pub fn parse_int(text: &str) -> Option<i64> {
    let s = text.trim_start();
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let n: i64 = digits.parse().ok()?;
    Some(if neg { -n } else { n })
}

/// `handleCiCooldownBlur`: NaN → 300, then clamp to 60..=3600.
pub fn clamp_cooldown(text: &str) -> i64 {
    parse_int(text).unwrap_or(300).clamp(60, 3600)
}

const CI_PROMPT_PLACEHOLDER: &str = "CI has failed on this branch. Please analyze the failures and fix the issues.\n\n## Failed checks\n{{failed_checks}}\n\n## Failure logs\n{{failure_logs}}\n\nBranch: {{branch}}\nPR: {{pr_title}} ({{pr_url}})\n\nInvestigate the failing checks, identify the root cause, and make the necessary code changes to fix the CI failures.";

fn get<'a>(s: &'a AppState, key: &str) -> &'a str {
    s.settings.get(key).map(String::as_str).unwrap_or("")
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let st = |k: &'static str| t("settings", k);
    if !s.settings_ui.workspace.git.requested {
        s.settings_ui.workspace.git.requested = true;
        send(s, Cmd::GitUsername);
    }
    widgets::section_title(ui, t_, st("nav_git_branches"));

    branch_prefix(ui, s, cx);

    // Delete branch on archive (+ the warning while on).
    let on = super::bool_setting(s, "git_delete_branch_on_archive");
    super::toggle_row(
        ui,
        s,
        cx,
        "git-delete-branch",
        "git_delete_branch_on_archive",
        st("git_delete_branch"),
        st("git_delete_branch_desc"),
    );
    if on && super::bool_setting(s, "git_delete_branch_on_archive") {
        ui.add_space(4.0);
        kit::hint(ui, st("git_delete_warning"), 13.0, t_.c.status_stopped);
        ui.add_space(8.0);
    }

    kit::subsection_title(ui, t_, st("git_ci_automation_heading"));
    super::toggle_row(
        ui,
        s,
        cx,
        "ci-auto-fix",
        "ci_auto_fix_enabled",
        st("git_ci_auto_fix"),
        st("git_ci_auto_fix_desc"),
    );
    if super::bool_setting(s, "ci_auto_fix_enabled") {
        ci_model(ui, s, cx);
        ci_prompt(ui, s, cx);
        ci_cooldown(ui, s, cx);
    }

    kit::subsection_title(ui, t_, st("git_project_view_section"));
    super::toggle_row(
        ui,
        s,
        cx,
        "project-view-issues-prs",
        "project_view_issues_prs_enabled",
        st("git_project_view_issues_prs"),
        st("git_project_view_issues_prs_desc"),
    );
}

fn branch_prefix(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let st = |k: &'static str| t("settings", k);
    let mode =
        PrefixMode::from_setting(s.settings.get("git_branch_prefix_mode").map(String::as_str));
    let input_id = Id::unique("git-custom-prefix");
    if !ui.memory(|m| m.has_focus(input_id)) {
        s.settings_ui.workspace.git.custom_prefix = get(s, "git_branch_prefix_custom").to_string();
    }
    let username = s.settings_ui.workspace.git.username.clone().flatten();
    let user_label = username_label(username.as_deref());
    let custom_h = if mode == PrefixMode::Custom {
        4.0 + INPUT_H
    } else {
        0.0
    };
    let h = 3.0 * kit::RADIO_HEIGHT + custom_h;
    let mut picked = None;
    let mut commit_custom = false;
    let buf = &mut s.settings_ui.workspace.git.custom_prefix;
    let out = row(
        ui,
        t_,
        Row::new("branch-prefix", st("git_branch_prefix"))
            .desc(st("git_branch_prefix_desc"))
            .modified(is_key_modified(
                "git_branch_prefix_mode",
                Some(mode.as_str()),
            ))
            .stacked()
            .control(ui.available_width(), h),
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if kit::radio(
                    ui,
                    t_,
                    mode == PrefixMode::Username,
                    &user_label,
                    None,
                    true,
                )
                .clicked()
                {
                    picked = Some(PrefixMode::Username);
                }
                if kit::radio(
                    ui,
                    t_,
                    mode == PrefixMode::Custom,
                    st("git_prefix_custom"),
                    None,
                    true,
                )
                .clicked()
                {
                    picked = Some(PrefixMode::Custom);
                }
                if mode == PrefixMode::Custom {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        let w = 260.0_f32.min(ui.available_width());
                        let r = widgets::text_field(
                            ui,
                            t_,
                            input_id,
                            buf,
                            st("git_prefix_placeholder"),
                            w,
                        );
                        commit_custom = r.lost_focus();
                    });
                }
                if kit::radio(
                    ui,
                    t_,
                    mode == PrefixMode::None,
                    st("git_prefix_none"),
                    None,
                    true,
                )
                .clicked()
                {
                    picked = Some(PrefixMode::None);
                }
            });
        },
    );
    if commit_custom {
        let v = s.settings_ui.workspace.git.custom_prefix.clone();
        s.set_setting("git_branch_prefix_custom", v);
    }
    if out.reset {
        picked = Some(PrefixMode::Username);
    }
    if let Some(m) = picked {
        s.set_setting("git_branch_prefix_mode", m.as_str());
    }
}

/// The model select: `""` (default) or a registry model, stored as the id
/// plus its provider (`""` for Claude Code's own models).
fn ci_model(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let st = |k: &'static str| t("settings", k);
    let model = get(s, "ci_auto_fix_model").to_string();
    let provider = get(s, "ci_auto_fix_model_provider").to_string();
    let selected = match (model.is_empty(), provider.is_empty()) {
        (true, _) => String::new(),
        (false, true) => model.clone(),
        (false, false) => format!("{provider}/{model}"),
    };
    let models = crate::views::chat::model_picker::registry(&s.agents.backends, s.agents.gates);
    let mut opts: Vec<(String, String, String, String)> = vec![(
        String::new(),
        st("git_ci_model_default").to_string(),
        String::new(),
        String::new(),
    )];
    for m in &models {
        let (value, label, prov) = match &m.backend_id {
            Some(b) => (
                format!("{b}/{}", m.id),
                format!("{} ({})", m.label, m.group),
                b.clone(),
            ),
            None => (m.id.clone(), m.label.clone(), String::new()),
        };
        opts.push((value, label, m.id.clone(), prov));
    }
    let options: Vec<(&str, &str)> = opts.iter().map(|o| (o.0.as_str(), o.1.as_str())).collect();
    let labels: Vec<&str> = options.iter().map(|o| o.1).collect();
    let width = select_width(ui, &labels).min(ui.available_width());
    let mut picked: Option<String> = None;
    let out = row(
        ui,
        t_,
        Row::new("ci-model", st("git_ci_model"))
            .desc(st("git_ci_model_hint"))
            .modified(
                is_key_modified("ci_auto_fix_model", Some(&model))
                    || is_key_modified("ci_auto_fix_model_provider", Some(&provider)),
            )
            .stacked()
            .control(width, INPUT_H),
        |ui| {
            picked = select(
                ui,
                t_,
                Id::unique("ci-model-select"),
                &selected,
                &options,
                width,
            )
            .map(str::to_string)
        },
    );
    if out.reset {
        picked = Some(String::new());
    }
    if let Some(v) = picked
        && let Some(o) = opts.iter().find(|o| o.0 == v)
    {
        s.set_setting("ci_auto_fix_model", o.2.clone());
        s.set_setting("ci_auto_fix_model_provider", o.3.clone());
    }
}

fn ci_prompt(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let id = Id::unique("ci-prompt");
    if !ui.memory(|m| m.has_focus(id)) {
        s.settings_ui.workspace.git.ci_prompt = get(s, "ci_auto_fix_prompt").to_string();
    }
    let modified = is_key_modified(
        "ci_auto_fix_prompt",
        Some(&s.settings_ui.workspace.git.ci_prompt),
    );
    let buf = &mut s.settings_ui.workspace.git.ci_prompt;
    let mut commit = false;
    let out = row(
        ui,
        t_,
        Row::new("ci-prompt", t("settings", "git_ci_prompt_template"))
            .desc(t("settings", "git_ci_prompt_template_hint"))
            .modified(modified)
            .stacked()
            .control(ui.available_width(), 10.0 * 20.0 + 10.0),
        |ui| {
            let r = widgets::text_area(ui, t_, id, buf, 10, true, "");
            if buf.is_empty() && !r.has_focus() {
                let g = widgets::galley_wrapped(
                    ui,
                    CI_PROMPT_PLACEHOLDER,
                    mono(12.5, Weight::Regular),
                    t_.c.text_dim,
                    r.rect.width(),
                    20.0,
                );
                ui.painter().with_clip_rect(r.rect).galley(
                    pos2(r.rect.left(), r.rect.top()),
                    g,
                    t_.c.text_dim,
                );
            }
            commit = r.lost_focus();
        },
    );
    if commit {
        let v = s.settings_ui.workspace.git.ci_prompt.clone();
        s.set_setting("ci_auto_fix_prompt", v);
    }
    if out.reset {
        s.settings_ui.workspace.git.ci_prompt.clear();
        s.set_setting("ci_auto_fix_prompt", "");
    }
}

fn ci_cooldown(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let key = "ci_auto_fix_cooldown_seconds";
    let id = Id::unique("ci-cooldown");
    let persisted = s
        .settings
        .get(key)
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| default_of(key).to_string());
    if !ui.memory(|m| m.has_focus(id)) {
        s.settings_ui.workspace.git.ci_cooldown = persisted.clone();
    }
    let buf = &mut s.settings_ui.workspace.git.ci_cooldown;
    let mut commit = false;
    let out = row(
        ui,
        t_,
        Row::new("ci-cooldown", t("settings", "git_ci_cooldown"))
            .desc(t("settings", "git_ci_cooldown_hint"))
            .modified(is_key_modified(key, Some(&persisted)))
            .control(INPUT_MIN_W, INPUT_H),
        |ui| {
            commit = widgets::text_field(ui, t_, id, buf, "", INPUT_MIN_W).lost_focus();
        },
    );
    if commit {
        let v = clamp_cooldown(&s.settings_ui.workspace.git.ci_cooldown).to_string();
        s.settings_ui.workspace.git.ci_cooldown = v.clone();
        s.set_setting(key, v);
    }
    if out.reset {
        s.set_setting(key, default_of(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_modes_read_like_react() {
        assert_eq!(PrefixMode::from_setting(None), PrefixMode::Username);
        assert_eq!(
            PrefixMode::from_setting(Some("bogus")),
            PrefixMode::Username
        );
        assert_eq!(PrefixMode::from_setting(Some("custom")), PrefixMode::Custom);
        assert_eq!(PrefixMode::from_setting(Some("none")), PrefixMode::None);
        for m in [PrefixMode::Username, PrefixMode::Custom, PrefixMode::None] {
            assert_eq!(PrefixMode::from_setting(Some(m.as_str())), m);
        }
        assert_eq!(username_label(Some("jdoe")), "Git username (jdoe)");
        assert_eq!(username_label(None), "Git username");
    }

    #[test]
    fn cooldown_parses_like_parse_int_and_clamps() {
        assert_eq!(parse_int("  42abc"), Some(42));
        assert_eq!(parse_int("-7"), Some(-7));
        assert_eq!(parse_int("abc"), None);
        assert_eq!(clamp_cooldown(""), 300);
        assert_eq!(clamp_cooldown("10"), 60);
        assert_eq!(clamp_cooldown("99999"), 3600);
        assert_eq!(clamp_cooldown("120.9"), 120);
    }
}
