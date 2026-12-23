//! The parameters of the call that is being written.

use claudette::lsp::{self, Ask};
use egui::text::{LayoutJob, TextFormat};
use egui::{Id, Rect, Ui};

use super::super::Doc;
use super::super::buffer::Pos;
use super::card;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use crate::ui::markdown::{self, Block};

struct Shown {
    signature: lsp::Signature,
    param: Vec<Block>,
    doc: Vec<Block>,
}

#[derive(Default)]
pub struct Help {
    id: Option<u64>,
    shown: Option<Shown>,
    /// The caret and the text it was asked for.
    at: Option<(Pos, u64)>,
}

impl Help {
    pub fn is_open(&self) -> bool {
        self.shown.is_some()
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub(super) fn on_answer(&mut self, id: u64, help: Option<lsp::Signature>) {
        if self.id.take_if(|i| *i == id).is_some() {
            self.shown = help.map(|signature| Shown {
                param: markdown::parse_blocks(&signature.param),
                doc: markdown::parse_blocks(&signature.doc),
                signature,
            });
        }
    }
}

impl Doc {
    pub fn offers_signature(&self) -> bool {
        self.intel.on && self.intel.features.signature && self.more.is_empty()
    }

    /// Ask for the call at the caret. `trigger`: the character just typed.
    pub fn signature_help(&mut self, trigger: Option<char>) {
        if !self.offers_signature() {
            return;
        }
        let at = self.sel.head;
        let open = self.intel.signature.is_open();
        let id = self.intel.ask(Ask::Signature {
            at: at.into(),
            trigger,
            open,
        });
        self.intel.signature.id = Some(id);
        self.intel.signature.at = Some((at, self.version));
    }

    /// After typing `text`.
    pub fn signature_typed(&mut self, text: &str) {
        let triggers = &self.intel.features.signature_triggers;
        let trigger = text.chars().last().filter(|c| triggers.contains(c));
        if trigger.is_some() || self.intel.signature.is_open() {
            self.signature_help(trigger);
        }
    }

    /// After any other key: the caret may be in another argument now, or
    /// outside of the call.
    pub fn signature_follow(&mut self) {
        let help = &self.intel.signature;
        if help.is_open() && help.at != Some((self.sel.head, self.version)) {
            self.signature_help(None);
        }
    }
}

/// Over the line with the caret, so that suggestions fit under it.
pub fn show(ui: &Ui, t: &ThemeTokens, doc: &Doc, caret: Rect, size: f32) {
    let Some(shown) = &doc.intel.signature.shown else {
        return;
    };
    let s = &shown.signature;
    card::show(ui, t, Id::unique("editor-signature"), caret, |ui| {
        let mut job = LayoutJob::default();
        let format = |color, weight| TextFormat {
            font_id: mono(size, weight),
            color,
            ..TextFormat::default()
        };
        if s.count > 1 {
            let count = format!("{}/{}  ", s.index + 1, s.count);
            job.append(&count, 0., format(t.c.text_dim, Weight::Regular));
        }
        let (from, to) = s.active.unwrap_or((0, 0));
        let byte = |n: usize| super::super::buffer::byte_of(&s.label, n);
        let (from, to) = (byte(from), byte(to.max(from)));
        let plain = format(t.c.text_muted, Weight::Regular);
        job.append(&s.label[..from], 0., plain.clone());
        if from < to {
            let active = format(t.c.accent_primary, Weight::Medium);
            job.append(&s.label[from..to], 0., active);
        }
        job.append(&s.label[to..], 0., plain);
        ui.add(egui::Label::new(job).wrap());
        if !(shown.param.is_empty() && shown.doc.is_empty()) {
            card::separator(ui, t);
        }
        card::text(ui, t, &shown.param, "signature-param");
        card::text(ui, t, &shown.doc, "signature");
    });
}
