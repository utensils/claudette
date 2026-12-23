use super::*;

pub(super) fn stat_grid(ui: &mut Ui, t: &ThemeTokens, cards: &[(&str, String, String)]) {
    let w = ui.available_width();
    let cols = (((w + 12.0) / (180.0 + 12.0)).floor() as usize).clamp(1, cards.len());
    let card_w = (w - 12.0 * (cols - 1) as f32) / cols as f32;
    for chunk in cards.chunks(cols) {
        let heights: Vec<f32> = chunk
            .iter()
            .map(|(_, _, d)| {
                let g = galley_wrapped(
                    ui,
                    d,
                    sans(12.0, Weight::Regular),
                    t.c.text_dim,
                    card_w - 32.0,
                    17.4,
                );
                (12.0 + 28.0 + 10.0 + 20.0 + 6.0 + g.size().y + 12.0).max(110.0)
            })
            .collect();
        let h = heights.iter().copied().fold(0.0, f32::max);
        let (row, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        for (i, (label, value, detail)) in chunk.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(row.left() + i as f32 * (card_w + 12.0), row.top()),
                vec2(card_w, h),
            );
            let p = ui.painter();
            p.rect(
                r,
                radius(t.radii.xl),
                t.c.sidebar_bg,
                Stroke::new(1.0, t.c.divider),
                StrokeKind::Inside,
            );
            let mut y = r.top() + 12.0;
            let vg = galley(ui, value, sans(28.0, Weight::SemiBold), t.c.text_primary);
            ui.painter()
                .galley(pos2(r.left() + 16.0, y), vg, t.c.text_primary);
            y += 28.0 + 10.0;
            let lg = galley(ui, label, sans(13.0, Weight::Medium), t.c.text_primary);
            ui.painter()
                .galley(pos2(r.left() + 16.0, y), lg, t.c.text_primary);
            y += 20.0 + 6.0;
            let dg = galley_wrapped(
                ui,
                detail,
                sans(12.0, Weight::Regular),
                t.c.text_dim,
                card_w - 32.0,
                17.4,
            );
            ui.painter()
                .galley(pos2(r.left() + 16.0, y), dg, t.c.text_dim);
        }
        ui.add_space(12.0);
    }
}

pub(super) fn show(ui: &mut Ui, theme: &ThemeTokens, tab: Tab, list: Option<&Listings>) {
    let installed = list.map_or(&[][..], |l| l.catalog.installed.as_slice());
    let summary = backend::summarize(installed);
    let available = list.map_or(&[][..], |l| l.catalog.available.as_slice());
    let count = available.len();
    let here = available.iter().filter(|p| p.installed).count();
    let markets = list.map_or(0, |l| l.marketplaces.len());
    let known = summary.updates_available;
    let unknown = summary.unknown_version_count;
    let distinct = tf(
        "settings",
        "ccp_count_distinct_plugin",
        &[("count", &summary.plugin_count)],
    );
    let card = |name, n: usize, desc: &str| (s_t(name), n.to_string(), desc.to_owned());
    let cards = match tab {
        Tab::Available => [
            card(
                "ccp_stat_marketplace_catalog",
                count,
                &tf("settings", "ccp_count_marketplace", &[("count", &markets)]),
            ),
            card(
                "ccp_stat_ready_to_install",
                count - here,
                s_t("ccp_stat_not_installed_here"),
            ),
            card("ccp_stat_installed_here", here, &distinct),
            card(
                "ccp_stat_known_updates",
                known,
                &if unknown > 0 {
                    tf(
                        "settings",
                        "ccp_stat_unknown_version_detail",
                        &[("count", &unknown)],
                    )
                } else {
                    s_t("ccp_stat_all_versioned").into()
                },
            ),
        ],
        Tab::Installed => [
            card(
                "ccp_stat_installations",
                summary.installation_count,
                &distinct,
            ),
            card(
                "ccp_stat_known_updates",
                known,
                s_t("ccp_stat_based_on_versions"),
            ),
            card(
                "ccp_stat_unknown_version_status",
                unknown,
                s_t("ccp_stat_still_work_update_all"),
            ),
            card(
                "ccp_stat_configured_marketplaces",
                markets,
                s_t("ccp_stat_refresh_to_check"),
            ),
        ],
        Tab::Marketplaces => [
            card(
                "ccp_stat_configured_marketplaces",
                markets,
                s_t("ccp_stat_visible_in_repo"),
            ),
            card(
                "ccp_stat_catalog_entries",
                count,
                s_t("ccp_stat_local_clones"),
            ),
            card(
                "ccp_stat_known_plugin_updates",
                known,
                s_t("ccp_stat_recomputed"),
            ),
            card(
                "ccp_stat_direct_installs",
                count - here,
                s_t("ccp_stat_not_yet_installed"),
            ),
        ],
    };
    stat_grid(ui, theme, &cards);
}
