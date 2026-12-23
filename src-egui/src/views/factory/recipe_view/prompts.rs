//! Role, reviewer and merge briefs. Empty selected sources remain visible
//! until typed into, as the prompt mode rules require.
use claudette::factory::briefs::BUILTIN_BRIEF_NAMES;
use claudette::factory::recipe::APPEND_BUILTIN_PREFIX;
use claudette::model::{PromptSource, RoleKind};
use egui::{Id, Ui};

use super::{para, text_area};
use crate::i18n::tf;
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::views::{settings::widgets, text_input};

fn tr(key: &'static str) -> &'static str {
    crate::i18n::t("factoryRecipe", key)
}

fn mode(p: &PromptSource) -> &'static str {
    let sources = [
        ("inline", &p.inline),
        ("skill", &p.skill),
        ("command", &p.command),
        ("builtin", &p.builtin),
    ];
    sources
        .iter()
        .find(|(_, v)| v.as_ref().is_some_and(|s| !s.trim().is_empty()))
        .or_else(|| sources.iter().find(|(_, v)| v.is_some()))
        .map_or("default", |(kind, _)| kind)
}

fn select_mode(p: &mut PromptSource, kind: &str) {
    let append = p.append.take();
    *p = PromptSource {
        append,
        ..Default::default()
    };
    match kind {
        "builtin" => p.builtin = Some(String::new()),
        "skill" => p.skill = Some(String::new()),
        "command" => p.command = Some(String::new()),
        "inline" => p.inline = Some(String::new()),
        _ => {}
    }
}

fn choices() -> Vec<(&'static str, &'static str)> {
    std::iter::once(("", tr("prompt.builtin_choose")))
        .chain(BUILTIN_BRIEF_NAMES.iter().map(|&s| (s, s)))
        .collect()
}

fn hint(ui: &mut Ui, t: &ThemeTokens, txt: impl Into<String>) {
    para(ui, txt.into(), Type::Caption, t.c.text_muted);
    ui.add_space(8.);
}

pub(super) fn editor(
    ui: &mut Ui,
    t: &ThemeTokens,
    p: &mut PromptSource,
    id: Id,
    kind: RoleKind,
    reviewer: bool,
    catalog: crate::factory_state::prompts::Catalog<'_>,
) {
    let width = ui.available_width();
    let sources = [
        (
            "default",
            if reviewer {
                tr("reviewer.same_as_role")
            } else {
                tr("prompt.mode_default")
            },
        ),
        ("builtin", tr("prompt.mode_builtin")),
        ("skill", tr("prompt.mode_skill")),
        ("command", tr("prompt.mode_command")),
        ("inline", tr("prompt.mode_inline")),
    ];
    let current = mode(p);
    let paired = current == "builtin" && width >= 424.;
    let source = |ui: &mut Ui, p: &mut PromptSource| {
        let w = ui.available_width();
        if let Some(next) = super::super::field(ui, t, tr("prompt.source"), |ui| {
            widgets::select_sized(
                ui,
                t,
                id.with("source"),
                current,
                &sources,
                egui::vec2(w, 36.),
            )
        }) && next != current
        {
            select_mode(p, next);
        }
    };
    let builtin = |ui: &mut Ui, p: &mut PromptSource| {
        if let Some(name) = p.builtin.as_mut() {
            let w = ui.available_width();
            if let Some(next) = super::super::field(ui, t, tr("prompt.builtin"), |ui| {
                widgets::select_sized(
                    ui,
                    t,
                    id.with("builtin"),
                    name,
                    &choices(),
                    egui::vec2(w, 36.),
                )
            }) {
                *name = next.to_owned();
            }
        }
    };
    if paired {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            ui.columns(2, |cols| {
                source(&mut cols[0], p);
                builtin(&mut cols[1], p);
            });
        });
    } else {
        source(ui, p);
    }
    match mode(p) {
        "builtin" if paired => {}
        "builtin" => builtin(ui, p),
        "inline" => {
            super::super::field(ui, t, tr("prompt.inline"), |ui| {
                text_area(
                    ui,
                    t,
                    p.inline.as_mut().unwrap(),
                    "",
                    id.with("inline"),
                    7,
                    width,
                )
            });
            hint(
                ui,
                t,
                tf(
                    "factoryRecipe",
                    "prompt.inline_hint",
                    &[("vars", &"{{task_title}}, {{branch}}")],
                ),
            );
        }
        m @ ("skill" | "command") => {
            let (name, label) = if m == "command" {
                (&mut p.command, "prompt.command")
            } else {
                (&mut p.skill, "prompt.skill")
            };
            let value = name.as_mut().unwrap();
            let names = catalog.names;
            super::super::field(ui, t, tr(label), |ui| {
                let response = text_input(
                    ui,
                    t,
                    value,
                    if names.is_empty() {
                        ""
                    } else {
                        tr("prompt.name_placeholder")
                    },
                    id.with(m),
                    width,
                );
                if !names.is_empty() && (response.has_focus() || response.lost_focus()) {
                    let needle = value.to_lowercase();
                    // A popup leaves the scroll offset and the next field stationary.
                    let options = names
                        .iter()
                        .filter(|s| *s != value && s.to_lowercase().contains(&needle))
                        .take(6)
                        .collect::<Vec<_>>();
                    if !options.is_empty() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        egui::Popup::from_response(&response)
                            .open(true)
                            .width(width.min(420.))
                            .show(|ui| {
                                ui.set_width((width.min(420.) - 18.).max(1.));
                                ui.with_layout(
                                    egui::Layout::top_down_justified(egui::Align::Min),
                                    |ui| {
                                        for name in options {
                                            if ui.selectable_label(false, name).clicked() {
                                                value.clone_from(name);
                                                response.surrender_focus();
                                            }
                                        }
                                    },
                                );
                            });
                    }
                }
                if catalog
                    .problems
                    .iter()
                    .any(|problem| problem.name == value.trim().trim_start_matches('/'))
                {
                    ui.add_space(4.);
                    let what = if m == "skill" { "skill" } else { "command" };
                    para(
                        ui,
                        format!("This project has no {what} named “{value}”."),
                        Type::Caption,
                        t.c.accent_warning,
                    );
                }
            });
        }
        _ if !reviewer => hint(
            ui,
            t,
            tr(match kind {
                RoleKind::Lead => "prompt.default_lead",
                RoleKind::Implement => "prompt.default_implement",
                RoleKind::Review => "prompt.default_review",
                RoleKind::MergeReview => "prompt.default_merge_review",
                RoleKind::Fix => "prompt.default_fix",
            }),
        ),
        _ => {}
    }
    if !reviewer {
        let mut value = p.append.clone().unwrap_or_default();
        if super::super::field(ui, t, tr("prompt.append"), |ui| {
            text_area(ui, t, &mut value, "", id.with("append"), 2, width)
        })
        .changed()
        {
            p.append = (!value.is_empty()).then_some(value);
        }
        hint(
            ui,
            t,
            tf(
                "factoryRecipe",
                "prompt.append_hint",
                &[("prefix", &APPEND_BUILTIN_PREFIX)],
            ),
        );
    }
}

