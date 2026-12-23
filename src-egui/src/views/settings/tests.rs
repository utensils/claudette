use super::*;
use crate::theme::{self, ThemeRegistry};

fn frame(
    ctx: &egui::Context,
    s: &mut AppState,
    width: f32,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    frame_at(ctx, s, vec2(width, 570.0), events)
}

fn frame_at(
    ctx: &egui::Context,
    s: &mut AppState,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let themes = ThemeRegistry::load();
    let t = themes.get(theme::DEFAULT_DARK);
    ctx.set_fonts(theme::fonts::definitions());
    ctx.global_style_mut(|st| theme::visuals::apply(st, &t));
    let cx = Cx {
        t: &t,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: true,
            left_sidebar_open: true,
            zoom: 1.0,
        },
        themes: &themes,
        appearance: &theme::Appearance::default(),
        db_path: std::path::Path::new(""),
        version: "0.30.0",
    };
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| show(ui, s, &cx),
    );
    out.textures_delta.clear();
    out
}

fn label(out: &egui::FullOutput, text: &str) -> Rect {
    out.shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::Text(x) if x.galley.job.text == text => {
                Some(x.galley.rect.translate(x.pos.to_vec2()))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing {text}"))
}

#[test]
fn centers_the_page_even_when_both_margins_exceed_127_pixels() {
    let ctx = egui::Context::default();
    let mut s = AppState::default();
    for width in [1480.0, 2200.0] {
        let out = frame(&ctx, &mut s, width, vec![]);
        let group = registry::group_of_section("general").unwrap();
        let title = out
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(x) if x.galley.job.text == t("settings", group.label_key()) => {
                    Some(x.pos.x)
                }
                _ => None,
            })
            .fold(0.0_f32, f32::max);
        let expected = (nav::NAV_W + width - PAGE_MAX_W) * 0.5;
        assert!((title - expected).abs() < 2., "{title} vs {expected}");
    }
}

#[test]
fn footer_wraps_within_the_settings_pane() {
    let ctx = egui::Context::default();
    let mut s = AppState::default();
    for width in [468., 624., 960.] {
        let out = frame(&ctx, &mut s, width, vec![]);
        let footer = label(&out, t("settings", "attribution"));
        let nav = (width * 0.32).clamp(148., nav::NAV_W);
        assert!(
            footer.left() >= nav + 11. && footer.right() < width - 10.,
            "{footer:?} at {width}"
        );
        assert!(footer.bottom() <= 563.);
    }
}

