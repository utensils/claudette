//! Agents › Pinned prompts: the prompt list in
//! composer order beside an editor that autosaves. The same manager runs on
//! the repository page for that repository's prompts, with the inherited
//! global prompts listed under it.
//!

use std::collections::{HashMap, HashSet};

use claudette::model::PinnedPrompt;
use egui::Ui;

use super::kit::{self, s_t, send};
use super::pinned_logic::{self as logic, Entry, Head, Scope};
use crate::backend::settings::agents::ops::PromptFields;
use crate::backend::settings::agents::{Cmd, Update};
use crate::i18n::tf;
use crate::state::AppState;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::primitives::{Level, surface};
use crate::views::Cx;
use crate::views::settings::widgets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorKey {
    Saved(i64),
    Draft(u64),
}

#[derive(Debug, Clone)]
pub(super) struct Editor {
    pub(super) key: EditorKey,
    pub(super) scope: Scope,
    pub(super) fields: PromptFields,
    pub(super) initial: PromptFields,
    pub(super) last_saved: Option<PromptFields>,
    pub(super) error: Option<String>,
    pub(super) confirm_delete: bool,
    /// The create that turned this draft into a saved prompt.
    pub(super) created: Option<i64>,
    /// A save in flight (its token and fields), and whether another is due.
    pub(super) inflight: Option<(u64, PromptFields)>,
    pub(super) queued: bool,
    pub(super) slash: crate::ui::slash::Picker,
}

#[derive(Debug, Default)]
pub struct PinnedUi {
    pub(super) requested: HashSet<Option<String>>,
    /// Prompts per scope (`None` = all repositories), in stored order.
    pub(super) lists: HashMap<Option<String>, Vec<PinnedPrompt>>,
    /// The manager the editor belongs to (`None` = the global page).
    pub(super) owner: Option<Option<String>>,
    pub(super) selected: Option<i64>,
    pub(super) editor: Option<Editor>,
    pub(super) seq: u64,
    pub(super) duplicate: Option<(u64, EditorKey)>,
    reveal_editor: bool,
    /// A new draft takes the keyboard in its name field.
    pub(super) focus_name: bool,
    pub(super) commands: Vec<claudette::slash_commands::SlashCommand>,
}

impl PinnedUi {
    pub(in crate::views::settings) fn confirming_delete(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.confirm_delete)
    }
    pub fn remount(&mut self) {
        self.requested.clear();
        self.duplicate = None;
        self.reveal_editor = false;
        self.focus_name = false;
        self.editor = None;
        self.selected = None;
        self.owner = None;
    }
}

fn ensure(s: &mut AppState, scope: Option<String>) {
    if s.settings_ui.agents.pinned.requested.insert(scope.clone()) {
        send(s, Cmd::LoadPinned { repo_id: scope });
    }
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let p = &mut s.settings_ui.agents.pinned;
    match u {
        Update::PromptCommands { repo_id, commands } => {
            let still_shown = p.owner.as_ref() == Some(&repo_id);
            if still_shown {
                p.commands = commands;
            }
        }
        Update::Pinned { repo_id, result } => {
            match result {
                Ok(list) => {
                    p.lists.insert(repo_id, list);
                }
                Err(e) => s.toasts.push(crate::backend::ToastKind::Error, e),
            }
            // The composer's pills are cached per repository; reload them.
            let repos: Vec<String> = s.pinned_prompts.keys().cloned().collect();
            for repo_id in repos {
                s.send(crate::backend::Command::LoadPinnedPrompts { repo_id });
            }
        }
        Update::PinnedSaved { token, result } => {
            if let Some((pending, source)) = p.duplicate
                && token == pending
            {
                p.duplicate = None;
                match result {
                    Ok(copy) if p.editor.as_ref().is_some_and(|e| e.key == source) => {
                        p.selected = Some(copy.id);
                        p.editor = None;
                        p.reveal_editor = true;
                    }
                    Ok(_) => (),
                    Err(e) => s.toasts.push(crate::backend::ToastKind::Error, e),
                }
                return;
            }
            let Some(ed) = p.editor.as_mut() else { return };
            // A different prompt can already be saving when an earlier
            // request completes. Never consume the new editor's request.
            if ed.inflight.as_ref().is_none_or(|(t, _)| *t != token) {
                return;
            }
            let (_, fields) = ed.inflight.take().unwrap();
            match result {
                Ok(saved) => {
                    ed.initial = PromptFields::of(&saved);
                    ed.last_saved = Some(fields);
                    ed.error = None;
                    if let EditorKey::Draft(_) = ed.key
                        && ed.created.is_none()
                    {
                        ed.created = Some(saved.id);
                        p.selected = Some(saved.id);
                    }
                    if std::mem::take(&mut ed.queued) {
                        flush(s);
                    }
                }
                Err(e) => ed.error = Some(e),
            }
        }
        Update::PinnedError(e) => s.toasts.push(crate::backend::ToastKind::Error, e),
        _ => {}
    }
}

