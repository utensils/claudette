//! The system clipboard and link opening, done by the shell instead of
//! eframe's `clipboard` and `links` features.
//!
//! Those features pull `arboard` with `image-data` (the `image`, `tiff`,
//! `zune-jpeg` and `weezl` codecs) and `webbrowser`, roughly 600 KB of
//! release binary for things the shell never does. Here `arboard` is
//! text-only and URLs go through the `open` crate the shell already links.
//!
//! - **Copy.** egui queues `OutputCommand::CopyText`; [`Clipboard::end_frame`]
//!   writes it to the OS clipboard. The command stays in the output, so
//!   `egui-winit`'s in-process fallback clipboard holds it too.
//! - **Paste.** Without its `clipboard` feature, `egui-winit` turns ⌘V /
//!   Ctrl+V into `Event::Paste(<its fallback clipboard>)`, or into nothing
//!   when that is empty. So the first frame seeds the fallback with
//!   [`SEED`] (never written to the OS), and [`Clipboard::rewrite_pastes`]
//!   swaps every `Paste` event's text for the OS clipboard's before egui
//!   sees it, dropping the event when the OS clipboard holds no text.
//! - **Links.** `OutputCommand::OpenUrl` is taken out of the output and
//!   returned to the app, which opens `http(s)` and `mailto` links only.
//!
//! On macOS the Edit menu's ⌘V reaches egui as an injected `Paste` with
//! the pasteboard text already (`os::menu`); it is injected after
//! [`Clipboard::rewrite_pastes`] runs, so it is not read twice.

use egui::OutputCommand;

/// Placeholder kept in `egui-winit`'s fallback clipboard so the paste
/// chord always produces an `Event::Paste` for [`Clipboard::rewrite_pastes`]
/// to fill. An invisible separator: harmless if it ever got through.
pub const SEED: &str = "\u{2063}";

/// Where clipboard text goes and comes from. A trait so tests can stand in
/// for the OS clipboard.
pub trait TextClipboard {
    fn get_text(&mut self) -> Option<String>;
    fn set_text(&mut self, text: &str);
    /// The X11 / Wayland primary selection (middle-click paste).
    fn set_primary(&mut self, _text: &str) {}
}

/// The OS clipboard through `arboard`, opened lazily on first use. When it
/// cannot be opened (no display server), `egui-winit`'s fallback clipboard
/// still works within the app.
#[derive(Default)]
pub struct OsClipboard {
    inner: Option<arboard::Clipboard>,
    tried: bool,
}

impl OsClipboard {
    fn handle(&mut self) -> Option<&mut arboard::Clipboard> {
        if !self.tried {
            self.tried = true;
            match arboard::Clipboard::new() {
                Ok(c) => self.inner = Some(c),
                Err(e) => {
                    tracing::warn!(target: "claudette::egui", "system clipboard unavailable: {e}")
                }
            }
        }
        self.inner.as_mut()
    }

    pub fn available(&mut self) -> bool {
        self.handle().is_some()
    }

    fn write(&mut self, text: &str) -> bool {
        let Some(c) = self.handle() else {
            return false;
        };
        let result = c.set_text(text);
        if let Err(e) = &result {
            tracing::warn!(target: "claudette::egui", "clipboard copy failed: {e}");
        }
        result.is_ok()
    }
}

/// Copy `text` and say whether the OS clipboard took it, for callers that
/// report a failure. Tests never touch the OS clipboard; see `refuse_copies`.
pub fn copy(ctx: &egui::Context, text: &str) -> bool {
    // egui-winit's in-app fallback mirrors it too.
    ctx.copy_text(text.to_owned());
    #[cfg(not(test))]
    {
        // Kept open: on Linux the owner serves the clipboard's contents.
        thread_local! {
            static OS: std::cell::RefCell<OsClipboard> = Default::default();
        }
        OS.with_borrow_mut(|os| os.write(text))
    }
    #[cfg(test)]
    {
        !ctx.data(|d| d.get_temp::<bool>(egui::Id::unique(REFUSE)) == Some(true))
    }
}

#[cfg(test)]
const REFUSE: &str = "clipboard-refuses";

/// Make [`copy`] fail in this context.
#[cfg(test)]
pub(crate) fn refuse_copies(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(REFUSE), true));
}

