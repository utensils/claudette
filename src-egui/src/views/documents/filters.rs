//! Library filters: options come from the document store, so deleted
//! repositories and workspaces remain selectable by their recorded names.
use super::model;
use crate::backend::documents::LibraryQuery;
use crate::documents_state::DocsAction;
use crate::state::{Action, AppState};
use crate::theme::{ThemeTokens, fonts::Type};
use crate::ui::primitives::{paint_focus_ring, radius, truncated};
use claudette::model::{DocumentFacetEntry, DocumentFacets};
use egui::{Color32, Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// A closed `<select class="select">`: 24px tall, as wide as its widest option.
/// Returns the index of a newly picked option.
pub(super) fn select(
    ui: &mut Ui,
    t: &ThemeTokens,
    salt: &str,
    name: &str,
    current: usize,
    options: &[String],
) -> Option<usize> {
    let font = Type::Caption.font();
    let measure = |ui: &Ui, text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
            .size()
            .x
    };
    let widest = options.iter().map(|o| measure(ui, o)).fold(0.0, f32::max);
    let width = (widest + 18.0).min(180.0);
    // Rows are as tall as the 28px search or sort controls on them. In a
    // narrow window the middle row holds selects alone and is their height.
    let narrow = ui.max_rect().width() < 600.0;
    let first = ui.cursor().top() < ui.max_rect().top() + 24.0
        && ui.available_size_before_wrap().x >= width;
    let row = if narrow && !first { 24.0 } else { 28.0 };
    let (slot, _) = ui.allocate_exact_size(vec2(width, row), Sense::hover());
    let rect = Rect::from_center_size(slot.center(), vec2(width, 24.0));
    let resp = ui
        .interact(rect, Id::unique(("library-select", salt)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if resp.hovered() {
        t.c.hover_bg
    } else {
        Color32::TRANSPARENT
    };
    let ink = if resp.hovered() {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    ui.painter().rect(
        rect,
        radius(t.radii.xs),
        fill,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let label = options.get(current).map_or("", String::as_str);
    super::widgets::name(&resp, &format!("{name}: {label}"));
    let g = truncated(ui, label, font.clone(), ink, width - 18.0);
    ui.painter().galley(
        pos2(rect.left() + 9.0, rect.center().y - g.size().y / 2.0),
        g,
        ink,
    );
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, t.radii.xs, t);
    }
    let mut picked = None;
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(width);
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for (i, option) in options.iter().enumerate() {
                    if ui.selectable_label(i == current, option).clicked() && i != current {
                        picked = Some(i);
                        ui.close();
                    }
                }
            });
    });
    picked
}

fn choice<'a>(
    ui: &mut Ui,
    t: &ThemeTokens,
    name: &'static str,
    empty: &str,
    value: &mut Option<String>,
    items: impl Iterator<Item = (&'a str, &'a str)>,
) -> bool {
    let (mut ids, mut names) = (vec![None], vec![empty.to_owned()]);
    for (id, label) in items {
        ids.push(Some(id));
        names.push(model::clip(label, 60));
    }
    // A recorded choice that no document has any more still shows its id.
    let current = match value.as_deref() {
        None => 0,
        Some(v) => ids.iter().position(|id| *id == Some(v)).unwrap_or_else(|| {
            ids.push(None);
            names.push(model::clip(v, 30));
            ids.len() - 1
        }),
    };
    let name = crate::i18n::t("documents", name);
    let Some(i) = select(ui, t, empty, name, current, &names) else {
        return false;
    };
    *value = ids[i].map(str::to_owned);
    true
}

fn entry(e: &DocumentFacetEntry) -> (&str, &str) {
    (&e.id, e.name.as_deref().unwrap_or(&e.id))
}

fn facets(ui: &mut Ui, t: &ThemeTokens, q: &mut LibraryQuery, f: &DocumentFacets) -> bool {
    let mut changed = choice(
        ui,
        t,
        "library.filter_repository",
        crate::i18n::t("documents", "library.all_repositories"),
        &mut q.repository_id,
        f.repositories.iter().map(entry),
    );
    if changed {
        q.workspace_id = None;
    }
    let workspaces = f.workspaces.iter().filter(|e| {
        q.repository_id.is_none() || e.repository_id.is_none() || e.repository_id == q.repository_id
    });
    changed |= choice(
        ui,
        t,
        "library.filter_workspace",
        crate::i18n::t("documents", "library.all_workspaces"),
        &mut q.workspace_id,
        workspaces.map(entry),
    );
    let names: Vec<_> = f
        .harnesses
        .iter()
        .map(|h| model::harness_label(h))
        .collect();
    changed |= choice(
        ui,
        t,
        "library.filter_made_by",
        crate::i18n::t("documents", "library.anyone"),
        &mut q.harness,
        f.harnesses
            .iter()
            .zip(&names)
            .map(|(h, n)| (h.as_str(), n.as_str())),
    );
    changed |= choice(
        ui,
        t,
        "library.filter_tag",
        crate::i18n::t("documents", "library.any_tag"),
        &mut q.tag,
        f.tags.iter().map(|tag| (tag.as_str(), tag.as_str())),
    );
    changed
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let empty = DocumentFacets::default();
    let lib = s.documents.library.data.as_deref();
    let counts = lib.map_or([0; 5], |l| l.status_counts);
    let q = &mut s.documents.query;
    let mut status = q.status;
    let mut changed = facets(ui, t, q, lib.map_or(&empty, |l| &l.facets));
    let chips = model::status_chips(&counts);
    let names: Vec<_> = chips
        .iter()
        .map(|(_, st, _)| {
            st.map_or(
                crate::i18n::t("documents", "lifecycle.any_status"),
                model::status_label,
            )
            .to_owned()
        })
        .collect();
    let current = chips.iter().position(|c| c.1 == status).unwrap_or(0);
    if let Some(i) = select(
        ui,
        t,
        "library-status",
        crate::i18n::t("documents", "lifecycle.filter_status"),
        current,
        &names,
    ) {
        status = chips[i].1;
    }
    let times = [
        (None, "library.any_time"),
        (Some(1), "library.updated_day"),
        (Some(7), "library.updated_week"),
        (Some(30), "library.updated_month"),
    ];
    let names: Vec<_> = times
        .iter()
        .map(|(_, key)| crate::i18n::t("documents", key).to_owned())
        .collect();
    let current = times
        .iter()
        .position(|(v, _)| *v == q.updated_days)
        .unwrap_or(0);
    if let Some(i) = select(
        ui,
        t,
        "library-updated",
        crate::i18n::t("documents", "library.filter_updated"),
        current,
        &names,
    ) {
        q.updated_days = times[i].0;
        changed = true;
    }
    if status != q.status {
        s.act(Action::Documents(DocsAction::SetStatusFilter(status)));
    } else if changed {
        s.act(Action::Documents(DocsAction::Refresh));
    }
}
