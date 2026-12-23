//! The native code editor behind file tabs:
//! an editable buffer per open file with undo/redo, dirty tracking, save,
//! find & replace, go-to-line, a git gutter, and an optional minimap.
//!
//! Model and editing live here; `view` draws and routes input, `menu`
//! draws the `File Edit View Go` bar. Docs are keyed by
//! `(workspace_id, path)` and survive tab switches, so unsaved edits do too.

pub mod buffer;
pub mod cursors;
mod disk;
pub mod find;
mod folding;
pub mod format;
pub mod gutter;
pub mod highlight;
mod indent;
pub mod input;
pub mod intel;
mod language;
mod lines;
mod marks;
pub mod menu;
pub mod minimap;
mod navigation;
pub use navigation::Jump;
pub mod overlay;
mod pairs;
mod problems;
pub use problems::Problem;
mod suggest;
pub mod symbols;
pub mod view;
mod whitespace;

use std::sync::Arc;
use std::time::Instant;

use buffer::{Buffer, Pos, Selection, Splice};
use cursors::Change;
use find::FindState;
use gutter::{GutterBase, LineMark};
use history::History;

pub mod history;

use crate::backend::{Command, ToastKind};
use crate::state::AppState;
use crate::ui::syntax::Lang;

/// Base font size at zoom 1.0.
pub const BASE_FONT_SIZE: f32 = 13.0;
pub const ZOOM_STEP: f32 = 0.1;
pub const ZOOM_MIN: f32 = 0.7;
pub const ZOOM_MAX: f32 = 2.0;

pub fn clamp_zoom(z: f32) -> f32 {
    if z.is_finite() {
        ((z * 100.0).round() / 100.0).clamp(ZOOM_MIN, ZOOM_MAX)
    } else {
        1.0
    }
}

/// The editor's View-menu preferences, persisted in app settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorPrefs {
    pub word_wrap: bool,
    pub line_numbers: bool,
    pub minimap: bool,
    pub gutter_base: GutterBase,
    pub font_zoom: f32,
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self {
            word_wrap: true,
            line_numbers: true,
            minimap: false,
            gutter_base: GutterBase::Head,
            font_zoom: 1.0,
        }
    }
}

impl EditorPrefs {
    /// Hydration: wrap and numbers default on (only an explicit
    /// `"false"` turns them off), the minimap only on `"true"`.
    pub fn from_settings(g: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            word_wrap: g("editor_word_wrap").as_deref() != Some("false"),
            line_numbers: g("editor_line_numbers").as_deref() != Some("false"),
            minimap: g("editor_minimap_enabled").as_deref() == Some("true"),
            gutter_base: GutterBase::from_setting(g("editor_git_gutter_base").as_deref()),
            font_zoom: g("editor_font_zoom")
                .and_then(|v| v.trim().parse::<f32>().ok())
                .map(clamp_zoom)
                .unwrap_or(1.0),
        }
    }

    pub fn font_size(&self) -> f32 {
        BASE_FONT_SIZE * self.font_zoom
    }

    /// 20 at 13px on macOS, 18 elsewhere.
    pub fn line_height(&self) -> f32 {
        let ratio = if cfg!(target_os = "macos") { 1.5 } else { 1.35 };
        (self.font_size() * ratio).round()
    }
}

/// A preference the View menu flips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pref {
    WordWrap,
    LineNumbers,
    Minimap,
    GutterBase,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DocStatus {
    Loading,
    Ready,
    Image {
        image: crate::ui::blocks::loader::Picture,
        bytes: u64,
    },
    Large(Arc<crate::backend::viewer::LargeText>),
    Failed(String),
}

#[derive(Default)]
pub struct GutterState {
    /// Revision the base text was requested for (`HEAD` or a merge-base SHA).
    pub revision: Option<String>,
    /// `Some(None)`: the file doesn't exist at the revision (all lines added).
    pub base: Option<Option<Arc<String>>>,
    pub marks: Arc<Vec<LineMark>>,
    /// Doc version the marks were computed for.
    pub marks_for: Option<u64>,
    pub inflight: bool,
}