/// The editor serialises saves: the first one of a draft creates, every
/// later one updates the prompt it created.
pub(super) fn flush(s: &mut AppState) {
    let p = &mut s.settings_ui.agents.pinned;
    let owner = p.owner.clone().flatten();
    let taken = taken_names(p, p.editor.as_ref());
    let Some(ed) = p.editor.as_mut() else { return };
    if ed.inflight.is_some() {
        ed.queued = true;
        return;
    }
    let saved_mode = matches!(ed.key, EditorKey::Saved(_)) || ed.created.is_some();
    if let Some(err) = logic::validate(&ed.fields, &taken) {
        if saved_mode || err == logic::FieldError::NameUnique {
            ed.error = Some(s_t(err.key()).to_string());
        }
        return;
    }
    ed.error = None;
    if ed
        .last_saved
        .as_ref()
        .is_some_and(|l| logic::fields_equal(l, &ed.fields))
    {
        return;
    }
    p.seq += 1;
    let token = p.seq;
    let fields = ed.fields.clone();
    ed.inflight = Some((token, fields.clone()));
    let scope_repo = match ed.scope {
        Scope::Repo => owner,
        Scope::Global => None,
    };
    let cmd = match (ed.key, ed.created) {
        (EditorKey::Saved(id), _) | (EditorKey::Draft(_), Some(id)) => Cmd::UpdatePinned {
            id,
            repo_id: scope_repo,
            fields,
            token,
        },
        (EditorKey::Draft(_), None) => Cmd::CreatePinned {
            repo_id: scope_repo,
            fields,
            token,
        },
    };
    send(s, cmd);
}

/// Other prompts' names in the editor's scope.
pub(super) fn taken_names(p: &PinnedUi, ed: Option<&Editor>) -> HashSet<String> {
    let Some(ed) = ed else { return HashSet::new() };
    let owner = p.owner.clone().flatten();
    let list = match ed.scope {
        Scope::Repo => p.lists.get(&owner),
        Scope::Global => p.lists.get(&None),
    };
    let me = match ed.key {
        EditorKey::Saved(id) => Some(id),
        EditorKey::Draft(_) => ed.created,
    };
    list.map(|l| {
        l.iter()
            .filter(|x| Some(x.id) != me)
            .map(|x| x.display_name.clone())
            .collect()
    })
    .unwrap_or_default()
}

/// The global page: title, description and the manager.
pub fn show_page(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    // A title-lg heading 4px above its
    // muted description, 20px above the manager.
    let w = ui.available_width();
    let title = widgets::galley_wrapped(
        ui,
        s_t("nav_pinned_prompts_sentence"),
        Type::TitleLg.font(),
        cx.t.c.text_primary,
        w,
        Type::TitleLg.line_height(),
    );
    for (galley, gap) in [
        (title, 4.0),
        (
            widgets::galley_wrapped(
                ui,
                s_t("pinned_prompts_page_desc"),
                Type::Body.font(),
                cx.t.c.text_muted,
                w,
                Type::Body.line_height(),
            ),
            20.0,
        ),
    ] {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(w, galley.size().y), egui::Sense::hover());
        ui.painter().galley(rect.min, galley, cx.t.c.text_primary);
        ui.add_space(gap);
    }
    let repo = crate::views::settings::toolbar::scope_repo(s)
        .filter(|_| s.settings_ui.repo_scope)
        .map(|r| (r.id.clone(), r.name.clone()));
    match repo {
        Some((id, name)) => manager(ui, s, cx, Some(&id), &name),
        None => manager(ui, s, cx, None, ""),
    }
}