fn escape() -> Vec<egui::Event> {
    vec![true, false]
        .into_iter()
        .map(|pressed| egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
        .collect()
}

#[test]
fn escape_clears_search_then_blurs_then_closes() {
    let ctx = egui::Context::default();
    let mut s = AppState::default();
    open_at(&mut s, "general");
    frame(&ctx, &mut s, 800., vec![]);
    frame(&ctx, &mut s, 800., vec![egui::Event::Text("font".into())]);
    assert_eq!(s.settings_ui.query, "font");
    frame(&ctx, &mut s, 800., escape());
    assert!(s.settings_ui.query.is_empty());
    assert!(ctx.memory(|m| m.has_focus(Id::unique("settings-search"))));
    frame(&ctx, &mut s, 800., escape());
    assert!(ctx.memory(|m| m.focused().is_none()));
    assert!(!s.actions.iter().any(|a| matches!(a, Action::OpenSettings)));
    frame(&ctx, &mut s, 800., escape());
    assert!(s.actions.iter().any(|a| matches!(a, Action::OpenSettings)));
}

#[test]
fn settings_back_restores_the_underlying_screen_and_its_project() {
    use crate::state::{
        View,
        tests_support::{repository, workspace},
    };
    let mut s = AppState::default();
    s.repos.extend([repository("first"), repository("r")]);
    s.workspaces.push(workspace("ws"));
    s.selected_workspace = Some("ws".into());
    s.scm.repo = Some("first".into());
    s.factory.portfolio_repo = Some("first".into());
    for view in [
        View::Dashboard,
        View::Workspace,
        View::ScmLists,
        View::Portfolio,
        View::Documents,
        View::Usage,
        View::Scheduler,
    ] {
        s.view = view;
        open_at(&mut s, "pinned-prompts");
        let expected = if matches!(view, View::ScmLists | View::Portfolio) {
            "first"
        } else {
            "r"
        };
        assert_eq!(toolbar::scope_repo(&s).unwrap().id, expected);
        open_at(&mut s, "repo:r");
        assert_eq!(toolbar::scope_repo(&s).unwrap().id, "r");
        close(&mut s);
        assert_eq!(view, s.view);
    }
}

/// Max zoom at the minimum macOS window size leaves 468 layout pixels.
/// Render long pages in a tall viewport to catch overflow below the fold.
#[test]
fn settings_text_stays_inside_a_narrow_window() {
    let mut failures = Vec::new();
    let ctx = egui::Context::default();
    let mut s = AppState::default();
    s.repos.push(crate::state::tests_support::repository("r"));
    for width in [468., 624.] {
        for section in registry::SECTIONS.iter().map(|x| x.id).chain(["repo:r"]) {
            open_at(&mut s, section);
            let out = frame_at(&ctx, &mut s, vec2(width, 5000.0), vec![]);
            for shape in &out.shapes {
                if let egui::Shape::Text(txt) = &shape.shape {
                    let rect = txt.galley.rect.translate(txt.pos.to_vec2());
                    // Field contents can be scrolled horizontally inside the
                    // input. Page captions and control labels must fit.
                    if shape.clip_rect.right() >= width - 1. && rect.right() > width + 1. {
                        failures.push(format!(
                            "{width} {section} {rect:?}: {}",
                            txt.galley.job.text.chars().take(38).collect::<String>()
                        ));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn leaving_environment_masks_values_and_releases_the_shell_snapshot() {
    let mut s = AppState::default();
    for close_page in [true, false] {
        open_at(&mut s, "environment");
        let shell = &mut s.settings_ui.workspace.shell;
        shell.requested = true;
        shell.revealed.insert("B_PARITY_VISIBLE".into());
        shell.revealed.insert("inh:DEMO".into());
        shell.snapshot = Some(Default::default());
        if close_page {
            close(&mut s);
        } else {
            apply(&mut s, SettingsAction::Open("appearance".into()));
        }
        let shell = &s.settings_ui.workspace.shell;
        assert!(shell.revealed.is_empty() && shell.snapshot.is_none() && !shell.requested);
        sections::workspace::apply_update(
            &mut s,
            crate::backend::settings::workspace::Update::ShellEnv(Box::default()),
        );
        assert!(
            s.settings_ui.workspace.shell.snapshot.is_none(),
            "late reload after leaving"
        );
    }
}

#[test]
fn a_returning_visit_reloads_its_page() {
    let mut ui = SettingsUi::default();
    ui.workspace.storage.requested = true;
    ui.draw_section("storage", 1);
    assert!(!ui.workspace.storage.requested, "first visit");
    ui.workspace.storage.requested = true;
    ui.draw_section("storage", 2);
    assert!(ui.workspace.storage.requested, "still there");
    ui.draw_section("git", 3);
    ui.draw_section("storage", 4);
    assert!(!ui.workspace.storage.requested, "back from another page");
    ui.workspace.storage.requested = true;
    ui.draw_section("storage", 40);
    assert!(!ui.workspace.storage.requested, "Settings was closed");
    ui.workspace.env.entry("r".into()).or_default().requested = true;
    ui.draw_section("repo:r", 41);
    assert!(!ui.workspace.env.contains_key("r"), "env panel reloads");
}

#[test]
fn a_hidden_setting_flashes_the_row_that_reveals_it() {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    // `rows` are drawn; which of them end up lit after a few frames.
    let lit = |rows: &[&str]| {
        widgets::set_highlight(&ctx, registry::highlight_targets("ci-prompt"));
        let mut lit = Vec::new();
        for _ in 0..3 {
            lit.clear();
            let mut out = ctx.run_ui(Default::default(), |ui| {
                for row in rows {
                    if widgets::is_highlighted(ui, row) {
                        lit.push(row.to_string());
                    }
                }
            });
            out.textures_delta.clear();
        }
        lit
    };
    assert_eq!(lit(&["ci-auto-fix"]), ["ci-auto-fix"]);
    assert_eq!(lit(&["ci-auto-fix", "ci-prompt"]), ["ci-prompt"]);
}