/// A one-shot scroll request for the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reveal {
    /// Keep the caret visible (minimal scroll).
    Caret,
    /// Put this line in the middle of the viewport.
    Center(usize),
    /// Like `Center`, unless the line is already in view.
    Show(usize),
    /// Scroll so this content-y offset is at the top (minimap drags).
    Offset(f32),
}

pub struct Doc {
    pub workspace_id: String,
    pub path: String,
    pub lang: Lang,
    pub status: DocStatus,
    pub symlink: bool,
    pub preview: bool,
    pub preview_images: Vec<String>,
    pub markdown: Option<(u64, Vec<crate::ui::markdown::Block>)>,
    pub buf: Buffer,
    indentation: indent::Indent,
    /// The first cursor, and the others.
    pub sel: Selection,
    pub more: Vec<cursors::Cursor>,
    /// Closing characters the editor added: `(open, close)`.
    closers: Vec<(Pos, Pos)>,
    /// The word ⌘D started from: later matches are whole words too.
    occurrence: Option<String>,
    pub drag: Option<input::Drag>,
    pub folds: folding::Folds,
    brackets: Option<(Pos, Pos)>,
    /// Version and selection `brackets` was found for.
    brackets_for: Option<(u64, Selection)>,
    suggest: Option<suggest::Suggest>,
    words: Option<suggest::Words>,
    problems: problems::Problems,
    /// What a language server adds.
    pub intel: intel::Intel,
    /// The workspace file that led to this one outside of it.
    pub origin: Option<String>,
    /// Text still being composed (IME).
    preedit: String,
    pub history: History,
    /// Another one on every buffer change (caches compare against it). No
    /// other text of any file ever has it.
    pub version: u64,
    pub content_id: u64,
    pub saved_id: u64,
    pub saving: Option<u64>,
    pub externally_changed: bool,
    disk: disk::ReadState,
    /// [`fingerprint`] of the file as last read from or written to disk: a
    /// save is refused (and asks) when the disk no longer matches it.
    pub disk_hash: Option<u64>,
    /// Lines changed since the caches last synced (composed).
    pub pending: Option<Splice>,
    /// The whole buffer was replaced: rebuild every cache.
    pub reset: bool,
    pub last_edit: Instant,
    pub find: Option<FindState>,
    /// The Go to Line bar's input (`Ctrl+G`).
    pub goto: Option<String>,
    /// The open Go to Symbol list.
    pub outline: Option<Box<crate::views::palette::symbols::Outline>>,
    /// Give the editor the keyboard once nothing covers it.
    pub refocus: bool,
    /// A command from outside the editor, for its next frame.
    pub asked: Option<menu::MenuCmd>,
    /// Live shortcuts that the context menu shows.
    pub keys: input::MenuKeys,
    pub gutter: GutterState,
    pub reveal: Option<Reveal>,
    pub link_highlight: Option<Selection>,
    /// Sticky x for Up/Down through short lines.
    pub desired_x: Option<f32>,
    /// Reveal a diff line or a transcript range once text loads.
    pub pending_jump: Option<Jump>,
    pub(crate) hl: Option<highlight::Highlight>,
    pub(crate) layout: Option<view::LayoutCache>,
    pub(crate) pages: Option<view::paged::Grid>,
}

impl Doc {
    /// Escape has something to close or collapse in this editor.
    pub fn wants_escape(&self) -> bool {
        self.suggest.is_some()
            || !self.more.is_empty()
            || self.find.is_some()
            || self.goto.is_some()
            || !self.sel.is_empty()
            || self.intel.wants_escape()
    }

