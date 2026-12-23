//! The vendored epaint remembers how short runs were shaped
//! (`vendor/epaint/src/text/shape_cache.rs`), and whole texts by a key. Text
//! must not show it.

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontFamily, FontId, Galley};

fn job(parts: &[(&str, f32, FontFamily)]) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (text, size, family) in parts {
        let font = FontId::new(*size, family.clone());
        job.append(text, 0.0, TextFormat::simple(font, Color32::WHITE));
    }
    job
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput::default());
    ctx
}

fn lay_out(ctx: &egui::Context, job: LayoutJob) -> std::sync::Arc<Galley> {
    ctx.fonts_mut(|f| f.layout_job(job))
}

fn places(galley: &Galley) -> Vec<(char, egui::Pos2, f32)> {
    galley
        .rows
        .iter()
        .flat_map(|row| row.glyphs.iter().map(|g| (g.chr, g.pos, g.advance_width)))
        .collect()
}

#[test]
fn text_is_laid_out_alike_with_and_without_the_shape_cache() {
    use FontFamily::{Monospace, Proportional};
    let jobs = [
        job(&[("let x = office;\t// AV To", 12.0, Monospace)]),
        job(&[("office AV", 12.0, Proportional), (" To", 12.0, Monospace)]),
        // The same words at another size, in another place in the text.
        job(&[("x ", 13.0, Monospace), ("office AV", 17.0, Proportional)]),
        job(&[(
            "e\u{301}\u{302} \u{5e9}\u{5dc}\u{5d5}\u{5dd} x",
            14.0,
            Proportional,
        )]),
    ];
    let warm = context();
    // More than the cache keeps, so that some of it has been dropped.
    for i in 0..9000 {
        lay_out(&warm, job(&[(&format!("w{i}"), 12.0, Monospace)]));
        if i % 1000 == 0 {
            for job in &jobs {
                lay_out(&warm, job.clone());
            }
        }
    }
    for job in jobs {
        let fresh = lay_out(&context(), job.clone());
        let mut other = job.clone();
        // A new galley, not the one egui still has.
        other.wrap.max_width = 10_000.0;
        assert_eq!(places(&fresh), places(&lay_out(&warm, other)));
        assert_eq!(places(&fresh), places(&lay_out(&warm, job)));
    }
}

#[test]
fn a_keyed_text_is_made_again_only_when_it_was_out_of_use() {
    use FontFamily::Monospace;
    let ctx = egui::Context::default();
    let made = std::cell::Cell::new(0);
    // Two paragraphs, which epaint lays out one by one.
    let text = "one\ntwo";
    let frame = |scale: f32, use_it: bool| {
        let mut galley = None;
        ctx.set_zoom_factor(scale);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            if use_it {
                galley = Some(ui.fonts_mut(|f| {
                    f.layout_keyed(("key", text), || {
                        made.set(made.get() + 1);
                        job(&[(text, 12.0, Monospace)])
                    })
                }));
            }
        });
        output.textures_delta.clear();
        galley
    };
    let first = frame(1.0, true).unwrap();
    let direct = lay_out(&context(), job(&[(text, 12.0, Monospace)]));
    assert_eq!(places(&first), places(&direct));
    let before = made.get();
    assert!(std::sync::Arc::ptr_eq(&first, &frame(1.0, true).unwrap()));
    assert_eq!(made.get(), before);
    // Another scale has other galleys. The zoom takes effect a frame later.
    frame(2.0, true);
    frame(2.0, true);
    assert!(made.get() > before);
    // Dropped after a frame without it.
    frame(2.0, false);
    frame(2.0, false);
    let before = made.get();
    frame(2.0, true);
    assert_eq!(made.get(), before + 1);
}

/// A text that grows out of sight has another key each time, for one galley.
#[test]
fn a_key_that_is_not_used_again_is_forgotten() {
    let ctx = egui::Context::default();
    let mut kept = 0;
    for hidden in 0..20 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.fonts_mut(|f| {
                f.layout_keyed(("key", hidden), || {
                    job(&[("shown", 12.0, FontFamily::Monospace)])
                });
                kept = f.num_keys_in_cache();
            });
        });
        output.textures_delta.clear();
    }
    assert!(kept <= 2, "{kept}");
}
