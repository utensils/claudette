//! Agents › Experimental: the Claudette MCP
//! server switch (`claudette_mcp_enabled`).

use egui::Ui;

use super::kit::s_t;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::registry::{default_bool, is_key_modified};
use crate::views::settings::widgets::{self, Row, row, switch};

const KEY: &str = "claudette_mcp_enabled";

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    widgets::section_title(ui, t_, s_t("experimental_title"));
    let on = s
        .settings
        .get(KEY)
        .map_or_else(|| default_bool(KEY), |v| v == "true");
    let mut flip = false;
    let out = row(
        ui,
        t_,
        Row::new("claudette-mcp", s_t("experimental_claudette_mcp"))
            .desc(s_t("experimental_claudette_mcp_desc"))
            .modified(is_key_modified(
                KEY,
                Some(if on { "true" } else { "false" }),
            )),
        |ui| {
            let name = s_t("experimental_claudette_mcp_aria");
            flip = crate::views::settings::a11y::switch(ui, name, on, |ui| switch(ui, t_, on))
        },
    );
    if flip || (out.reset && on != default_bool(KEY)) {
        s.set_setting(KEY, if on { "false" } else { "true" });
    }
}