/// The prompt manager for `repo` (`None` = globals).
pub fn manager(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: Option<&str>, repo_name: &str) {
    let t_ = cx.t;
    let owner = repo.map(str::to_string);
    ensure(s, owner.clone());
    let combined = owner.is_some() && s.settings_ui.section == "pinned-prompts";
    if combined {
        ensure(s, None);
    }
    if s.settings_ui.agents.pinned.owner.as_ref() != Some(&owner) {
        flush(s);
        let p = &mut s.settings_ui.agents.pinned;
        p.commands.clear();
        p.duplicate = None;
        p.owner = Some(owner.clone());
        p.editor = None;
        p.selected = None;
        send(
            s,
            Cmd::PromptCommands {
                repo_id: owner.clone(),
            },
        );
    }
    let p = &s.settings_ui.agents.pinned;
    let repo_list = owner
        .as_ref()
        .and_then(|_| p.lists.get(&owner))
        .cloned()
        .unwrap_or_default();
    // The repository page lists only its own prompts, not the globals.
    let globals = if owner.is_none() || combined {
        p.lists.get(&None).cloned().unwrap_or_default()
    } else {
        Vec::new()
    };
    let entries = logic::build_list(&repo_list, &globals, owner.is_some());
    let default_scope = if owner.is_some() {
        Scope::Repo
    } else {
        Scope::Global
    };

    // Selection: the chosen prompt, else the first.
    let draft_active = p
        .editor
        .as_ref()
        .is_some_and(|e| matches!(e.key, EditorKey::Draft(_)));
    let selected_entry = if draft_active {
        None
    } else {
        p.selected
            .and_then(|id| entries.iter().find(|e| e.prompt.id == id))
            .or_else(|| entries.first())
            .cloned()
    };
    // Keep one editor per prompt for its whole life.
    {
        let p = &mut s.settings_ui.agents.pinned;
        if let Some(e) = &selected_entry {
            let want = EditorKey::Saved(e.prompt.id);
            if p.editor.as_ref().map(|x| x.key) != Some(want) {
                let f = PromptFields::of(&e.prompt);
                p.editor = Some(Editor {
                    key: want,
                    scope: e.scope,
                    fields: f.clone(),
                    initial: f.clone(),
                    last_saved: Some(f),
                    error: None,
                    confirm_delete: false,
                    created: None,
                    inflight: None,
                    queued: false,
                    slash: Default::default(),
                });
            }
        } else if !draft_active {
            p.editor = None;
        }
    }

    let w = ui.available_width();
    // The list pane (260px basis, 340px max) sits beside the
    // editor pane (360px basis, three times the growth) with a 16px gap.
    let stacked = w < 636.0;
    let list_w = if stacked {
        w.min(340.0)
    } else {
        (260.0 + (w - 636.0) * 0.25).min(340.0)
    };
    let mut cmds: Vec<Cmd> = Vec::new();
    let layout = if stacked {
        egui::Layout::top_down(egui::Align::Min)
    } else {
        egui::Layout::left_to_right(egui::Align::Min)
    };
    ui.with_layout(layout, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(16.0, if stacked { 16.0 } else { 0.0 });
        ui.vertical(|ui| {
            ui.set_width(list_w);
            ui.spacing_mut().item_spacing.y = 10.0;
            let new = crate::ui::primitives::Button::new(s_t("pinned_prompts_new")).icon("add");
            if new.show(ui, t_).clicked() {
                flush(s);
                let p = &mut s.settings_ui.agents.pinned;
                p.reveal_editor = true;
                p.focus_name = true;
                p.seq += 1;
                p.selected = None;
                p.editor = Some(Editor {
                    key: EditorKey::Draft(p.seq),
                    scope: default_scope,
                    fields: PromptFields::default(),
                    initial: PromptFields::default(),
                    last_saved: None,
                    error: None,
                    confirm_delete: false,
                    created: None,
                    inflight: None,
                    queued: false,
                    slash: Default::default(),
                });
            }
            let draft = s
                .settings_ui
                .agents
                .pinned
                .editor
                .clone()
                .filter(|e| matches!(e.key, EditorKey::Draft(_)));
            if entries.is_empty() && draft.is_none() {
                empty(ui, cx, s_t("pinned_prompts_empty"));
            } else {
                let sel = match &draft {
                    Some(d) => d.created,
                    None => selected_entry.as_ref().map(|e| e.prompt.id),
                };
                list(
                    ui,
                    s,
                    cx,
                    &entries,
                    &repo_list,
                    &globals,
                    owner.as_deref(),
                    repo_name,
                    sel,
                    draft.as_ref(),
                    &mut cmds,
                );
            }
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.set_width(if stacked { w } else { w - list_w - 16. });
            if s.settings_ui.agents.pinned.editor.is_some() {
                if std::mem::take(&mut s.settings_ui.agents.pinned.reveal_editor) && stacked {
                    ui.scroll_to_cursor(Some(egui::Align::Min));
                }
                super::pinned_editor::editor(
                    ui,
                    s,
                    cx,
                    &entries,
                    owner.as_deref(),
                    repo_name,
                    &mut cmds,
                );
            } else {
                empty(ui, cx, s_t("pinned_prompts_select_prompt"));
            }
        });
    });
    for c in cmds {
        send(s, c);
    }
}

