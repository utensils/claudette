//! Go to Symbol (⇧⌘O): the palette's card over the open file. Moving
//! through the list shows each symbol in the editor; Escape goes back.
use super::{Row, Spec, card, take_keys, tr};
use crate::editor::Doc;
use crate::editor::symbols::{Place, Symbol};
use crate::fuzzy;
use crate::state::PaletteState;
use crate::theme::ThemeTokens;
use egui::Context;

pub struct Outline {
    state: PaletteState,
    symbols: Vec<Symbol>,
    /// Where the editor was.
    place: Place,
    version: u64,
    /// The symbol the editor shows.
    shown: Option<usize>,
}

/// Open the picker at the symbol the cursor is in.
pub fn open(doc: &mut Doc) {
    let symbols = doc.symbols();
    let caret = doc.sel.head;
    let here = symbols.partition_point(|s| s.at <= caret).checked_sub(1);
    doc.find = None;
    doc.goto = None;
    doc.outline = Some(Box::new(Outline {
        state: PaletteState {
            selected: here.unwrap_or(0),
            just_opened: true,
            ..PaletteState::default()
        },
        symbols,
        place: doc.place(),
        version: doc.version,
        shown: here,
    }));
}

/// Close it and go back, unless the text is another by now.
pub fn cancel(doc: &mut Doc) {
    if let Some(o) = doc.outline.take()
        && o.version == doc.version
    {
        doc.return_to(&o.place);
    }
}

fn row(symbol: &Symbol, index: usize, query: &str) -> Row<usize> {
    Row {
        key: index.to_string(),
        icon: symbol.icon,
        swatch: None,
        name: symbol.name.clone(),
        name_hl: fuzzy::match_positions(query, &symbol.name),
        desc: (!symbol.within.is_empty()).then(|| symbol.within.clone()),
        desc_hl: Vec::new(),
        shortcut: None,
        current: false,
        checked: false,
        height: None,
        payload: index,
    }
}

/// Draw the picker of `doc` if it is open. True when it just closed.
pub fn show(ctx: &Context, t: &ThemeTokens, doc: &mut Doc) -> bool {
    let Some(mut o) = doc.outline.take() else {
        return false;
    };
    if o.version != doc.version {
        return true;
    }
    let keys = take_keys(ctx, false);
    if keys.esc {
        doc.return_to(&o.place);
        return true;
    }
    let spec = Spec {
        placeholder: crate::i18n::t("chat", "editor_symbols_placeholder"),
        badge: None,
        back: false,
        empty: crate::i18n::t("chat", "editor_symbols_empty").to_owned(),
        esc_hint: tr("palette_hint_close"),
        headers: false,
        peek: true,
    };
    let symbols = &o.symbols;
    let out = card(ctx, t, "symbols", &mut o.state, &spec, &keys, |st| {
        let query = st.query.trim();
        let all = symbols.iter().enumerate();
        let rows: Vec<Row<usize>> = if query.is_empty() {
            all.map(|(i, s)| row(s, i, query)).collect()
        } else {
            let found = fuzzy::rank(query, all, |s| s.1.name.as_str(), symbols.len());
            found.into_iter().map(|(i, s)| row(s, i, query)).collect()
        };
        if rows.is_empty() {
            Vec::new()
        } else {
            vec![(String::new(), rows)]
        }
    });
    if let Some(i) = out.chosen {
        doc.peek(o.symbols[i].at);
        doc.link_highlight = None;
        return true;
    }
    if out.close {
        doc.return_to(&o.place);
        return true;
    }
    if out.selected.is_some() && out.selected != o.shown {
        o.shown = out.selected;
        if let Some(i) = out.selected {
            doc.peek(o.symbols[i].at);
        }
        ctx.request_repaint();
    }
    doc.outline = Some(o);
    false
}