    pub fn new(workspace_id: &str, path: &str) -> Self {
        Self {
            workspace_id: workspace_id.to_string(),
            path: path.to_string(),
            lang: Lang::from_path(path),
            status: DocStatus::Loading,
            symlink: false,
            preview: false,
            preview_images: Vec::new(),
            markdown: None,
            buf: Buffer::default(),
            indentation: indent::Indent::Spaces(4),
            sel: Selection::default(),
            more: Vec::new(),
            closers: Vec::new(),
            occurrence: None,
            drag: None,
            folds: Default::default(),
            brackets: None,
            brackets_for: None,
            suggest: None,
            words: None,
            problems: Default::default(),
            intel: Default::default(),
            origin: None,
            preedit: String::new(),
            history: History::default(),
            version: 0,
            content_id: 0,
            saved_id: 0,
            saving: None,
            externally_changed: false,
            disk: disk::ReadState::default(),
            disk_hash: None,
            pending: None,
            reset: true,
            last_edit: Instant::now(),
            find: None,
            goto: None,
            outline: None,
            refocus: false,
            asked: None,
            keys: Default::default(),
            gutter: GutterState::default(),
            reveal: None,
            link_highlight: None,
            desired_x: None,
            pending_jump: None,
            hl: None,
            layout: None,
            pages: None,
        }
    }

    pub fn move_to_path(&mut self, path: &str) {
        self.path = path.to_owned();
        self.lang = Lang::for_document(path, self.buf.line(0));
        self.preview &= self.lang == Lang::Markdown;
        self.markdown = None;
        self.gutter = GutterState::default();
        self.disk = Default::default();
        self.hl = None;
        self.layout = None;
        self.pages = None;
        self.bump_reset();
    }

    pub fn markdown_blocks(&mut self) -> &[crate::ui::markdown::Block] {
        if self
            .markdown
            .as_ref()
            .is_none_or(|(v, _)| *v != self.version)
        {
            self.markdown = Some((
                self.version,
                crate::ui::markdown::parse_blocks(&self.text()),
            ));
        }
        &self.markdown.as_ref().unwrap().1
    }

    pub fn agent_kind(&self) -> Option<claudette::agent_files::AgentFileKind> {
        match &self.status {
            DocStatus::Large(text) => text.agent,
            _ => None,
        }
    }

    pub fn source_visible(&self) -> bool {
        !self.preview && matches!(&self.status, DocStatus::Ready | DocStatus::Large(_))
    }

    pub fn is_dirty(&self) -> bool {
        self.status == DocStatus::Ready && self.content_id != self.saved_id
    }

    pub fn problems(&self) -> &[Problem] {
        &self.problems.list
    }

    /// What the open list offers.
    pub fn suggestions(&self) -> impl Iterator<Item = &str> {
        self.suggest.iter().flat_map(suggest::Suggest::labels)
    }

    pub fn text(&self) -> String {
        self.buf.to_text()
    }

    /// First load (or Revert): replace everything, forget history.
    pub fn load(&mut self, text: &str) {
        self.disk_hash = Some(fingerprint(text.as_bytes()));
        self.buf = Buffer::from_text(text);
        self.lang = Lang::for_document(&self.path, self.buf.line(0));
        self.indentation = indent::Indent::detect(&self.buf);
        self.history.clear();
        self.content_id = self.history.fresh_id();
        self.saved_id = self.content_id;
        self.select(Selection::caret(self.buf.clamp(self.sel.head)));
        self.status = DocStatus::Ready;
        self.pages = None;
        self.bump_reset();
    }

    /// The file changed on disk while the buffer is clean: take the new
    /// text as an undoable edit.
    pub fn reload_external(&mut self, text: &str) {
        if self.status != DocStatus::Ready {
            self.load(text);
            return;
        }
        self.disk_hash = Some(fingerprint(text.as_bytes()));
        let next = Buffer::from_text(text);
        if self.buf == next {
            return;
        }
        let after = Selection::caret(next.clamp(self.sel.head));
        self.content_id =
            self.history
                .replace_baseline(&mut self.buf, &next, self.sel, after, self.content_id);
        self.buf = next;
        self.lang = Lang::for_document(&self.path, self.buf.line(0));
        self.indentation = indent::Indent::detect(&self.buf);
        self.saved_id = self.content_id;
        self.select(after);
        self.desired_x = None;
        self.reveal = Some(Reveal::Caret);
        self.bump_reset();
    }