fn empty(ui: &mut Ui, cx: &Cx, s: &str) {
    // A dashed 1px border around centred, dim text.
    let w = ui.available_width();
    let mut job = egui::text::LayoutJob::single_section(
        s.to_string(),
        egui::TextFormat {
            font_id: sans(13.0, Weight::Regular),
            color: cx.t.c.text_dim,
            line_height: Some(13.0 * widgets::BODY_LINE),
            ..Default::default()
        },
    );
    job.halign = egui::Align::Center;
    job.wrap.max_width = (w - 34.0).max(1.0);
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, g.size().y + 34.0), egui::Sense::hover());
    let r = rect.shrink(0.5);
    ui.painter().extend(egui::Shape::dashed_line(
        &[
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
            r.left_top(),
        ],
        egui::Stroke::new(1.0, cx.t.c.divider),
        3.0,
        3.0,
    ));
    ui.painter().galley(
        egui::pos2(rect.center().x, rect.top() + 17.0),
        g,
        cx.t.c.text_dim,
    );
}

#[allow(clippy::too_many_arguments)]
fn list(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    entries: &[Entry],
    repo_list: &[PinnedPrompt],
    globals: &[PinnedPrompt],
    repo: Option<&str>,
    repo_name: &str,
    selected: Option<i64>,
    draft: Option<&Editor>,
    cmds: &mut Vec<Cmd>,
) {
    let t_ = cx.t;
    surface(ui, t_, Level::Raised, 6.0, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.0;
        crate::views::settings::a11y::group(ui, s_t("pinned_prompts_list_label"));
        for (i, e) in entries.iter().enumerate() {
            if let Some(h) = logic::head_before(
                entries,
                i,
                repo.is_some() && s.settings_ui.section == "pinned-prompts",
            ) {
                let text = match h {
                    Head::Repo => tf(
                        "settings",
                        "pinned_prompts_head_repo",
                        &[("repo", &repo_name)],
                    ),
                    Head::Global => s_t("pinned_prompts_head_global").to_string(),
                    Head::More => s_t("pinned_prompts_head_more").to_string(),
                    Head::Shadowed => s_t("pinned_prompts_head_shadowed").to_string(),
                };
                ui.add_space(4.0);
                kit::text(ui, &text, 11.0, Weight::SemiBold, t_.c.text_dim);
            }
            let scope_ids: Vec<i64> = match e.scope {
                Scope::Repo => repo_list.iter().map(|p| p.id).collect(),
                Scope::Global => globals.iter().map(|p| p.id).collect(),
            };
            let is_sel = selected == Some(e.prompt.id);
            let summary = logic::summary(
                &e.prompt,
                s_t("pinned_prompts_summary_sends"),
                s_t("pinned_prompts_summary_inserts"),
                s_t("pinned_prompts_summary_new_chat"),
            );
            let slot = match e.slot {
                None => s_t("pinned_prompts_overridden_badge").to_string(),
                Some(0) => s_t("pinned_prompts_slot_more").to_string(),
                Some(n) => tf("settings", "pinned_prompts_slot_pill", &[("n", &n)]),
            };
            let can_move =
                [-1, 1].map(|dir| logic::step(entries, &scope_ids, e.prompt.id, dir).is_some());
            let (clicked, mv, drop) = list_row(
                ui,
                cx,
                &e.prompt.display_name,
                &summary,
                &slot,
                logic::behaviour_icon(&e.prompt),
                is_sel,
                (!e.shadowed).then_some(e.prompt.id),
                can_move,
            );
            if clicked {
                flush(s);
                let p = &mut s.settings_ui.agents.pinned;
                p.reveal_editor = true;
                p.selected = Some(e.prompt.id);
                if p.editor.as_ref().is_some_and(|d| {
                    d.key != EditorKey::Saved(e.prompt.id) && d.created != Some(e.prompt.id)
                }) {
                    p.editor = None;
                }
            }
            let next = if let Some(id) = drop {
                // IDs in the other scope (or another repository) cannot move here.
                scope_ids
                    .iter()
                    .position(|x| *x == e.prompt.id)
                    .and_then(|to| logic::move_within(&scope_ids, id, to))
            } else {
                mv.and_then(|dir| logic::step(entries, &scope_ids, e.prompt.id, dir))
            };
            if let Some(ids) = next {
                let repo_id = match e.scope {
                    Scope::Repo => repo.map(str::to_string),
                    Scope::Global => None,
                };
                cmds.push(Cmd::ReorderPinned { repo_id, ids });
            }
        }
        if let Some(d) = draft.filter(|d| d.created.is_none()) {
            let name = if d.fields.display_name.trim().is_empty() {
                s_t("pinned_prompts_draft_row").to_string()
            } else {
                d.fields.display_name.trim().to_string()
            };
            list_row(
                ui,
                cx,
                &name,
                s_t("pinned_prompts_draft_row"),
                "",
                "edit",
                true,
                None,
                [false; 2],
            );
        }
    });
}

