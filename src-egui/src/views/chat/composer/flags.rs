//! The extra CLI flags the next turn will use.
use super::*;
use crate::i18n::{t as tr, tf};
use claudette::claude_help::ClaudeFlagDef;

/// `MAX_DISPLAYED`.
const SHOWN: usize = 10;

struct Flag {
    name: String,
    value: Option<String>,
    danger: bool,
}

/// `resolveEnabledExtraFlags`: the repository's choice, then the global one.
fn resolve(
    settings: &std::collections::HashMap<String, String>,
    defs: &[ClaudeFlagDef],
    repo: Option<&str>,
) -> Vec<Flag> {
    let get = |key: String| settings.get(&key).filter(|v| !v.is_empty());
    let on = |key: String| get(key).is_some_and(|v| v == "true");
    defs.iter()
        .filter_map(|def| {
            let global = format!("claude_flag:{}", def.name);
            let own = repo
                .map(|id| format!("repo:{id}:{global}"))
                .filter(|base| on(format!("{base}:override")));
            let base = own.unwrap_or(global);
            on(format!("{base}:enabled")).then(|| Flag {
                name: def.name.clone(),
                value: def
                    .takes_value
                    .then(|| get(format!("{base}:value")).cloned())
                    .flatten(),
                danger: def.is_dangerous,
            })
        })
        .collect()
}

/// A 30×24 flag, coloured when any flag is on; hovering lists them.
pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    ws: &str,
    x: f32,
    cy: f32,
) -> f32 {
    let defs = crate::views::settings::sections::agents::claude_flags::known(s).to_vec();
    let repo = s.workspace(ws).map(|w| w.repository_id.as_str());
    let flags = resolve(&s.settings, &defs, repo);
    let r = Rect::from_min_size(pos2(x, cy - 12.), vec2(30., 24.));
    let resp = ui.interact(r, ui.scope_id().with("composer-flags"), Sense::hover());
    let ink = if flags.iter().any(|f| f.danger) {
        t.c.status_stopped
    } else if !flags.is_empty() {
        t.c.accent_primary
    } else if resp.hovered() {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    let at = Rect::from_center_size(r.center(), Vec2::splat(14.));
    icons::paint(ui.painter(), at, "flag", ink);
    resp.widget_info(|| {
        let name = tr("settings", "claude_flags_tooltip_aria_label");
        egui::WidgetInfo::labeled(egui::Role::Label, true, name)
    });
    if resp.hovered() {
        egui::Popup::from_response(&resp)
            .open(true)
            .align(egui::RectAlign::TOP)
            .gap(6.)
            .frame(
                Frame::NONE
                    .inner_margin(Margin::symmetric(10, 8))
                    .fill(t.c.sidebar_bg)
                    .stroke(Stroke::new(1., t.c.sidebar_border))
                    .corner_radius(radius(t.radii.md))
                    .shadow(t.shadow_md.to_egui()),
            )
            .show(|ui| list(ui, t, &flags));
    }
    r.width()
}

fn list(ui: &mut Ui, t: &ThemeTokens, flags: &[Flag]) {
    ui.set_min_width(178.);
    ui.set_max_width(298.);
    ui.spacing_mut().item_spacing = vec2(6., 2.);
    let faint = |text: String| {
        text_font(
            text,
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_muted,
        )
        .italics()
    };
    let line = |ui: &mut Ui, rich| ui.add(egui::Label::new(rich).truncate().selectable(false));
    if flags.is_empty() {
        line(
            ui,
            faint(tr("settings", "claude_flags_footer_tooltip_empty").into()),
        );
        return;
    }
    let font = || mono(Type::Caption.size(), Weight::Regular);
    for flag in flags.iter().take(SHOWN) {
        let ink = if flag.danger {
            t.c.status_stopped
        } else {
            t.c.text_primary
        };
        ui.horizontal(|ui| {
            line(ui, text_font(flag.name.as_str(), font(), ink));
            if let Some(value) = &flag.value {
                line(ui, text_font(value.as_str(), font(), t.c.text_muted));
            }
        });
    }
    if let Some(more) = flags.len().checked_sub(SHOWN).filter(|n| *n > 0) {
        let args: [(&str, &dyn std::fmt::Display); 1] = [("count", &more)];
        line(
            ui,
            faint(tf("settings", "claude_flags_tooltip_overflow", &args)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_override_replaces_the_global_flag() {
        let def = |name: &str, takes_value, is_dangerous| ClaudeFlagDef {
            name: name.into(),
            short: None,
            takes_value,
            value_placeholder: None,
            enum_choices: None,
            description: String::new(),
            is_dangerous,
        };
        let defs = [def("--effort", true, false), def("--yolo", false, true)];
        let mut settings = std::collections::HashMap::new();
        let mut set = |k: &str, v: &str| settings.insert(k.to_string(), v.to_string());
        set("claude_flag:--effort:enabled", "true");
        set("claude_flag:--effort:value", "low");
        set("claude_flag:--yolo:enabled", "true");
        set("claude_flag:--yolo:value", "stale");
        set("claude_flag:--gone:enabled", "true");
        set("repo:r:claude_flag:--effort:override", "true");
        set("repo:r:claude_flag:--effort:enabled", "true");
        set("repo:r:claude_flag:--effort:value", "high");
        set("repo:off:claude_flag:--yolo:override", "true");
        let names = |repo| -> Vec<(String, Option<String>)> {
            let flags = resolve(&settings, &defs, repo);
            flags.into_iter().map(|f| (f.name, f.value)).collect()
        };
        let pair = |n: &str, v: Option<&str>| (n.to_string(), v.map(str::to_string));
        let yolo = pair("--yolo", None);
        assert_eq!(names(None), [pair("--effort", Some("low")), yolo.clone()]);
        assert_eq!(names(Some("r")), [pair("--effort", Some("high")), yolo]);
        assert_eq!(names(Some("off")), [pair("--effort", Some("low"))]);
    }
}
