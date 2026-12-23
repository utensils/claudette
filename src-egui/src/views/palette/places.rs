//! The references of a name, or its definitions when there are several: the
//! palette's card over the open file.
use super::{Row, Spec, card, take_keys, tr};
use crate::fuzzy;
use crate::state::PaletteState;
use crate::theme::ThemeTokens;
use claudette::lsp::Location;
use egui::Context;

pub struct Places {
    state: PaletteState,
    list: Vec<Location>,
}

impl Places {
    pub fn new(list: Vec<Location>) -> Box<Self> {
        Box::new(Self {
            state: PaletteState {
                just_opened: true,
                ..PaletteState::default()
            },
            list,
        })
    }
}

fn row(place: &Location, index: usize, query: &str) -> Row<usize> {
    let line = place.line.trim();
    let name = if line.is_empty() { &place.path } else { line };
    let at = format!("{}:{}", place.path, place.span.0.line + 1);
    Row {
        key: index.to_string(),
        icon: "code",
        swatch: None,
        name_hl: fuzzy::match_positions(query, name),
        name: name.to_owned(),
        desc_hl: Vec::new(),
        desc: Some(at),
        shortcut: None,
        current: false,
        checked: false,
        height: None,
        payload: index,
    }
}

/// Draw the open list. The choice, and whether it just closed.
pub fn show(
    ctx: &Context,
    t: &ThemeTokens,
    open: &mut Option<Box<Places>>,
) -> (Option<Location>, bool) {
    let Some(p) = open.as_mut() else {
        return (None, false);
    };
    let keys = take_keys(ctx, false);
    if keys.esc {
        *open = None;
        return (None, true);
    }
    let spec = Spec {
        placeholder: crate::i18n::t("chat", "editor_places_placeholder"),
        badge: None,
        back: false,
        empty: crate::i18n::t("chat", "editor_no_references").to_owned(),
        esc_hint: tr("palette_hint_close"),
        headers: false,
        peek: true,
    };
    let list = &p.list;
    let out = card(ctx, t, "places", &mut p.state, &spec, &keys, |st| {
        let query = st.query.trim().to_lowercase();
        let fits = |l: &Location| {
            let has = |text: &str| text.to_lowercase().contains(&query);
            query.is_empty() || has(&l.line) || has(&l.path)
        };
        let all = list.iter().enumerate().filter(|(_, l)| fits(l));
        let rows: Vec<Row<usize>> = all.map(|(i, l)| row(l, i, &query)).collect();
        if rows.is_empty() {
            Vec::new()
        } else {
            vec![(String::new(), rows)]
        }
    });
    if let Some(i) = out.chosen {
        let place = p.list.get(i).cloned();
        *open = None;
        return (place, true);
    }
    if out.close {
        *open = None;
        return (None, true);
    }
    (None, false)
}