struct DragPrompt(i64);

/// One list row. Return click, step direction and the row dropped here.
#[allow(clippy::too_many_arguments)]
fn list_row(
    ui: &mut Ui,
    cx: &Cx,
    name: &str,
    summary: &str,
    slot: &str,
    icon: &str,
    selected: bool,
    movable_id: Option<i64>,
    can_move: [bool; 2],
) -> (bool, Option<i32>, Option<i64>) {
    let movable = movable_id.is_some();
    let t_ = cx.t;
    let w = ui.available_width();
    let sense = if movable {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::click()
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 44.0), sense);
    if movable {
        let edit = tf("settings", "pinned_prompts_edit_action", &[("name", &name)]);
        crate::views::settings::a11y::selectable(&resp, &edit, selected);
    } else {
        crate::views::settings::a11y::selectable(&resp, name, selected);
    }
    let mut drop = None;
    if let Some(id) = movable_id {
        resp.dnd_set_drag_payload(DragPrompt(id));
        if let Some(from) = resp.dnd_hover_payload::<DragPrompt>()
            && from.0 != id
        {
            ui.painter().hline(
                rect.x_range(),
                rect.top(),
                egui::Stroke::new(2., t_.c.accent_primary),
            );
            drop = resp.dnd_release_payload::<DragPrompt>().map(|d| d.0);
        }
    }
    let p = ui.painter();
    if selected {
        p.rect_filled(
            rect,
            crate::ui::primitives::radius(t_.radii.sm),
            t_.c.selected_bg,
        );
    } else if resp.hovered() {
        p.rect_filled(
            rect,
            crate::ui::primitives::radius(t_.radii.sm),
            t_.c.hover_bg,
        );
    }
    let ir = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, rect.center().y - 7.0),
        egui::vec2(14.0, 14.0),
    );
    crate::ui::icons::paint(p, ir, icon, t_.c.text_muted);
    let text_w = w - 30.0 - 60.0 - if movable { 48.0 } else { 0.0 };
    let ng = crate::ui::primitives::truncated(
        ui,
        name,
        crate::theme::fonts::sans(13.0, Weight::Medium),
        t_.c.text_primary,
        text_w,
    );
    let sg = crate::ui::primitives::truncated(
        ui,
        summary,
        crate::theme::fonts::sans(11.0, Weight::Regular),
        t_.c.text_dim,
        text_w,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 30.0, rect.top() + 6.0),
        ng,
        t_.c.text_primary,
    );
    ui.painter().galley(
        egui::pos2(rect.left() + 30.0, rect.top() + 24.0),
        sg,
        t_.c.text_dim,
    );
    let right = rect.right() - if movable { 52.0 } else { 8.0 };
    ui.painter().text(
        egui::pos2(right, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        slot,
        crate::theme::fonts::sans(11.0, Weight::Regular),
        t_.c.text_dim,
    );
    let mut mv = None;
    if movable {
        let up = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 48.0, rect.center().y - 11.0),
            egui::vec2(22.0, 22.0),
        );
        let down = up.translate(egui::vec2(24.0, 0.0));
        for (r, dir, glyph, tip) in [
            (up, -1, "chevron-up", s_t("pinned_prompts_move_up")),
            (down, 1, "chevron-down", s_t("pinned_prompts_move_down")),
        ] {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            if !can_move[usize::from(dir > 0)] {
                child.disable();
            }
            if crate::ui::primitives::icon_button_sized(
                &mut child, t_, glyph, tip, false, 14.0, 4.0,
            )
            .clicked()
            {
                mv = Some(dir);
            }
        }
    }
    (resp.clicked() && mv.is_none(), mv, drop)
}

