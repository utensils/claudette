//! The sign-in card a failed sign-in shows in the chat
//! (the chat auth failure callout).

use claudette::model::{ChatMessage, ChatRole};
use egui::{Frame, Id, Margin, RichText, Stroke, Ui, Vec2, vec2};

use super::RowCx;
use super::footer::Intent;
use crate::chat_state::sign_in::{Provider, clean, failure};
use crate::i18n::t as tr;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, radius};
use crate::views::settings::sections::agents::{self as login, Login};

pub(crate) enum Act {
    Start(Provider, String),
    Cancel(Provider),
    Code(String),
}

impl Act {
    pub fn apply(self, s: &mut AppState, cs: &str) {
        match self {
            Self::Start(provider, card) => login::login_from_card(s, cs, provider, card),
            Self::Cancel(provider) => login::cancel_from_chat(s, provider),
            Self::Code(code) => login::submit_code(s, code),
        }
    }
}

/// Draws `m` if it reports a failed sign-in: the newest one as the card,
/// earlier ones as a line of text.
pub(super) fn message(ui: &mut Ui, rc: &RowCx, m: &ChatMessage) -> bool {
    let Some(provider) = failure(m) else {
        return false;
    };
    let mut later = rc.transcript.messages.iter().rev();
    let latest = !later
        .by_ref()
        .take_while(|x| x.id != m.id)
        .any(|x| failure(x).is_some());
    let body = |ui: &mut Ui| {
        ui.set_width(ui.available_width());
        if latest {
            row(ui, rc, provider, &m.content, &m.id);
        } else {
            line(ui, rc.t, &clean(provider, &m.content));
        }
    };
    if m.role == ChatRole::System {
        ui.add_space(12.);
        Frame::NONE
            .fill(rc.t.c.chat_system_bg)
            .corner_radius(radius(10.))
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, body);
        ui.add_space(12.);
    } else {
        Frame::NONE
            .inner_margin(Margin::symmetric(2, 6))
            .show(ui, body);
    }
    true
}

/// A turn that failed before it could write a message. True when `error`
/// is about signing in, so no error banner is needed.
pub(super) fn tail(ui: &mut Ui, rc: &RowCx, error: &str) -> bool {
    let Some(provider) = crate::chat_state::sign_in::classify(error) else {
        return false;
    };
    let messages = &rc.transcript.messages;
    let turn = messages.iter().rposition(|m| m.role == ChatRole::User);
    if messages[turn.map_or(0, |i| i + 1)..]
        .iter()
        .all(|m| failure(m).is_none())
    {
        ui.add_space(12.);
        let card = format!("{}:{}", rc.cs, turn.map_or("", |i| &messages[i].id));
        row(ui, rc, provider, error, &card);
    }
    true
}

/// The card `/login` opened in this chat.
pub(super) fn panel(ui: &mut Ui, rc: &RowCx) {
    if let Some((cs, provider)) = &rc.agents.sign_in.panel
        && cs == rc.cs
    {
        ui.add_space(12.);
        let state = rc.net.login(*provider, rc.net.chat_account());
        chat_card(ui, rc, *provider, None, "login", state);
    }
}

fn row(ui: &mut Ui, rc: &RowCx, provider: Provider, error: &str, id: &str) {
    let sign_in = &rc.agents.sign_in;
    if sign_in.resolved.as_deref() == Some(id) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.label(
                RichText::new(tr("chat", "auth_resolved_label").to_uppercase())
                    .font(sans(11., Weight::SemiBold))
                    .color(rc.t.c.status_running),
            );
            line(ui, rc.t, tr("chat", "auth_resolved_message"));
        });
        return;
    }
    // Another card's sign-in, or one from Settings, is not this card's.
    let state = sign_in
        .started
        .as_ref()
        .filter(|(card, ..)| card == id)
        .map_or(Login::Idle, |(_, p, account)| {
            rc.net.login(*p, account.as_deref())
        });
    chat_card(ui, rc, provider, Some(&clean(provider, error)), id, state);
}

fn line(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    let text = RichText::new(text)
        .font(mono(13., Weight::Regular))
        .color(t.c.text_muted);
    ui.add(egui::Label::new(text).wrap());
}