impl TextClipboard for OsClipboard {
    fn get_text(&mut self) -> Option<String> {
        self.handle()?.get_text().ok()
    }

    fn set_text(&mut self, text: &str) {
        self.write(text);
    }

    #[cfg(target_os = "linux")]
    fn set_primary(&mut self, text: &str) {
        use arboard::{LinuxClipboardKind, SetExtLinux};
        if let Some(c) = self.handle() {
            let _ = c
                .set()
                .clipboard(LinuxClipboardKind::Primary)
                .text(text.to_string());
        }
    }
}

/// Per-app clipboard bridge state.
#[derive(Default)]
pub struct Clipboard {
    os: OsClipboard,
    seeded: bool,
}

impl Clipboard {
    /// Before egui reads the frame's input: fill paste events from the OS.
    pub fn rewrite_pastes(&mut self, raw: &mut egui::RawInput) {
        if !raw
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Paste(_)))
        {
            return;
        }
        let available = self.os.available();
        rewrite_pastes(&mut raw.events, available.then_some(&mut self.os));
    }

    /// After the frame's UI ran: write copies to the OS clipboard, seed the
    /// fallback once, and hand back the URLs egui asked to open.
    pub fn end_frame(&mut self, ctx: &egui::Context) -> Vec<String> {
        let seed = !self.seeded && self.os.available();
        self.seeded |= seed;
        let selected = ctx.output(|o| {
            o.commands.iter().rev().find_map(|c| match c {
                OutputCommand::TextSelectionSettled(text) => Some(text.clone()),
                _ => None,
            })
        });
        if let Some(text) = selected {
            crate::views::documents::selection_settled(ctx, &text);
        }
        ctx.output_mut(|o| process_commands(&mut o.commands, &mut self.os, seed))
    }
}

/// Swap each `Paste` event's text for the OS clipboard's. Without an OS
/// clipboard (`None`), in-app pastes keep their text and only [`SEED`]
/// pastes are dropped.
pub fn rewrite_pastes(events: &mut Vec<egui::Event>, os: Option<&mut dyn TextClipboard>) {
    let os_text = os.map(|c| c.get_text().map(|t| t.replace("\r\n", "\n")));
    events.retain_mut(|e| {
        let egui::Event::Paste(text) = e else {
            return true;
        };
        match &os_text {
            Some(Some(t)) if !t.is_empty() => {
                *text = t.clone();
                true
            }
            // The OS clipboard holds no text (empty, an image, a file).
            Some(_) => false,
            None => text != SEED,
        }
    });
}

/// Handle the frame's output commands; returns the URLs to open.
pub fn process_commands(
    commands: &mut Vec<OutputCommand>,
    os: &mut dyn TextClipboard,
    seed: bool,
) -> Vec<String> {
    let mut urls = Vec::new();
    let mut need_reseed = seed;
    commands.retain(|c| match c {
        OutputCommand::CopyText(text) => {
            if text.is_empty() {
                // An empty copy would blank egui-winit's internal fallback
                // and suppress future `Event::Paste` on Linux/Windows.
                need_reseed = true;
                false
            } else {
                if text != SEED {
                    os.set_text(text);
                }
                true
            }
        }
        OutputCommand::TextSelectionSettled(text) => {
            os.set_primary(text);
            true
        }
        OutputCommand::OpenUrl(open) => {
            urls.push(open.url.clone());
            false
        }
        // Images are never copied; without `image-data` there is no codec.
        OutputCommand::CopyImage(_) => false,
    });
    if need_reseed {
        commands.push(OutputCommand::CopyText(SEED.to_string()));
    }
    urls
}

/// Whether a link from rendered content may be handed to the OS: the
/// markdown renderer's rule (web and mail links only; `file:` or custom
/// schemes could launch local programs), plus a non-empty target.
pub fn is_openable_url(url: &str) -> bool {
    normalized_url(url).is_some()
}

