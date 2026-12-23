use super::*;

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

impl Harness {
    fn search(&mut self, query: &str) {
        self.s.agents.find.entry("w".into()).or_default().open();
        for _ in 0..3 {
            self.frame(vec![]);
        }
        self.frame(vec![egui::Event::Text(query.into())]);
        assert_eq!(
            self.s.agents.find["w"].query, query,
            "first text after Find"
        );
        for _ in 0..90 {
            self.frame(vec![]);
        }
    }
}

#[test]
fn find_in_chat_takes_focus_on_first_open_and_returns_it_on_escape() {
    let mut h = Harness::new(vec![
        msg("u", ChatRole::User, "first"),
        msg("a", ChatRole::Assistant, "first **second** end"),
    ]);
    h.settle();
    h.ctx
        .memory_mut(|m| m.request_focus(crate::views::chat::editor_id("cs")));
    h.search("first");
    assert_eq!(h.s.agents.find["w"].total, 2);
    h.frame(vec![key(egui::Key::Enter, egui::Modifiers::SHIFT)]);
    assert_eq!(h.s.agents.find["w"].index, 1);
    h.search("first second");
    assert_eq!(h.s.agents.find["w"].total, 1);
    h.frame(vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
    assert!(!h.s.agents.find["w"].open);
    assert!(
        h.ctx
            .memory(|m| m.has_focus(crate::views::chat::editor_id("cs")))
    );
}

#[test]
fn find_in_chat_centers_tall_hidden_code_and_restores_folds() {
    let mut messages = chat(120);
    let body = format!(
        "Start `check` here\n\n```rust\n{}// needle\n{}```",
        "fn a() {}\n".repeat(85),
        "fn b() {}\n".repeat(50)
    );
    messages[11] = msg("m11", ChatRole::Assistant, &body);
    messages[111] = msg(
        "m111",
        ChatRole::Assistant,
        "| Color | Value |\n| --- | --- |\n| Lime | NEEDLE |",
    );
    let mut h = Harness::new(messages);
    h.settle();
    let before = h.with_layout(|l| l.total());
    h.search("needle");
    assert_eq!(h.s.agents.find["w"].total, 2);
    let first = h.with_layout(|l| l.last_top.unwrap());
    assert!(h.with_layout(|l| l.total()) > before + 1200.);
    assert!(
        first > h.with_layout(|l| l.tops[11]) + 800.,
        "scroll inside long row"
    );
    h.frame(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    assert!(h.with_layout(|l| l.last_top.unwrap()) > first + 5000.);
    h.frame(vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
    h.settle();
    assert!((h.with_layout(|l| l.total()) - before).abs() < 1.);
    h.search("start check here");
    assert_eq!(h.s.agents.find["w"].total, 1);
}