    fn bump_reset(&mut self) {
        self.closers.clear();
        self.problems = Default::default();
        self.suggest = None;
        self.intel.reset();
        self.link_highlight = None;
        self.markdown = None;
        self.words = None;
        self.version = claudette::lsp::next_version();
        self.reset = true;
        self.pending = None;
    }

    fn note_splice(&mut self, sp: Splice) {
        self.link_highlight = None;
        self.markdown = None;
        self.folds.splice(sp);
        self.problems.splice(sp);
        self.intel.splice(sp);
        self.pending = Some(highlight::compose(self.pending, sp));
        self.version = claudette::lsp::next_version();
        self.last_edit = Instant::now();
    }

    /// Replace each selection with `text`, caret after it.
    pub fn insert(&mut self, text: &str, typing: bool) {
        let typing = typing && self.all().iter().all(Selection::is_empty);
        self.replace_each(typing, |_, s, _| {
            let (a, b) = s.range();
            (a, b, text.to_owned(), String::new())
        });
    }

    pub fn undo(&mut self) {
        if let Some(r) = self.history.undo(&mut self.buf) {
            self.replay(r);
        }
    }

    pub fn redo(&mut self) {
        if let Some(r) = self.history.redo(&mut self.buf) {
            self.replay(r);
        }
    }

    fn replay(&mut self, r: history::Replay) {
        for sp in r.splices {
            self.note_splice(sp);
        }
        self.content_id = r.content_id;
        self.closers.clear();
        self.intel.replayed(self.content_id);
        let clamped = |s: Selection| Selection {
            anchor: self.buf.clamp(s.anchor),
            head: self.buf.clamp(s.head),
        };
        let others = r.others.into_iter().map(clamped);
        let sels = std::iter::once(clamped(r.selection))
            .chain(others)
            .collect();
        self.select_many(sels);
        self.reveal = Some(Reveal::Caret);
    }

    /// Go → Next/Previous Change: jump to the next git-gutter block.
    pub fn goto_change(&mut self, forward: bool) {
        if let Some(line) = gutter::next_change(&self.gutter.marks, self.sel.head.line, forward) {
            self.move_to(Pos::new(line, 0), false);
            self.reveal = Some(Reveal::Center(line));
        }
    }

    pub fn select_all(&mut self) {
        self.select(Selection {
            anchor: Pos::default(),
            head: self.buf.end(),
        });
    }

    pub fn selected_text(&self) -> String {
        let (a, b) = self.sel.range();
        self.buf.text_range(a, b)
    }

    /// Move the caret (extending the selection when `extend`).
    pub fn move_to(&mut self, p: Pos, extend: bool) {
        self.link_highlight = None;
        let p = self.buf.clamp(p);
        self.history.seal();
        self.more.clear();
        if extend {
            self.sel.head = p;
        } else {
            self.sel = Selection::caret(p);
        }
        self.reveal = Some(Reveal::Caret);
    }

    pub fn go_to_line(&mut self, line_1: usize, col_1: Option<usize>) {
        let line = line_1.saturating_sub(1).min(self.buf.line_count() - 1);
        let col = col_1.map(|c| c.saturating_sub(1)).unwrap_or(0);
        self.move_to(Pos::new(line, col), false);
        self.reveal = Some(Reveal::Center(line));
    }

    /// Open find (`replace`: also the replace row), seeded from a
    /// single-line selection.
    pub fn open_find(&mut self, replace: bool) {
        let word = self
            .word_here(self.sel.head)
            .filter(|_| self.sel.is_empty());
        let word = word.map(|(a, b)| self.buf.text_range(a, b));
        let seed = (!self.sel.is_empty()
            && self.sel.anchor.line == self.sel.head.line
            && self.sel.anchor.col.abs_diff(self.sel.head.col) <= 2048)
            .then(|| self.selected_text());
        let f = self.find.get_or_insert_with(FindState::default);
        if let Some(q) = seed.or(word) {
            f.query = if f.regex { find::escape(&q) } else { q };
        }
        f.replace_open = replace && !self.buf.read_only();
        f.focus = true;
        self.goto = None;
    }