/// Canonicalize at dispatch, including native UI actions which did not
/// originate in markdown. Pass the original input to the core validator
/// so trimming cannot silently discard a control character.
pub(crate) fn normalized_url(url: &str) -> Option<String> {
    if !crate::ui::markdown::is_safe_markdown_url(url) {
        return None;
    }
    let normalized = claudette::external_url::normalize_external_url(url).ok()?;
    (!normalized.eq_ignore_ascii_case("mailto:")).then_some(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        text: Option<String>,
        set: Vec<String>,
        primary: Vec<String>,
    }

    impl TextClipboard for Fake {
        fn get_text(&mut self) -> Option<String> {
            self.text.clone()
        }
        fn set_text(&mut self, text: &str) {
            self.set.push(text.to_string());
        }
        fn set_primary(&mut self, text: &str) {
            self.primary.push(text.to_string());
        }
    }

    fn pastes(events: &[egui::Event]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Paste(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn paste_takes_the_os_text_with_unix_newlines() {
        let mut os = Fake {
            text: Some("a\r\nb".into()),
            ..Fake::default()
        };
        let mut events = vec![egui::Event::Paste(SEED.into()), egui::Event::Copy];
        rewrite_pastes(&mut events, Some(&mut os));
        assert_eq!(pastes(&events), ["a\nb"]);
        assert_eq!(events.len(), 2, "other events are untouched");
    }

    #[test]
    fn paste_is_dropped_when_the_os_clipboard_has_no_text() {
        for text in [None, Some(String::new())] {
            let mut os = Fake {
                text,
                ..Fake::default()
            };
            let mut events = vec![egui::Event::Paste("stale in-app copy".into())];
            rewrite_pastes(&mut events, Some(&mut os));
            assert!(events.is_empty());
        }
    }

    #[test]
    fn without_an_os_clipboard_in_app_pastes_survive_but_the_seed_does_not() {
        let mut events = vec![
            egui::Event::Paste("copied here".into()),
            egui::Event::Paste(SEED.into()),
        ];
        rewrite_pastes(&mut events, None);
        assert_eq!(pastes(&events), ["copied here"]);
    }

    #[test]
    fn copies_reach_the_os_and_links_are_taken_out() {
        let mut os = Fake::default();
        let mut cmds = vec![
            OutputCommand::CopyText("hello".into()),
            OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://example.com")),
            OutputCommand::TextSelectionSettled("sel".into()),
        ];
        let urls = process_commands(&mut cmds, &mut os, false);
        assert_eq!(urls, ["https://example.com"]);
        assert_eq!(os.set, ["hello"]);
        assert_eq!(os.primary, ["sel"]);
        // The copy stays so egui-winit's fallback clipboard mirrors it.
        assert!(matches!(&cmds[0], OutputCommand::CopyText(t) if t == "hello"));
        assert!(!cmds.iter().any(|c| matches!(c, OutputCommand::OpenUrl(_))));
    }

    #[test]
    fn the_seed_goes_to_egui_winit_but_never_to_the_os() {
        let mut os = Fake::default();
        let mut cmds = Vec::new();
        process_commands(&mut cmds, &mut os, true);
        assert!(matches!(&cmds[..], [OutputCommand::CopyText(t)] if t == SEED));
        // A later frame re-processing the seeded output does not leak it.
        process_commands(&mut cmds, &mut os, false);
        assert!(os.set.is_empty());
    }

    #[test]
    fn external_links_use_the_normalized_url_at_dispatch() {
        assert_eq!(
            normalized_url("HTTPS://EXAMPLE.COM/notes and docs/é").as_deref(),
            Some("https://example.com/notes%20and%20docs/%C3%A9")
        );
        assert_eq!(
            normalized_url("mailto:a@b.c").as_deref(),
            Some("mailto:a@b.c")
        );
        assert_eq!(normalized_url("https://example.org/\t"), None);
        assert_eq!(normalized_url("mailto:"), None);
    }

    #[test]
    fn only_web_and_mail_links_open() {
        for ok in [
            "https://github.com/x",
            "http://localhost:3000",
            "HTTPS://EXAMPLE.COM",
            "mailto:a@b.c",
        ] {
            assert!(is_openable_url(ok), "{ok}");
        }
        for bad in [
            "https://example.invalid/bad\nlink",
            "https://exa mple.invalid/test",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "vscode://x",
            "/Applications/Calculator.app",
            "https://",
            "",
        ] {
            assert!(!is_openable_url(bad), "{bad}");
        }
    }
}
