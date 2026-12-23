//! Interface › Editor: git gutter base, minimap,
//! reveal the active file in the Files tree. The first two also drive the
//! live editor (`s.editor_prefs`).

use egui::Ui;

use super::kit;
use crate::editor::gutter::GutterBase;
use crate::i18n::t;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::registry::is_key_modified;
use crate::views::settings::widgets::{self, Row, row};

const GUTTER_KEY: &str = "editor_git_gutter_base";
const MINIMAP_KEY: &str = "editor_minimap_enabled";

/// Re-read the editor prefs these rows own from `settings`.
pub fn sync_prefs(s: &mut AppState) {
    s.editor_prefs.gutter_base =
        GutterBase::from_setting(s.settings.get(GUTTER_KEY).map(String::as_str));
    s.editor_prefs.minimap = s.settings.get(MINIMAP_KEY).is_some_and(|v| v == "true");
}

fn set_gutter(s: &mut AppState, base: GutterBase) {
    s.editor_prefs.gutter_base = base;
    s.set_setting(GUTTER_KEY, base.as_setting());
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let st = |k: &'static str| t("settings", k);
    widgets::section_title(ui, t_, st("editor_title"));

    let base = s.editor_prefs.gutter_base;
    let choices = [
        (
            GutterBase::Head,
            "editor_gutter_base_head",
            "editor_gutter_base_head_desc",
        ),
        (
            GutterBase::MergeBase,
            "editor_gutter_base_merge_base",
            "editor_gutter_base_merge_base_desc",
        ),
    ];
    let h = choices
        .iter()
        .map(|(_, _, hint)| kit::radio_height_with_hint(ui, t_, st(hint)))
        .sum();
    let mut picked = None;
    let out = row(
        ui,
        t_,
        Row::new("editor-gutter-base", st("editor_gutter_base_label"))
            .desc(st("editor_gutter_base_desc"))
            .modified(is_key_modified(GUTTER_KEY, Some(base.as_setting())))
            .stacked()
            .control(ui.available_width(), h),
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (value, label, hint) in choices {
                    if kit::radio(ui, t_, base == value, st(label), Some(st(hint)), true).clicked()
                    {
                        picked = Some(value);
                    }
                }
            });
        },
    );
    if out.reset {
        picked = Some(GutterBase::Head);
    }
    if let Some(v) = picked
        && v != base
    {
        set_gutter(s, v);
    }

    if super::toggle_row(
        ui,
        s,
        cx,
        "editor-minimap",
        MINIMAP_KEY,
        st("editor_minimap_label"),
        st("editor_minimap_desc"),
    ) {
        sync_prefs(s);
    }
    super::toggle_row(
        ui,
        s,
        cx,
        "editor-reveal-active-file",
        "editor_reveal_active_file_in_tree",
        st("editor_reveal_active_file_label"),
        st("editor_reveal_active_file_desc"),
    );
    super::language_servers::show(ui, s, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_prefs_follows_the_stored_keys() {
        let mut s = AppState::default();
        s.settings.insert(GUTTER_KEY.into(), "merge_base".into());
        s.settings.insert(MINIMAP_KEY.into(), "true".into());
        sync_prefs(&mut s);
        assert_eq!(s.editor_prefs.gutter_base, GutterBase::MergeBase);
        assert!(s.editor_prefs.minimap);
        // A registry reset writes the defaults, then `after_reset` re-reads.
        s.settings.insert(GUTTER_KEY.into(), "head".into());
        s.settings.insert(MINIMAP_KEY.into(), "false".into());
        crate::views::settings::sections::workspace::after_reset(&mut s, "editor-minimap");
        assert_eq!(s.editor_prefs.gutter_base, GutterBase::Head);
        assert!(!s.editor_prefs.minimap);
    }

    #[test]
    fn set_gutter_writes_the_stored_key_and_live_pref() {
        let mut s = AppState::default();
        set_gutter(&mut s, GutterBase::MergeBase);
        assert_eq!(s.settings[GUTTER_KEY], "merge_base");
        assert_eq!(s.editor_prefs.gutter_base, GutterBase::MergeBase);
    }
}