    /// Select match `m` and scroll to it.
    pub fn select_match(&mut self, m: find::Match) {
        self.select(Selection {
            anchor: m.start,
            head: m.end,
        });
        self.reveal = Some(Reveal::Center(m.start.line));
    }

    pub fn find_step(&mut self, forward: bool) {
        let (buf, version, caret) = (&self.buf, self.version, self.sel.head);
        let Some(f) = self.find.as_mut() else { return };
        f.refresh(buf, version, caret);
        if let Some(m) = f.step(forward) {
            self.select_match(m);
        }
    }

    /// Replace the current match, then advance to the next one.
    pub fn replace_current(&mut self) {
        if self.buf.read_only() {
            return;
        }
        let (version, caret) = (self.version, self.sel.head);
        let Some(f) = self.find.as_mut() else { return };
        f.refresh(&self.buf, version, caret);
        let Some(m) = f.current_match() else { return };
        let with = f.replacement(&self.buf, m);
        let end = Buffer::pos_after(m.start, &with);
        self.change(vec![Change::new(m.start, m.end, with)], false, |_| {
            vec![Selection::caret(end)]
        });
        let (version, buf) = (self.version, &self.buf);
        if let Some(f) = self.find.as_mut() {
            f.refresh(buf, version, end);
            if let Some(next) = f.current_match() {
                self.select_match(next);
            }
        }
    }

    /// Replace every match as one undo step. Returns how many.
    pub fn replace_all(&mut self) -> usize {
        if self.buf.read_only() {
            return 0;
        }
        let (version, caret) = (self.version, self.sel.head);
        let Some(f) = self.find.as_mut() else {
            return 0;
        };
        f.refresh(&self.buf, version, caret);
        let matches = f.matches.clone();
        let edit = |m: &find::Match| Change::new(m.start, m.end, f.replacement(&self.buf, *m));
        let edits = matches.iter().map(edit).collect();
        self.change(edits, false, |m| vec![Selection::caret(m.at(caret, false))]);
        matches.len()
    }
}

pub type DocKey = (String, String);

pub use claudette::file_expand::fingerprint;

/// Why a save did not land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The file changed (or was deleted) on disk since it was loaded.
    Conflict {
        deleted: bool,
    },
    Failed(String),
}

pub fn key(workspace_id: &str, path: &str) -> DocKey {
    (workspace_id.to_string(), path.to_string())
}

pub use disk::{on_content, on_saved, open, refresh, reload_clean, revert, save, save_forced};

/// Flip a View-menu preference and persist it.
pub fn toggle_pref(s: &mut AppState, pref: Pref) {
    let p = &mut s.editor_prefs;
    let (k, v) = match pref {
        Pref::WordWrap => {
            p.word_wrap = !p.word_wrap;
            ("editor_word_wrap", p.word_wrap.to_string())
        }
        Pref::LineNumbers => {
            p.line_numbers = !p.line_numbers;
            ("editor_line_numbers", p.line_numbers.to_string())
        }
        Pref::Minimap => {
            p.minimap = !p.minimap;
            ("editor_minimap_enabled", p.minimap.to_string())
        }
        Pref::GutterBase => {
            p.gutter_base = match p.gutter_base {
                GutterBase::Head => GutterBase::MergeBase,
                GutterBase::MergeBase => GutterBase::Head,
            };
            (
                "editor_git_gutter_base",
                p.gutter_base.as_setting().to_string(),
            )
        }
    };
    s.settings.insert(k.to_string(), v.clone());
    s.send(Command::SaveSetting {
        key: k.to_string(),
        value: v,
    });
}