pub(super) fn reviewer(
    ui: &mut Ui,
    t: &ThemeTokens,
    a: &mut claudette::model::RecipeAgent,
    id: Id,
    catalog: crate::factory_state::prompts::Catalog<'_>,
) {
    let mut p = a.prompt.clone().unwrap_or_default();
    ui.add_space(6.);
    editor(ui, t, &mut p, id, RoleKind::Review, true, catalog);
    if mode(&p) == "default" {
        hint(ui, t, tr("reviewer.same_as_role_hint"));
    }
    if p != a.prompt.clone().unwrap_or_default() {
        a.prompt = (p != PromptSource::default()).then_some(p);
    }
}

pub(super) fn extra_agents(
    ui: &mut Ui,
    t: &ThemeTokens,
    role: &mut claudette::model::RecipeRole,
    salt: (&str, usize),
    catalog: crate::factory_state::prompts::Catalog<'_>,
) {
    use crate::ui::primitives::Button;
    if role.kind == RoleKind::Lead {
        return;
    }
    ui.add_space(10.);
    para(ui, tr("role.fallback"), Type::BodyStrong, t.c.text_primary);
    hint(ui, t, tr("role.fallback_hint"));
    let mut drop = None;
    for (j, a) in role.fallback.iter_mut().enumerate() {
        if super::agent_row(ui, t, a, Id::unique(("fallback", salt, j)), true) {
            drop = Some(j);
        }
        ui.add_space(4.);
    }
    if let Some(j) = drop {
        role.fallback.remove(j);
    }
    if Button::ghost(tr("role.add_fallback"))
        .small()
        .icon("add")
        .show(ui, t)
        .clicked()
    {
        role.fallback.push(Default::default());
    }
    if role.kind != RoleKind::Review {
        return;
    }
    ui.add_space(10.);
    para(ui, tr("role.merge"), Type::BodyStrong, t.c.text_primary);
    hint(ui, t, tr("role.merge_hint"));
    hint(ui, t, tr("role.merge_dissent_hint"));
    if let Some(merge) = &mut role.merge {
        super::agent_row(ui, t, &mut merge.agent, Id::unique(("merge", salt)), false);
        ui.add_space(6.);
        editor(
            ui,
            t,
            &mut merge.prompt,
            Id::unique(("merge", salt)),
            RoleKind::MergeReview,
            false,
            catalog,
        );
        super::super::live_controls::inline_preview(ui, t, catalog, salt.0, &role.id, true);
        if role.agents.len() <= 1
            && Button::ghost(tr("role.remove_merge"))
                .small()
                .show(ui, t)
                .clicked()
        {
            role.merge = None;
        }
    } else if Button::ghost(tr("role.add_merge"))
        .small()
        .icon("add")
        .show(ui, t)
        .clicked()
    {
        role.merge = Some(Default::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modes_preserve_append_and_keep_an_empty_choice_visible() {
        let mut p = PromptSource {
            skill: Some("existing".into()),
            inline: Some(" ".into()),
            append: Some("keep".into()),
            ..Default::default()
        };
        assert_eq!(mode(&p), "skill");
        for m in ["builtin", "inline", "skill", "command", "default"] {
            select_mode(&mut p, m);
            assert_eq!(mode(&p), m);
            assert_eq!(p.append.as_deref(), Some("keep"));
            assert_eq!(
                [&p.inline, &p.skill, &p.command, &p.builtin]
                    .iter()
                    .filter(|v| v.is_some())
                    .count(),
                usize::from(m != "default")
            );
        }
    }
    #[test]
    fn builtins_are_the_core_catalog_in_order() {
        let entries = choices();
        assert_eq!(entries[0].0, "");
        assert_eq!(
            entries[1..].iter().map(|x| x.0).collect::<Vec<_>>(),
            ["lead", "worker", "reviewer", "resume", "merge-reviews"]
        );
    }
}
