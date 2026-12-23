//! Draw a view headless and look at what it painted.
use egui::{
    Color32, Context, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, Ui, Vec2,
};

pub struct Stage {
    pub ctx: Context,
    size: Vec2,
    /// Every text painted last frame, with where.
    pub texts: Vec<(String, Rect)>,
    /// The colour each of them starts in.
    colors: Vec<Color32>,
    pub copied: Option<String>,
    time: f64,
}

fn collect(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect)>, colors: &mut Vec<Color32>) {
    match shape {
        Shape::Text(t) => {
            let r = t.galley.rect.translate(t.pos.to_vec2());
            if r.intersects(clip) {
                out.push((t.galley.job.text.clone(), r));
                let own = t.galley.job.sections.first().map(|s| s.format.color);
                let own = own.filter(|c| *c != Color32::PLACEHOLDER);
                colors.push(t.override_text_color.or(own).unwrap_or(t.fallback_color));
            }
        }
        Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out, colors)),
        _ => {}
    }
}

impl Stage {
    pub fn new(width: f32, height: f32) -> Self {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        Self {
            ctx,
            size: egui::vec2(width, height),
            texts: Vec::new(),
            colors: Vec::new(),
            copied: None,
            time: 0.,
        }
    }

    pub fn frame(
        &mut self,
        mut events: Vec<Event>,
        modifiers: Modifiers,
        mut f: impl FnMut(&mut Ui),
    ) {
        self.time += 0.05;
        events.insert(0, Event::ModifiersChanged(modifiers));
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| f(ui));
        out.textures_delta.clear();
        self.texts.clear();
        self.colors.clear();
        for s in &out.shapes {
            collect(&s.shape, s.clip_rect, &mut self.texts, &mut self.colors);
        }
        for c in out.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                self.copied = Some(t);
            }
        }
    }

    pub fn has(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t == text)
    }

    pub fn at(&self, text: &str) -> Rect {
        self.texts
            .iter()
            .find(|(t, _)| t == text)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts))
    }

    pub fn color(&self, text: &str) -> Color32 {
        let i = self.texts.iter().position(|(t, _)| t == text);
        self.colors[i.unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts))]
    }

    /// Let time pass, so the next click is not a double click.
    pub fn wait(&mut self) {
        self.time += 1.;
    }

    pub fn press(
        &mut self,
        pos: Pos2,
        button: PointerButton,
        modifiers: Modifiers,
        mut f: impl FnMut(&mut Ui),
    ) {
        let click = |pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        };
        self.frame(vec![Event::PointerMoved(pos)], modifiers, &mut f);
        self.frame(vec![click(true)], modifiers, &mut f);
        self.frame(vec![click(false)], modifiers, &mut f);
    }

    pub fn click(&mut self, pos: Pos2, f: impl FnMut(&mut Ui)) {
        self.press(pos, PointerButton::Primary, Modifiers::NONE, f);
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2, modifiers: Modifiers, mut f: impl FnMut(&mut Ui)) {
        let click = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        self.frame(vec![Event::PointerMoved(from)], modifiers, &mut f);
        self.frame(vec![click(from, true)], modifiers, &mut f);
        self.frame(
            vec![Event::PointerMoved(from.lerp(to, 0.5))],
            modifiers,
            &mut f,
        );
        self.frame(vec![Event::PointerMoved(to)], modifiers, &mut f);
        self.frame(vec![click(to, false)], modifiers, &mut f);
    }

    pub fn key(&mut self, key: egui::Key, modifiers: Modifiers, f: impl FnMut(&mut Ui)) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![event(true), event(false)], modifiers, f);
    }
}