/// View → Zoom In/Out/Reset (`delta == 0`: reset to 1.0).
pub fn zoom(s: &mut AppState, delta: f32) {
    let z = if delta == 0.0 {
        1.0
    } else {
        clamp_zoom(s.editor_prefs.font_zoom + delta)
    };
    if (z - s.editor_prefs.font_zoom).abs() < f32::EPSILON {
        return;
    }
    s.editor_prefs.font_zoom = z;
    let v = format!("{z:.2}");
    s.settings.insert("editor_font_zoom".into(), v.clone());
    s.send(Command::SaveSetting {
        key: "editor_font_zoom".into(),
        value: v,
    });
}

/// Keep the gutter's base text and marks current. Called each frame the
/// doc is visible; cheap when nothing changed. Returns how long to wait
/// before the debounced recompute is due, if one is pending.
pub fn sync_gutter(
    s: &mut AppState,
    workspace_id: &str,
    path: &str,
) -> Option<std::time::Duration> {
    let revision = match s.editor_prefs.gutter_base {
        GutterBase::Head => Some("HEAD".to_string()),
        GutterBase::MergeBase => s
            .changes
            .get(workspace_id)
            .and_then(|c| c.merge_base.clone()),
    };
    let worktree = s
        .workspace(workspace_id)
        .and_then(|w| w.worktree_path.clone())?;
    let d = s.docs.get_mut(&key(workspace_id, path))?;
    if d.status != DocStatus::Ready || d.symlink {
        return None;
    }
    let revision = revision?;
    if d.gutter.revision.as_deref() != Some(revision.as_str()) {
        d.gutter.revision = Some(revision.clone());
        d.gutter.base = None;
        d.gutter.marks = Arc::default();
        d.gutter.marks_for = None;
        s.outbox.push(Command::LoadGutterBase {
            workspace_id: workspace_id.to_string(),
            worktree,
            path: path.to_string(),
            revision,
        });
        return None;
    }
    let base = d.gutter.base.clone()?;
    if d.gutter.marks_for == Some(d.version) || d.gutter.inflight {
        return None;
    }
    // Recompute 250ms after the last keystroke.
    let wait = std::time::Duration::from_millis(250).saturating_sub(d.last_edit.elapsed());
    if !wait.is_zero() && d.gutter.marks_for.is_some() {
        return Some(wait);
    }
    let text = d.text();
    if text.len() > gutter::MAX_BYTES || d.buf.line_count() > gutter::MAX_LINES {
        d.gutter.marks = Arc::default();
        d.gutter.marks_for = Some(d.version);
        return None;
    }
    d.gutter.inflight = true;
    let version = d.version;
    s.outbox.push(Command::ComputeGutter {
        workspace_id: workspace_id.to_string(),
        path: path.to_string(),
        version,
        base: base.unwrap_or_default(),
        text,
    });
    None
}

/// `Event::GutterBase`.
pub fn on_gutter_base(
    s: &mut AppState,
    workspace_id: &str,
    path: &str,
    revision: &str,
    base: Result<Option<String>, String>,
) {
    let Some(d) = s.docs.get_mut(&key(workspace_id, path)) else {
        return;
    };
    if d.gutter.revision.as_deref() != Some(revision) {
        return;
    }
    match base {
        Ok(b) => d.gutter.base = Some(b.map(Arc::new)),
        // Not a repo / bad revision: no gutter.
        Err(_) => {
            d.gutter.base = None;
        }
    }
    d.gutter.marks_for = None;
}