/// The repository page's inherited list: the global prompts this
/// repository also sees, marked when a repository prompt overrides one.
pub fn inherited_globals(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: &str) {
    let t_ = cx.t;
    ensure(s, None);
    let p = &s.settings_ui.agents.pinned;
    let globals = p.lists.get(&None).cloned().unwrap_or_default();
    if globals.is_empty() {
        return;
    }
    let names: HashSet<String> = p
        .lists
        .get(&Some(repo.to_string()))
        .map(|l| l.iter().map(|x| x.display_name.clone()).collect())
        .unwrap_or_default();
    ui.add_space(24.0);
    kit::text(
        ui,
        s_t("pinned_prompts_inherited_label"),
        12.0,
        Weight::SemiBold,
        t_.c.text_dim,
    );
    ui.add_space(8.0);
    for g in globals {
        let badge = names
            .contains(&g.display_name)
            .then(|| s_t("pinned_prompts_overridden_badge"));
        egui::Frame::NONE
            .fill(t_.c.sidebar_bg.gamma_multiply(0.6))
            .stroke(egui::Stroke::new(1.0, t_.c.divider))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                inherited_row(ui, t_, &g.display_name, &g.prompt, badge)
            });
        ui.add_space(6.0);
    }
}

// InheritedGlobalsList uses a flexing prompt between the name and badge.
// Allocating a full-width label here also widens every later setting.
fn inherited_row(
    ui: &mut Ui,
    t: &crate::theme::ThemeTokens,
    name: &str,
    prompt: &str,
    badge: Option<&str>,
) {
    use crate::theme::fonts::{Type, mono, sans};
    use crate::ui::primitives::truncated;
    use egui::{Sense, vec2};
    let width = ui.available_width();
    let pill =
        badge.map(|label| truncated(ui, label, Type::Micro.font(), t.c.text_muted, width * 0.35));
    let remaining = (width - 12. - pill.as_ref().map_or(0., |g| g.size().x + 24.)).max(0.);
    let title = truncated(
        ui,
        name,
        sans(13., Weight::Medium),
        t.c.text_primary,
        remaining * 0.62,
    );
    let body = truncated(
        ui,
        prompt,
        mono(Type::Micro.size(), Weight::Regular),
        t.c.text_dim,
        remaining - title.size().x,
    );
    let height = title
        .size()
        .y
        .max(body.size().y)
        .max(pill.as_ref().map_or(0., |g| g.size().y + 4.));
    let (r, resp) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let y = r.center().y;
    let x = r.left() + title.size().x + 12.;
    let p = ui.painter();
    p.galley(
        egui::pos2(r.left(), y - title.size().y / 2.),
        title,
        t.c.text_primary,
    );
    p.galley(egui::pos2(x, y - body.size().y / 2.), body, t.c.text_dim);
    if let Some(pill) = pill {
        let size = pill.size() + vec2(12., 4.);
        let rect = egui::Rect::from_min_size(egui::pos2(r.right() - size.x, y - size.y / 2.), size);
        p.rect_filled(rect, 3., t.c.hover_bg);
        p.galley(rect.min + vec2(6., 2.), pill, t.c.text_muted);
    }
    resp.on_hover_text(format!("{name}\n{prompt}"));
}