/// The panel itself, shared with the usage panel's Claude card.
pub(crate) fn card(
    ui: &mut Ui,
    t: &ThemeTokens,
    provider: Provider,
    error: Option<&str>,
    id: &str,
    state: Login,
    // The usage card's panel also says what it is for and can read again.
    mut retry: Option<&mut bool>,
) -> Option<Act> {
    let mut act = None;
    let [title, signing_in, hint] = match provider {
        Provider::Claude => [
            "auth_panel_title",
            "auth_signing_in",
            "auth_signing_in_hint",
        ],
        Provider::Codex => [
            "auth_panel_title_codex",
            "auth_signing_in_codex",
            "auth_signing_in_hint_codex",
        ],
        Provider::Antigravity => [
            "auth_panel_title_antigravity",
            "auth_signing_in_antigravity",
            "auth_signing_in_hint_antigravity",
        ],
    }
    .map(|key| tr("settings", key));
    let mut set = |a| act = Some(a);
    Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1., t.c.divider))
        .corner_radius(radius(t.radii.lg))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(606.));
            ui.spacing_mut().item_spacing = vec2(8., 12.);
            // `.authPanelHeader`: the icon, then the title over its description.
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                let (r, _) = ui.allocate_exact_size(vec2(16., 18.), egui::Sense::hover());
                let icon = egui::Rect::from_min_size(r.min + vec2(0., 2.), Vec2::splat(16.));
                icons::paint(ui.painter(), icon, "key", t.c.accent_primary);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    ui.label(
                        RichText::new(title)
                            .font(sans(14., Weight::SemiBold))
                            .line_height(Some(21.7))
                            .color(t.c.text_primary),
                    );
                    if retry.is_some() {
                        let desc = RichText::new(tr("settings", "auth_panel_desc"))
                            .font(sans(13., Weight::Regular))
                            .line_height(Some(19.5))
                            .color(t.c.text_dim);
                        ui.add(egui::Label::new(desc).wrap());
                    }
                });
            });
            if let Some(error) = error {
                problem(ui, t, error);
            }
            match &state {
                Login::Running { manual_url } => {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 6.;
                        for text in [signing_in, hint] {
                            let text = RichText::new(text)
                                .font(sans(13., Weight::Regular))
                                .color(t.c.text_dim);
                            ui.add(egui::Label::new(text).wrap());
                        }
                        if let Some(url) = manual_url {
                            if ui
                                .link(tr("settings", "auth_manual_url"))
                                .on_hover_text(url)
                                .clicked()
                            {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                            if let Some(code) = code_form(ui, t, id) {
                                set(Act::Code(code));
                            }
                        }
                    });
                }
                Login::Success => {
                    ui.label(
                        RichText::new(tr("settings", "auth_success"))
                            .font(sans(13., Weight::Regular))
                            .color(t.c.status_running),
                    );
                }
                Login::Error(e) => problem(ui, t, &clean(provider, e)),
                Login::Idle => {}
            }
            if matches!(state, Login::Running { .. }) {
                if Button::new(tr("settings", "auth_cancel"))
                    .small()
                    .icon("close")
                    .show(ui, t)
                    .clicked()
                {
                    set(Act::Cancel(provider));
                }
            } else {
                // `.usageActions` adds its own top margin to the panel gap.
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.;
                    if action(ui, t, "sign-in", tr("settings", "auth_sign_in"), true) {
                        set(Act::Start(provider, id.to_owned()));
                    }
                    if let Some(retry) = &mut retry {
                        **retry = action(ui, t, "refresh", tr("common", "retry"), false);
                    }
                });
            }
        });
    act
}

/// `.usageRefreshBtn` (and `Primary`): 34px, 12px text, a 14px glyph.
fn action(ui: &mut Ui, t: &ThemeTokens, icon: &str, label: &str, primary: bool) -> bool {
    let fg = if primary {
        t.c.on_accent
    } else {
        t.c.text_primary
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_owned(), sans(12., Weight::Regular), fg);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 46., 34.), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let (fill, edge) = match (primary, resp.hovered()) {
        (true, false) => (t.c.accent_primary, t.c.accent_primary),
        (true, true) => (t.c.accent_dim, t.c.accent_dim),
        (false, false) => (egui::Color32::TRANSPARENT, t.c.border_subtle),
        (false, true) => (t.c.hover_bg, t.c.border_subtle),
    };
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        fill,
        Stroke::new(1., edge),
        egui::StrokeKind::Inside,
    );
    let glyph = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 13., rect.center().y - 7.),
        Vec2::splat(14.),
    );
    icons::paint(ui.painter(), glyph, icon, fg);
    ui.painter().galley(
        egui::pos2(glyph.right() + 6., rect.center().y - g.size().y / 2.),
        g,
        fg,
    );
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), rect, t.radii.md, t);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    resp.clicked()
}

/// [`card`] in a chat row, its click handed to the row's intent.
fn chat_card(
    ui: &mut Ui,
    rc: &RowCx,
    provider: Provider,
    error: Option<&str>,
    id: &str,
    state: Login,
) {
    if let Some(act) = card(ui, rc.t, provider, error, id, state, None) {
        rc.intent.set(Some(Intent::SignIn(act)));
    }
}

fn problem(ui: &mut Ui, t: &ThemeTokens, error: &str) {
    Frame::NONE
        .fill(t.c.accent_error_bg)
        .stroke(Stroke::new(1., t.c.accent_error_border))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let text = RichText::new(error)
                .font(sans(13., Weight::Regular))
                .line_height(Some(20.))
                .color(t.c.accent_error);
            ui.add(egui::Label::new(text).wrap());
        });
}

/// The code the browser shows when it can't reach the CLI.
fn code_form(ui: &mut Ui, t: &ThemeTokens, card: &str) -> Option<String> {
    let key = Id::unique(("chat-auth-code", card));
    let mut code = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_default();
    let mut submit = false;
    ui.horizontal_wrapped(|ui| {
        let field = crate::views::settings::widgets::text_field(
            ui,
            t,
            key.with("field"),
            &mut code,
            tr("settings", "auth_code_placeholder"),
            220.,
        );
        let ready = !code.trim().is_empty();
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        submit = Button::new(tr("settings", "auth_submit_code"))
            .small()
            .enabled(ready)
            .show(ui, t)
            .clicked()
            || ready && enter;
    });
    let sent = submit.then(|| std::mem::take(&mut code));
    ui.data_mut(|d| d.insert_temp(key, code));
    sent.map(|c| c.trim().to_owned())
}