/// `Event::GutterMarks`.
pub fn on_gutter_marks(
    s: &mut AppState,
    workspace_id: &str,
    path: &str,
    version: u64,
    marks: Vec<LineMark>,
) {
    if let Some(d) = s.docs.get_mut(&key(workspace_id, path)) {
        d.gutter.inflight = false;
        d.gutter.marks = Arc::new(marks);
        d.gutter.marks_for = Some(version);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Doc {
        let mut d = Doc::new("w", "a.rs");
        d.load(text);
        d
    }

    #[test]
    fn prefs_hydrate_like_app_tsx() {
        let p = EditorPrefs::from_settings(|_| None);
        assert_eq!(p, EditorPrefs::default());
        let p = EditorPrefs::from_settings(|k| {
            Some(
                match k {
                    "editor_word_wrap" => "false",
                    "editor_line_numbers" => "false",
                    "editor_minimap_enabled" => "true",
                    "editor_git_gutter_base" => "merge_base",
                    "editor_font_zoom" => "5",
                    _ => return None,
                }
                .to_string(),
            )
        });
        assert!(!p.word_wrap && !p.line_numbers && p.minimap);
        assert_eq!(p.gutter_base, GutterBase::MergeBase);
        assert_eq!(p.font_zoom, ZOOM_MAX);
        let line = if cfg!(target_os = "macos") { 20. } else { 18. };
        assert_eq!(EditorPrefs::default().line_height(), line);
    }

    #[test]
    fn typing_marks_dirty_and_undo_cleans() {
        let mut d = doc("fn main() {}\n");
        assert!(!d.is_dirty());
        d.move_to(Pos::new(0, 12), false);
        for c in ["\n", "x"] {
            if c == "\n" {
                d.newline();
            } else {
                d.insert(c, true);
            }
        }
        assert!(d.is_dirty());
        assert_eq!(d.text(), "fn main() {}\nx\n");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "fn main() {}\n");
        assert!(!d.is_dirty(), "undo back to the saved text is clean");
        d.redo();
        assert!(d.is_dirty());
    }

    #[test]
    fn newline_keeps_indent_and_backspace_joins() {
        let mut d = doc("    let x = 1;");
        d.move_to(Pos::new(0, 14), false);
        d.newline();
        assert_eq!(d.text(), "    let x = 1;\n    ");
        assert_eq!(d.sel.head, Pos::new(1, 4));
        d.delete(false, false, true);
        d.delete(false, false, false);
        assert_eq!(d.text(), "    let x = 1;");
    }

    #[test]
    fn find_and_replace_all_is_one_undo_step() {
        let mut d = doc("foo bar foo\nFOO");
        d.open_find(true);
        let f = d.find.as_mut().unwrap();
        f.query = "foo".into();
        f.replace = "qux!".into();
        d.find_step(true);
        assert_eq!(d.find.as_ref().unwrap().count_label(), "2 of 3");
        assert_eq!(d.replace_all(), 3);
        assert_eq!(d.text(), "qux! bar qux!\nqux!");
        d.undo();
        assert_eq!(d.text(), "foo bar foo\nFOO");
    }

    #[test]
    fn replace_current_advances() {
        let mut d = doc("a1 a2 a3");
        d.open_find(true);
        let f = d.find.as_mut().unwrap();
        f.query = "a".into();
        f.case_sensitive = true;
        f.replace = "bb".into();
        // The current match starts at the caret.
        d.replace_current();
        assert_eq!(d.text(), "bb1 a2 a3");
        assert_eq!(d.selected_text(), "a");
        d.replace_current();
        assert_eq!(d.text(), "bb1 bb2 a3");
    }

    #[test]
    fn indent_and_outdent_selection() {
        let mut d = doc("a\nb\nc");
        d.sel = Selection {
            anchor: Pos::new(0, 0),
            head: Pos::new(1, 1),
        };
        d.indent(false);
        assert_eq!(d.text(), "    a\n    b\nc");
        d.indent(true);
        assert_eq!(d.text(), "a\nb\nc");
        d.undo();
        assert_eq!(d.text(), "    a\n    b\nc");
    }

    #[test]
    fn external_reload_is_undoable_and_clean() {
        let mut d = doc("one\n");
        d.reload_external("two\n");
        assert_eq!(d.text(), "two\n");
        assert!(!d.is_dirty());
        d.undo();
        assert_eq!(d.text(), "one\n");
    }

    #[test]
    fn go_to_line_clamps() {
        let mut d = doc("a\nb\nc");
        d.go_to_line(99, Some(5));
        assert_eq!(d.sel.head, Pos::new(2, 1));
        assert_eq!(d.reveal, Some(Reveal::Center(2)));
    }
}
