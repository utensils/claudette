//! Interface › Editor: the language servers, what each one does now, and the
//! user's own command for a language.

use claudette::lsp::{self, State};
use egui::{Id, Ui, vec2};

use super::kit;
use crate::backend::Command;
use crate::editor::intel::{self, status};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::ui::icons;
use crate::views::Cx;
use crate::views::settings::widgets::{self, Row, row};

/// What the page shows open.
#[derive(Debug, Default)]
pub struct ServersState {
    /// The settings the installed servers were looked up for.
    asked: Option<lsp::Config>,
    /// The language that is being configured, its command and arguments.
    open: Option<(&'static str, String, String)>,
    missing: bool,
}

/// What matters most about a server that runs in several workspaces.
fn weight(state: &State) -> u8 {
    match state {
        State::Failed(_) => 0,
        State::Starting => 1,
        State::Ready => 2,
        State::Untrusted => 3,
        State::Idle => 4,
        State::NotFound => 5,
    }
}

fn tilde(path: &std::path::Path) -> String {
    let home = dirs::home_dir().and_then(|h| path.strip_prefix(h).ok());
    match home {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// The state in words, and the program or how to get it.
fn describe(s: &AppState, server: &'static lsp::Server, on: bool) -> String {
    let st = |k: &'static str| t("settings", k);
    let installed = s.language.installed.as_ref();
    let found = installed.and_then(|all| all.iter().find(|f| f.0 == server.id)?.1.clone());
    let running = s.language.status.values().filter(|x| x.server == server.id);
    let running = running.min_by_key(|x| weight(&x.state));
    if !on {
        return st("editor_server_off").to_owned();
    }
    let program = running.and_then(|x| x.program.clone()).or(found);
    let words = match running {
        // It was installed since.
        Some(x) if x.state == State::NotFound && program.is_some() => {
            st("editor_server_installed").to_owned()
        }
        Some(x) => status::words(x),
        None if program.is_some() => st("editor_server_installed").to_owned(),
        None => st("editor_server_not_found").to_owned(),
    };
    let note = running.and_then(|x| x.note.as_deref());
    let more = match &program {
        Some(path) => tilde(path),
        None => server.install.to_owned(),
    };
    let all = [Some(words.as_str()), Some(more.as_str()), note];
    let all: Vec<&str> = all.into_iter().flatten().collect();
    all.join(" · ")
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let st = |k: &'static str| t("settings", k);
    super::toggle_row(
        ui,
        s,
        cx,
        "editor-language-servers",
        intel::ENABLED,
        st("editor_servers_label"),
        st("editor_servers_desc"),
    );
    let config = intel::config(s);
    if !config.enabled {
        return;
    }
    let page = &mut s.settings_ui.workspace.servers;
    if page.asked.as_ref() != Some(&config) {
        page.asked = Some(config.clone());
        s.send(Command::FindLanguageServers(config.clone()));
    }
    kit::subsection_title(ui, cx.t, st("editor_servers_list"));
    kit::hint(ui, st("editor_servers_list_desc"), 13., cx.t.c.text_muted);
    ui.add_space(8.);
    // Until the search is done, nothing counts as missing.
    let known = s.language.installed.is_some();
    let here = |s: &AppState, id: &str| {
        let installed = s.language.installed.iter().flatten();
        let runs = |x: &lsp::Status| x.server == id && x.program.is_some();
        config.servers.contains_key(id)
            || installed.clone().any(|f| f.0 == id && f.1.is_some())
            || s.language.status.values().any(runs)
    };
    if !known {
        return;
    }
    let (have, missing): (Vec<_>, Vec<_>) = lsp::SERVERS.iter().partition(|x| here(s, x.id));
    for server in have {
        one(ui, s, cx, server, &config);
    }
    if missing.is_empty() {
        return;
    }
    let count = tf(
        "settings",
        "editor_servers_missing",
        &[("count", &missing.len())],
    );
    ui.add_space(12.);
    let color = cx.t.c.text_muted;
    let page = &mut s.settings_ui.workspace.servers;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        let chevron = if page.missing {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let icon = icons::icon(ui, chevron, 14., color).interact(egui::Sense::click());
        let link = kit::link_btn(ui, &count, 13., color, cx.t.c.text_primary);
        if icon.clicked() || link.clicked() {
            page.missing = !page.missing;
        }
    });
    if s.settings_ui.workspace.servers.missing {
        for server in missing {
            one(ui, s, cx, server, &config);
        }
    }
}

fn one(ui: &mut Ui, s: &mut AppState, cx: &Cx, server: &'static lsp::Server, config: &lsp::Config) {
    let st = |k: &'static str| t("settings", k);
    let mut user = config.servers.get(server.id).cloned().unwrap_or_default();
    let before = user.clone();
    let text = describe(s, server, user.enabled);
    let configure = st("editor_server_configure");
    let button = kit::icon_btn_width(ui, configure, false);
    let mut toggle = false;
    row(
        ui,
        cx.t,
        Row::new(server.id, server.label)
            .desc(&text)
            .resettable(false)
            .compact_setting_row()
            .control(button + 12. + 40., 30.),
        |ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            toggle = kit::icon_btn(ui, cx.t, configure, None, true, None).clicked();
            if crate::views::settings::a11y::switch(ui, server.label, user.enabled, |ui| {
                widgets::switch(ui, cx.t, user.enabled)
            }) {
                user.enabled = !user.enabled;
            }
        },
    );
    let page = &mut s.settings_ui.workspace.servers;
    if toggle {
        let open = page.open.as_ref().is_some_and(|o| o.0 == server.id);
        page.open = (!open).then(|| (server.id, user.command.clone(), user.args.clone()));
    }
    let mut restart = false;
    if let Some((_, command, args)) = page.open.as_mut().filter(|o| o.0 == server.id) {
        ui.add_space(10.);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(8., 6.);
            let id = Id::unique(("language-server", server.id));
            let width = (ui.available_width() - 12.).clamp(120., 460.);
            let mut done = false;
            for (label, text, hint) in [
                (
                    "editor_server_command",
                    &mut *command,
                    st("editor_server_command_hint"),
                ),
                ("editor_server_args", &mut *args, ""),
            ] {
                kit::hint(ui, st(label), 12., cx.t.c.text_muted);
                let field = widgets::mono_field(ui, cx.t, id.with(label), text, hint, width);
                done |= field.lost_focus();
            }
            if done {
                user.command = command.trim().into();
                user.args = args.trim().into();
            }
            ui.add_space(4.);
            restart = kit::small_btn(ui, cx.t, st("editor_server_restart")).clicked();
        });
        ui.add_space(14.);
    }
    if user != before {
        intel::setting(s, server.id, user);
    }
    if restart {
        let all = s.language.status.values().filter(|x| x.server == server.id);
        let all: Vec<String> = all.map(|x| x.workspace.clone()).collect();
        for ws in all {
            s.language.restart(&ws, server.id);
        }
    }
}
