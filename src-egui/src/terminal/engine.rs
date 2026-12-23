//! The VT emulator behind a small trait, with Ghostty's `libghostty-vt` as
//! the implementation.
//!
//! The renderer, pane tree, PTY bridge and tab persistence only talk to
//! [`TerminalEngine`] and the plain data types in this file, never to the
//! FFI, so the engine can be swapped (or faked in tests) without touching
//! them.
//!
//! `libghostty_vt::Terminal` is `!Send + !Sync`. Every engine lives on the
//! UI thread for its whole life; PTY bytes reach it over a channel (see
//! `pty_session.rs`), and the renderer reads a [`RenderGrid`] the engine
//! refreshes only when Ghostty reports dirty rows.

use std::cell::RefCell;
use std::rc::Rc;

use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::key::{self, Mods};
use libghostty_vt::kitty::graphics::{self, DecodePng, DecodedImage, ImageFormat};
use libghostty_vt::mouse;
use libghostty_vt::render::{CellIterator, CursorVisualStyle, Dirty, RowIterator};
use libghostty_vt::screen::{CellWide, RowSemanticPrompt, Screen};
use libghostty_vt::selection::{FormatOptions, SelectLineOptions, SelectWordOptions, Selection};
use libghostty_vt::style::{Palette, PaletteIndex, RgbColor, StyleColor, Underline};
use libghostty_vt::terminal::{
    ColorScheme, ConformanceLevel, DeviceAttributeFeature, DeviceAttributes, DeviceType, Mode,
    Point, PointCoordinate, PrimaryDeviceAttributes, ScrollViewport, SecondaryDeviceAttributes,
    SizeReportSize, TertiaryDeviceAttributes,
};
use libghostty_vt::{RenderState, Terminal, TerminalOptions};

use super::osc::{OscScanner, SemanticMark, ShellState};
use super::placeholders;

/// Lines of scrollback each terminal keeps (Ghostty's default is ~10 MB of
/// pages).
pub const SCROLLBACK_LINES: usize = 10_000;
/// Kitty image storage per terminal.
const KITTY_STORAGE_BYTES: u64 = 64 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Engine-neutral data
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl From<RgbColor> for Rgb {
    fn from(c: RgbColor) -> Self {
        Self(c.r, c.g, c.b)
    }
}

impl From<Rgb> for RgbColor {
    fn from(c: Rgb) -> Self {
        Self {
            r: c.0,
            g: c.1,
            b: c.2,
        }
    }
}

/// Cell attribute bits.
pub mod attr {
    pub const BOLD: u16 = 1 << 0;
    pub const ITALIC: u16 = 1 << 1;
    pub const FAINT: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const DOUBLE_UNDERLINE: u16 = 1 << 4;
    pub const CURLY_UNDERLINE: u16 = 1 << 5;
    pub const DOTTED_UNDERLINE: u16 = 1 << 6;
    pub const STRIKETHROUGH: u16 = 1 << 7;
    pub const INVERSE: u16 = 1 << 8;
    pub const INVISIBLE: u16 = 1 << 9;
    pub const OVERLINE: u16 = 1 << 10;
    /// First half of a double-width cell.
    pub const WIDE: u16 = 1 << 11;
    /// Second half of a wide cell (or the wrap spacer); never drawn.
    pub const SPACER: u16 = 1 << 12;
    pub const BLINK: u16 = 1 << 13;
    pub const ANY_UNDERLINE: u16 =
        UNDERLINE | DOUBLE_UNDERLINE | CURLY_UNDERLINE | DOTTED_UNDERLINE;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GridCell {
    /// Byte range of the cell's grapheme cluster in [`GridRow::text`].
    pub start: u32,
    pub len: u16,
    /// `None` = the terminal's default foreground.
    pub fg: Option<Rgb>,
    /// `None` = the terminal's default background.
    pub bg: Option<Rgb>,
    pub underline_color: Option<Rgb>,
    pub flags: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GridRow {
    pub text: String,
    pub cells: Vec<GridCell>,
    pub(super) placeholders: Vec<placeholders::Run>,
    /// Inclusive selected column range.
    pub selection: Option<(u16, u16)>,
    /// The row carries an OSC 133 prompt.
    pub prompt: bool,
}

impl GridRow {
    pub fn cell_text(&self, c: &GridCell) -> &str {
        let s = c.start as usize;
        self.text.get(s..s + c.len as usize).unwrap_or("")
    }

    /// The row as plain text, wide spacers dropped, trailing blanks trimmed.
    pub fn plain(&self) -> String {
        let mut out = String::with_capacity(self.cells.len());
        for c in &self.cells {
            if c.flags & attr::SPACER != 0 {
                continue;
            }
            let t = self.cell_text(c);
            out.push_str(if t.is_empty() { " " } else { t });
        }
        out.truncate(out.trim_end().len());
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
    BlockHollow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorState {
    pub x: u16,
    pub y: u16,
    pub shape: CursorShape,
    pub blinking: bool,
    /// The cursor sits on a double-width cell.
    pub wide: bool,
}

/// The visible viewport, refreshed in place each time the engine is dirty.
#[derive(Debug, Clone, Default)]
pub struct RenderGrid {
    pub cols: u16,
    pub rows: Vec<GridRow>,
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor_color: Option<Rgb>,
    pub cursor: Option<CursorState>,
    /// Bumped on every refresh that changed something.
    pub generation: u64,
}

impl RenderGrid {
    pub fn lines(&self) -> Vec<String> {
        self.rows.iter().map(GridRow::plain).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    /// Cell size in physical pixels (for image protocols and size reports).
    pub cell_w_px: u32,
    pub cell_h_px: u32,
}

/// Scroll position: rows of the whole screen, the viewport's first row,
/// and the viewport height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollState {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
}

impl ScrollState {
    pub fn at_bottom(&self) -> bool {
        self.offset + self.len >= self.total
    }
}

/// A cell position in whole-screen coordinates (scrollback row 0 is the
/// oldest line), stable while the viewport scrolls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScreenPos {
    pub row: u32,
    pub col: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    Press,
    Repeat,
    Release,
}

#[derive(Debug, Clone)]
pub struct KeyInput {
    pub key: egui::Key,
    pub mods: egui::Modifiers,
    pub action: KeyAction,
    /// The text the key produced, when it produced any.
    pub text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy)]
pub struct MouseInput {
    pub action: MouseAction,
    pub button: Option<MouseButton>,
    /// Physical pixels from the grid's top-left.
    pub x_px: f32,
    pub y_px: f32,
    pub mods: egui::Modifiers,
    pub any_button_down: bool,
}

/// Colours the embedder supplies (the active theme).
#[derive(Debug, Clone, PartialEq)]
pub struct EngineTheme {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    pub ansi: [Rgb; 16],
    pub dark: bool,
}

/// One visible Kitty graphics placement.
#[derive(Debug, Clone)]
pub struct ImagePlacement {
    pub image_id: u32,
    /// Changes whenever the image's pixels change.
    pub image_generation: u64,
    pub width: u32,
    pub height: u32,
    /// RGBA8 pixels, present only when the caller asked for them.
    pub rgba: Option<Vec<u8>>,
    pub viewport_col: i32,
    pub viewport_row: i32,
    pub x_offset_px: u32,
    pub y_offset_px: u32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// Source rectangle in image pixels.
    pub source: [u32; 4],
    pub z: i32,
    pub(super) fragment: Option<placeholders::Fragment>,
}

/// The emulator interface the rest of the terminal code depends on.
pub trait TerminalEngine {
    /// Feed PTY output.
    fn feed(&mut self, bytes: &[u8]);
    /// Bytes the terminal wants written back to the PTY (query replies).
    fn take_replies(&mut self) -> Vec<u8>;
    /// OSC 133 marks seen since the last call.
    fn take_marks(&mut self) -> Vec<SemanticMark>;
    fn shell_state(&self) -> ShellState;
    fn resize(&mut self, size: GridSize);
    fn size(&self) -> GridSize;
    fn set_theme(&mut self, theme: &EngineTheme);
    /// Refresh `grid` if anything changed; returns whether it did.
    fn refresh(&mut self, grid: &mut RenderGrid) -> bool;
    fn encode_key(&mut self, input: &KeyInput) -> Vec<u8>;
    fn encode_paste(&mut self, text: &str) -> Vec<u8>;
    fn encode_mouse(&mut self, input: &MouseInput) -> Vec<u8>;
    /// Focus report, when the program enabled focus events.
    fn encode_focus(&mut self, focused: bool) -> Vec<u8>;
    fn mouse_tracking(&self) -> bool;
    fn alt_screen(&self) -> bool;
    fn alt_scroll(&self) -> bool;
    fn scroll(&mut self, delta_rows: isize);
    fn scroll_to_bottom(&mut self);
    fn scroll_to_row(&mut self, row: u64);
    fn scroll_state(&self) -> ScrollState;
    fn clear_scrollback(&mut self);
    fn select_range(&mut self, anchor: ScreenPos, head: ScreenPos);
    fn select_word(&mut self, anchor: ScreenPos, head: ScreenPos);
    fn select_line(&mut self, anchor: ScreenPos, head: ScreenPos);
    fn select_all(&mut self);
    fn clear_selection(&mut self);
    fn selection_text(&self) -> Option<String>;
    /// Every row of the active screen, scrollback included.
    fn screen_lines(&self) -> Vec<String>;
    /// Whether screen row `row` continues a soft-wrapped row above it.
    fn row_continues(&self, row: u32) -> bool;
    /// [`Self::row_continues`] for the first `rows` screen rows.
    fn wrapped_rows(&self, rows: usize) -> Vec<bool> {
        (0..rows).map(|r| self.row_continues(r as u32)).collect()
    }
    /// The OSC 8 hyperlink of a cell.
    fn hyperlink_at(&self, at: ScreenPos) -> Option<String>;
    /// Window title (OSC 0/2).
    fn title(&self) -> String;
    /// Working directory (OSC 7, a `file://` URL).
    fn pwd(&self) -> String;
    fn kitty_placements(
        &mut self,
        grid: &RenderGrid,
        need_pixels: &mut dyn FnMut(u32, u64, [u32; 2]) -> bool,
        out: &mut Vec<ImagePlacement>,
    );
}

// ---------------------------------------------------------------------------
// Ghostty
// ---------------------------------------------------------------------------

/// State the effect callbacks write while `vt_write` runs.
#[derive(Debug, Default)]
struct Effects {
    replies: Vec<u8>,
    size: Option<SizeReportSize>,
    dark: bool,
}

mod image_columns;
use image_columns::ImageColumns;

pub struct GhosttyEngine {
    term: Terminal<'static, 'static>,
    render: RenderState<'static>,
    rows_it: RowIterator<'static>,
    cells_it: CellIterator<'static>,
    key_enc: key::Encoder<'static>,
    key_ev: key::Event<'static>,
    mouse_enc: mouse::Encoder<'static>,
    mouse_ev: mouse::Event<'static>,
    placements: Option<graphics::PlacementIterator<'static>>,
    image_columns: [ImageColumns; 2],
    effects: Rc<RefCell<Effects>>,
    osc: OscScanner,
    marks: Vec<SemanticMark>,
    shell: ShellState,
    size: GridSize,
    // Only for painting default ANSI foregrounds. Ghostty still reports
    // the unmodified palette to applications requesting it via OSC.
    light_ansi: Option<(Rgb, [Rgb; 16])>,
    force_full: bool,
    scratch: String,
}

impl std::fmt::Debug for GhosttyEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GhosttyEngine")
            .field("size", &self.size)
            .field("shell", &self.shell)
            .finish_non_exhaustive()
    }
}

/// The default 16-colour palette (Tango).
pub const ANSI_PALETTE: [Rgb; 16] = [
    Rgb(0x2e, 0x34, 0x36),
    Rgb(0xcc, 0x00, 0x00),
    Rgb(0x4e, 0x9a, 0x06),
    Rgb(0xc4, 0xa0, 0x00),
    Rgb(0x34, 0x65, 0xa4),
    Rgb(0x75, 0x50, 0x7b),
    Rgb(0x06, 0x98, 0x9a),
    Rgb(0xd3, 0xd7, 0xcf),
    Rgb(0x55, 0x57, 0x53),
    Rgb(0xef, 0x29, 0x29),
    Rgb(0x8a, 0xe2, 0x34),
    Rgb(0xfc, 0xe9, 0x4f),
    Rgb(0x72, 0x9f, 0xcf),
    Rgb(0xad, 0x7f, 0xa8),
    Rgb(0x34, 0xe2, 0xe2),
    Rgb(0xee, 0xee, 0xec),
];

fn err(e: libghostty_vt::Error) -> String {
    format!("libghostty-vt: {e:?}")
}

impl GhosttyEngine {
    pub fn new(size: GridSize) -> Result<Self, String> {
        // The PNG decoder is thread-local in libghostty-vt; every engine
        // lives on the UI thread, so installing it here covers them all.
        let _ = graphics::set_png_decoder(Some(Box::new(PngDecoder)));
        let mut term = Terminal::new(TerminalOptions {
            cols: size.cols.max(1),
            rows: size.rows.max(1),
            max_scrollback: SCROLLBACK_LINES,
        })
        .map_err(err)?;
        let effects = Rc::new(RefCell::new(Effects {
            dark: true,
            ..Effects::default()
        }));
        {
            let fx = effects.clone();
            term.on_pty_write(move |_t, data| fx.borrow_mut().replies.extend_from_slice(data))
                .map_err(err)?;
            let fx = effects.clone();
            term.on_size(move |_t| fx.borrow().size).map_err(err)?;
            let fx = effects.clone();
            term.on_color_scheme(move |_t| {
                Some(if fx.borrow().dark {
                    ColorScheme::Dark
                } else {
                    ColorScheme::Light
                })
            })
            .map_err(err)?;
            term.on_xtversion(|_t| Some(concat!("Claudette ", env!("CARGO_PKG_VERSION"))))
                .map_err(err)?;
            // Answer DA1/DA2/DA3 like a VT220 with ANSI colour, so shells
            // that wait on a DA reply (fish 4, some prompts) never stall.
            term.on_device_attributes(|_t| {
                Some(DeviceAttributes {
                    primary: PrimaryDeviceAttributes::new(
                        ConformanceLevel::VT220,
                        &[
                            DeviceAttributeFeature::COLUMNS_132,
                            DeviceAttributeFeature::SELECTIVE_ERASE,
                            DeviceAttributeFeature::ANSI_COLOR,
                        ],
                    ),
                    secondary: SecondaryDeviceAttributes {
                        device_type: DeviceType::VT220,
                        firmware_version: 1,
                        rom_cartridge: 0,
                    },
                    tertiary: TertiaryDeviceAttributes::default(),
                })
            })
            .map_err(err)?;
        }
        let _ = term.set_kitty_image_storage_limit(KITTY_STORAGE_BYTES);
        // Files / shared memory would let any program read local paths
        // into our process; only direct (in-band) transmission is allowed.
        let _ = term.set_kitty_image_from_file_allowed(false);
        let _ = term.set_kitty_image_from_temp_file_allowed(false);
        let _ = term.set_kitty_image_from_shared_mem_allowed(false);
        let _ = term.set_mode(Mode::GRAPHEME_CLUSTER, true);
        let _ = term.set_mode(Mode::ALT_SCROLL, true);
        let mut engine = Self {
            term,
            render: RenderState::new().map_err(err)?,
            rows_it: RowIterator::new().map_err(err)?,
            cells_it: CellIterator::new().map_err(err)?,
            key_enc: key::Encoder::new().map_err(err)?,
            key_ev: key::Event::new().map_err(err)?,
            mouse_enc: mouse::Encoder::new().map_err(err)?,
            mouse_ev: mouse::Event::new().map_err(err)?,
            placements: graphics::PlacementIterator::new().ok(),
            image_columns: Default::default(),
            effects,
            osc: OscScanner::default(),
            marks: Vec::new(),
            shell: ShellState::default(),
            size,
            light_ansi: None,
            force_full: true,
            scratch: String::with_capacity(16),
        };
        engine.resize(size);
        engine.set_theme(&EngineTheme {
            fg: Rgb(0xf0, 0xeb, 0xe5),
            bg: Rgb(0x1c, 0x18, 0x15),
            cursor: Rgb(0xe0, 0x78, 0x50),
            ansi: ANSI_PALETTE,
            dark: true,
        });
        Ok(engine)
    }

    /// ZLE moves up by the *old* number of input rows before it repaints.
    /// Ghostty clears the cells on resize but leaves their soft-wrap flags,
    /// so reflow can collapse those blank rows and ZLE overwrites output.
    /// Erase from the marked prompt first (ED resets wraps), keeping the
    /// cursor on the same row. This never writes to the PTY.
    fn prepare_prompt_redraw(&mut self) {
        if !self.osc.redraw_prompt || self.shell != ShellState::Prompt || self.alt_screen() {
            return;
        }
        let Ok(cursor) = self.term.cursor_y() else {
            return;
        };
        for y in (0..=cursor).rev() {
            let Ok(row) = self
                .term
                .grid_ref(Point::Active(PointCoordinate { x: 0, y: y.into() }))
                .and_then(|g| g.row())
            else {
                return;
            };
            if row.semantic_prompt().ok() == Some(RowSemanticPrompt::Prompt) {
                let up = cursor - y;
                if up > 0 {
                    self.term
                        .vt_write(format!("\r\x1b[{up}A\x1b[J\x1b[{up}B").as_bytes());
                } else {
                    self.term.vt_write(b"\r\x1b[J");
                }
                return;
            }
            if !row.is_wrap_continuation().unwrap_or(false)
                && row.semantic_prompt().ok() != Some(RowSemanticPrompt::Continuation)
            {
                return;
            }
        }
    }

    fn grid_ref_at(&self, p: ScreenPos) -> Option<libghostty_vt::screen::GridRef<'_>> {
        self.term
            .grid_ref(Point::Screen(PointCoordinate { x: p.col, y: p.row }))
            .ok()
    }

    fn fill_row(
        cells_it: &mut CellIterator<'static>,
        row: &libghostty_vt::render::RowIteration<'static, '_>,
        out: &mut GridRow,
        palette: &[RgbColor; 256],
        light_ansi: Option<&[Rgb; 16]>,
        scratch: &mut String,
    ) -> libghostty_vt::error::Result<()> {
        out.text.clear();
        out.cells.clear();
        out.placeholders.clear();
        out.selection = row.selection()?.map(|s| (s.start_x, s.end_x));
        out.prompt = row
            .raw_row()
            .and_then(|r| r.semantic_prompt())
            .is_ok_and(|p| p != RowSemanticPrompt::None);
        let mut cells = cells_it.update(row)?;
        while let Some(cell) = cells.next() {
            let raw = cell.raw_cell()?;
            let mut flags = match raw.wide()? {
                CellWide::Wide => attr::WIDE,
                CellWide::SpacerTail | CellWide::SpacerHead => attr::SPACER,
                CellWide::Narrow => 0,
            };
            let start = out.text.len() as u32;
            if flags & attr::SPACER == 0 && raw.has_text()? {
                // `graphemes_utf8` replaces the buffer's contents.
                scratch.clear();
                cell.graphemes_utf8(scratch)?;
                if let Some(marks) = scratch.strip_prefix(placeholders::MARKER) {
                    let style = cell.style()?;
                    placeholders::append(
                        &mut out.placeholders,
                        out.cells.len() as u16,
                        marks,
                        style.fg_color,
                        style.underline_color,
                    );
                } else {
                    out.text.push_str(scratch);
                }
            }
            let len = (out.text.len() as u32 - start) as u16;
            let bg = cell.bg_color()?.map(Rgb::from);
            let mut fg = None;
            let mut underline_color = None;
            if cell.has_styling()? {
                let st = cell.style()?;
                fg = cell.fg_color()?.map(Rgb::from);
                if st.bold {
                    flags |= attr::BOLD;
                }
                if let StyleColor::Palette(PaletteIndex(i)) = st.fg_color
                    && i < 16
                {
                    // Bold text draws in the bright colour.
                    let index = if st.bold && i < 8 { i + 8 } else { i } as usize;
                    let color = Rgb::from(palette[index]);
                    fg = Some(match light_ansi {
                        Some(colors)
                            if bg.is_none() && !st.inverse && color == ANSI_PALETTE[index] =>
                        {
                            colors[index]
                        }
                        _ => color,
                    });
                }
                if st.italic {
                    flags |= attr::ITALIC;
                }
                if st.faint {
                    flags |= attr::FAINT;
                }
                if st.blink {
                    flags |= attr::BLINK;
                }
                if st.inverse {
                    flags |= attr::INVERSE;
                }
                if st.invisible {
                    flags |= attr::INVISIBLE;
                }
                if st.strikethrough {
                    flags |= attr::STRIKETHROUGH;
                }
                if st.overline {
                    flags |= attr::OVERLINE;
                }
                flags |= match st.underline {
                    Underline::None => 0,
                    Underline::Double => attr::DOUBLE_UNDERLINE,
                    Underline::Curly => attr::CURLY_UNDERLINE,
                    Underline::Dotted | Underline::Dashed => attr::DOTTED_UNDERLINE,
                    _ => attr::UNDERLINE,
                };
                underline_color = match st.underline_color {
                    StyleColor::None => None,
                    StyleColor::Palette(PaletteIndex(i)) => Some(palette[i as usize].into()),
                    StyleColor::Rgb(c) => Some(c.into()),
                };
            }
            out.cells.push(GridCell {
                start,
                len,
                fg,
                bg,
                underline_color,
                flags,
            });
        }
        Ok(())
    }

    fn try_refresh(&mut self, grid: &mut RenderGrid) -> libghostty_vt::error::Result<bool> {
        let Self {
            term,
            render,
            rows_it,
            cells_it,
            force_full,
            light_ansi,
            scratch,
            ..
        } = self;
        let snap = render.update(term)?;
        let dirty = snap.dirty()?;
        let rows = snap.rows()? as usize;
        let cols = snap.cols()?;
        let resized = grid.rows.len() != rows || grid.cols != cols;
        if dirty == Dirty::Clean && !*force_full && !resized {
            return Ok(false);
        }
        let full = dirty == Dirty::Full || *force_full || resized;
        let colors = snap.colors()?;
        grid.fg = colors.foreground.into();
        grid.bg = colors.background.into();
        // Respect a background set by the application via OSC 11.
        let light_ansi = light_ansi
            .as_ref()
            .filter(|(bg, _)| *bg == grid.bg)
            .map(|(_, fg)| fg);
        grid.cursor_color = colors.cursor.map(Rgb::from);
        grid.cols = cols;
        grid.rows.resize_with(rows, GridRow::default);
        grid.cursor = if snap.cursor_visible()? {
            snap.cursor_viewport()?.map(|c| CursorState {
                x: c.x,
                y: c.y,
                shape: match snap.cursor_visual_style() {
                    Ok(CursorVisualStyle::Bar) => CursorShape::Bar,
                    Ok(CursorVisualStyle::Underline) => CursorShape::Underline,
                    Ok(CursorVisualStyle::BlockHollow) => CursorShape::BlockHollow,
                    _ => CursorShape::Block,
                },
                blinking: snap.cursor_blinking().unwrap_or(false),
                wide: c.at_wide_tail,
            })
        } else {
            None
        };
        let mut row_it = rows_it.update(&snap)?;
        let mut y = 0usize;
        while let Some(row) = row_it.next() {
            if y < rows && (full || row.dirty()?) {
                Self::fill_row(
                    cells_it,
                    row,
                    &mut grid.rows[y],
                    &colors.palette,
                    light_ansi,
                    scratch,
                )?;
            }
            row.set_dirty(false)?;
            y += 1;
        }
        snap.set_dirty(Dirty::Clean)?;
        *force_full = false;
        grid.generation = grid.generation.wrapping_add(1);
        Ok(true)
    }

    fn encode_key_inner(&mut self, input: &KeyInput) -> libghostty_vt::error::Result<Vec<u8>> {
        let Some((gkey, unshifted)) = super::keys::map_key(input.key) else {
            // Unmapped key with text (IME, dead keys): send the text.
            return Ok(input.text.clone().unwrap_or_default().into_bytes());
        };
        self.key_enc.set_options_from_terminal(&self.term);
        let action = match input.action {
            KeyAction::Press => key::Action::Press,
            KeyAction::Repeat => key::Action::Repeat,
            KeyAction::Release => key::Action::Release,
        };
        let mods = super::keys::map_mods(input.mods);
        // Text already reflects Shift, so Shift is "consumed" for it.
        let consumed = if input.text.is_some() && mods.contains(Mods::SHIFT) {
            Mods::SHIFT
        } else {
            Mods::empty()
        };
        self.key_ev
            .set_action(action)
            .set_key(gkey)
            .set_mods(mods)
            .set_consumed_mods(consumed)
            .set_composing(false)
            .set_utf8(input.text.clone());
        if let Some(c) = unshifted {
            self.key_ev.set_unshifted_codepoint(c);
        }
        let mut out = Vec::with_capacity(16);
        self.key_enc.encode_to_vec(&self.key_ev, &mut out)?;
        Ok(out)
    }
}

impl TerminalEngine for GhosttyEngine {
    fn feed(&mut self, bytes: &[u8]) {
        self.osc.scan(bytes, &mut self.marks);
        for m in &self.marks {
            self.shell = self.shell.apply(*m);
        }
        self.term.vt_write(bytes);
    }

    fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.effects.borrow_mut().replies)
    }

    fn take_marks(&mut self) -> Vec<SemanticMark> {
        std::mem::take(&mut self.marks)
    }

    fn shell_state(&self) -> ShellState {
        self.shell
    }

    fn resize(&mut self, size: GridSize) {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        if cols != self.size.cols {
            self.prepare_prompt_redraw();
        }
        if self
            .term
            .resize(cols, rows, size.cell_w_px.max(1), size.cell_h_px.max(1))
            .is_ok()
        {
            self.size = GridSize { cols, rows, ..size };
            self.effects.borrow_mut().size = Some(SizeReportSize {
                rows,
                columns: cols,
                cell_width: size.cell_w_px.max(1),
                cell_height: size.cell_h_px.max(1),
            });
            self.force_full = true;
        }
    }

    fn size(&self) -> GridSize {
        self.size
    }

    fn set_theme(&mut self, theme: &EngineTheme) {
        let _ = self.term.set_default_fg_color(Some(theme.fg.into()));
        let _ = self.term.set_default_bg_color(Some(theme.bg.into()));
        let _ = self
            .term
            .set_default_cursor_color(Some(theme.cursor.into()));
        let mut palette = Palette::default();
        for (i, c) in theme.ansi.iter().enumerate() {
            palette.set(PaletteIndex(i as u8), (*c).into());
        }
        let _ = self.term.set_default_color_palette(Some(palette));
        self.light_ansi = (!theme.dark).then(|| {
            use crate::theme::tokens::{luminance, readable_on_light};
            let color = |Rgb(r, g, b)| egui::Color32::from_rgb(r, g, b);
            let bg = luminance(color(theme.bg));
            (
                theme.bg,
                ANSI_PALETTE.map(|rgb| {
                    let c = readable_on_light(color(rgb), bg);
                    Rgb(c.r(), c.g(), c.b())
                }),
            )
        });
        self.effects.borrow_mut().dark = theme.dark;
        self.force_full = true;
    }

    fn refresh(&mut self, grid: &mut RenderGrid) -> bool {
        match self.try_refresh(grid) {
            Ok(changed) => changed,
            Err(e) => {
                tracing::warn!(target: "claudette::terminal", "render refresh failed: {e:?}");
                false
            }
        }
    }

    fn encode_key(&mut self, input: &KeyInput) -> Vec<u8> {
        self.encode_key_inner(input).unwrap_or_default()
    }

    fn encode_paste(&mut self, text: &str) -> Vec<u8> {
        let bracketed = self.term.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
        let mut data = text.as_bytes().to_vec();
        let mut buf = vec![0u8; data.len() + 16];
        loop {
            match libghostty_vt::paste::encode(&mut data, bracketed, &mut buf) {
                Ok(n) => {
                    buf.truncate(n);
                    return buf;
                }
                Err(libghostty_vt::Error::OutOfSpace { required }) => {
                    // `encode` rewrote `data` in place; start from the original.
                    data = text.as_bytes().to_vec();
                    buf.resize(required, 0);
                }
                Err(_) => return Vec::new(),
            }
        }
    }

    fn encode_mouse(&mut self, input: &MouseInput) -> Vec<u8> {
        let size = self.size;
        self.mouse_enc
            .set_options_from_terminal(&self.term)
            .set_size(mouse::EncoderSize {
                screen_width: size.cols as u32 * size.cell_w_px,
                screen_height: size.rows as u32 * size.cell_h_px,
                cell_width: size.cell_w_px,
                cell_height: size.cell_h_px,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            })
            .set_any_button_pressed(input.any_button_down);
        self.mouse_ev
            .set_action(match input.action {
                MouseAction::Press => mouse::Action::Press,
                MouseAction::Release => mouse::Action::Release,
                MouseAction::Motion => mouse::Action::Motion,
            })
            .set_button(input.button.map(|b| match b {
                MouseButton::Left => mouse::Button::Left,
                MouseButton::Middle => mouse::Button::Middle,
                MouseButton::Right => mouse::Button::Right,
                MouseButton::WheelUp => mouse::Button::Four,
                MouseButton::WheelDown => mouse::Button::Five,
            }))
            .set_mods(super::keys::map_mods(input.mods))
            .set_position(mouse::Position {
                x: input.x_px,
                y: input.y_px,
            });
        let mut out = Vec::new();
        let _ = self.mouse_enc.encode_to_vec(&self.mouse_ev, &mut out);
        out
    }

    fn encode_focus(&mut self, focused: bool) -> Vec<u8> {
        if !self.term.mode(Mode::FOCUS_EVENT).unwrap_or(false) {
            return Vec::new();
        }
        let ev = if focused {
            libghostty_vt::focus::Event::Gained
        } else {
            libghostty_vt::focus::Event::Lost
        };
        let mut buf = [0u8; 8];
        ev.encode(&mut buf)
            .map(|n| buf[..n].to_vec())
            .unwrap_or_default()
    }

    fn mouse_tracking(&self) -> bool {
        self.term.is_mouse_tracking().unwrap_or(false)
    }

    fn alt_screen(&self) -> bool {
        self.term.active_screen().ok() == Some(Screen::Alternate)
    }

    fn alt_scroll(&self) -> bool {
        self.term.mode(Mode::ALT_SCROLL).unwrap_or(false)
    }

    fn scroll(&mut self, delta_rows: isize) {
        if delta_rows != 0 {
            self.term.scroll_viewport(ScrollViewport::Delta(delta_rows));
        }
    }

    fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
    }

    fn scroll_to_row(&mut self, row: u64) {
        self.term.scroll_viewport(ScrollViewport::Row(row as usize));
    }

    fn scroll_state(&self) -> ScrollState {
        self.term
            .scrollbar()
            .map(|s| ScrollState {
                total: s.total,
                offset: s.offset,
                len: s.len,
            })
            .unwrap_or_default()
    }

    fn clear_scrollback(&mut self) {
        if self.alt_screen() {
            return;
        }
        // Keep the cursor's line (usually the
        // prompt) as the new first row and drop everything else.
        let y = self.term.cursor_y().unwrap_or(0);
        let x = self.term.cursor_x().unwrap_or(0);
        let mut seq = String::new();
        if y > 0 {
            seq.push_str(&format!("\x1b[{y}S"));
        }
        seq.push_str(&format!("\x1b[3J\x1b[1;{}H", x + 1));
        self.term.vt_write(seq.as_bytes());
        self.term.scroll_viewport(ScrollViewport::Bottom);
        self.force_full = true;
    }

    fn select_range(&mut self, anchor: ScreenPos, head: ScreenPos) {
        if let (Some(a), Some(h)) = (self.grid_ref_at(anchor), self.grid_ref_at(head)) {
            let sel = Selection::new(a, h, false);
            let _ = self.term.set_selection(Some(&sel));
        }
        self.force_full = true;
    }

    fn select_word(&mut self, anchor: ScreenPos, head: ScreenPos) {
        let word = |p: ScreenPos| {
            self.grid_ref_at(p).and_then(|r| {
                self.term
                    .select_word(SelectWordOptions::new(r))
                    .ok()
                    .flatten()
            })
        };
        let (a, h) = (word(anchor), word(head));
        let sel = match (a, h) {
            (Some(a), Some(h)) if head >= anchor => Some(Selection::new(a.start(), h.end(), false)),
            (Some(a), Some(h)) => Some(Selection::new(h.start(), a.end(), false)),
            (Some(a), None) => Some(a),
            _ => None,
        };
        let _ = self.term.set_selection(sel.as_ref());
        self.force_full = true;
    }

    fn select_line(&mut self, anchor: ScreenPos, head: ScreenPos) {
        let line = |p: ScreenPos| {
            self.grid_ref_at(p).and_then(|r| {
                self.term
                    .select_line(SelectLineOptions::new(r))
                    .ok()
                    .flatten()
            })
        };
        let (a, h) = (line(anchor), line(head));
        let sel = match (a, h) {
            (Some(a), Some(h)) if head >= anchor => Some(Selection::new(a.start(), h.end(), false)),
            (Some(a), Some(h)) => Some(Selection::new(h.start(), a.end(), false)),
            (Some(a), None) => Some(a),
            _ => None,
        };
        let _ = self.term.set_selection(sel.as_ref());
        self.force_full = true;
    }

    fn select_all(&mut self) {
        if let Ok(Some(sel)) = self.term.select_all() {
            let _ = self.term.set_selection(Some(&sel));
        }
        self.force_full = true;
    }

    fn clear_selection(&mut self) {
        let _ = self.term.set_selection(None);
        self.force_full = true;
    }

    fn selection_text(&self) -> Option<String> {
        let bytes = self
            .term
            .format_selection_alloc(
                None,
                FormatOptions::new()
                    .with_emit_format(Format::Plain)
                    .with_unwrap(true)
                    .with_trim(true),
            )
            .ok()
            .flatten()?;
        let s = String::from_utf8_lossy(&bytes).into_owned();
        (!s.is_empty()).then_some(s)
    }

    fn screen_lines(&self) -> Vec<String> {
        let opts = FormatterOptions::new()
            .with_format(Format::Plain)
            .with_unwrap(false)
            .with_trim(true);
        let Ok(mut f) = Formatter::new(&self.term, opts) else {
            return Vec::new();
        };
        match f.format_alloc(None) {
            Ok(bytes) => String::from_utf8_lossy(&bytes)
                .split('\n')
                .map(|l| l.trim_end_matches('\r').to_string())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn row_continues(&self, row: u32) -> bool {
        self.grid_ref_at(ScreenPos { row, col: 0 })
            .and_then(|g| g.row().ok())
            .is_some_and(|r| r.is_wrap_continuation().unwrap_or(false))
    }

    fn hyperlink_at(&self, at: ScreenPos) -> Option<String> {
        let mut buf = [0u8; 2048];
        let n = self.grid_ref_at(at)?.hyperlink_uri(&mut buf).ok()?;
        (n > 0).then(|| String::from_utf8_lossy(&buf[..n]).into_owned())
    }

    fn title(&self) -> String {
        self.term.title().unwrap_or_default().to_string()
    }

    fn pwd(&self) -> String {
        self.term.pwd().unwrap_or_default().to_string()
    }

    fn kitty_placements(
        &mut self,
        grid: &RenderGrid,
        need_pixels: &mut dyn FnMut(u32, u64, [u32; 2]) -> bool,
        out: &mut Vec<ImagePlacement>,
    ) {
        out.clear();
        let screen = usize::from(self.alt_screen());
        let Some(iter) = self.placements.as_mut() else {
            return;
        };
        let Ok(gfx) = self.term.kitty_graphics() else {
            return;
        };
        let Ok(mut it) = iter.update(&gfx) else {
            return;
        };
        let mut virtuals = None;
        let anchors = &mut self.image_columns[screen];
        anchors.update(gfx.generation().unwrap_or(0));
        let mut index = 0;
        while let Some(p) = it.next() {
            index += 1;
            let Ok(id) = p.image_id() else { continue };
            let Some(img) = gfx.image(id) else { continue };
            let (Ok(w), Ok(h)) = (img.width(), img.height()) else {
                continue;
            };
            let generation = img.generation().unwrap_or(0);
            let mut pixels = || {
                if !need_pixels(id, generation, [w, h]) {
                    return None;
                }
                to_rgba(img.format().ok()?, img.data().ok()?, w, h)
            };
            if p.is_virtual().unwrap_or(false) {
                let runs = virtuals.get_or_insert_with(|| placeholders::Index::new(grid));
                let extent = |n, pixels: u32, cell: u32| {
                    if n > 0 {
                        n
                    } else {
                        pixels.div_ceil(cell.max(1))
                    }
                };
                let columns = extent(p.columns().unwrap_or(0), w, self.size.cell_w_px);
                let rows = extent(p.rows().unwrap_or(0), h, self.size.cell_h_px);
                for (y, run) in runs.take(id, p.placement_id().unwrap_or(0)) {
                    if u32::from(run.row) >= rows || u32::from(run.col) >= columns {
                        continue;
                    }
                    out.push(ImagePlacement {
                        image_id: id,
                        image_generation: generation,
                        width: w,
                        height: h,
                        rgba: pixels(),
                        viewport_col: run.start.into(),
                        viewport_row: y,
                        x_offset_px: 0,
                        y_offset_px: 0,
                        pixel_width: w,
                        pixel_height: h,
                        source: [0, 0, w, h],
                        z: -1,
                        fragment: Some(placeholders::Fragment { run, columns, rows }),
                    });
                }
                continue;
            }
            let Ok(info) = p.placement_render_info(&img, &self.term) else {
                continue;
            };
            let viewport_col = anchors.column(
                index,
                grid,
                id,
                p.placement_id().unwrap_or(0),
                info.viewport_row,
                info.viewport_col,
            );
            if !info.viewport_visible {
                continue;
            }
            out.push(ImagePlacement {
                image_id: id,
                image_generation: generation,
                width: w,
                height: h,
                rgba: pixels(),
                fragment: None,
                viewport_col,
                viewport_row: info.viewport_row,
                x_offset_px: p.x_offset().unwrap_or(0),
                y_offset_px: p.y_offset().unwrap_or(0),
                pixel_width: info.pixel_width,
                pixel_height: info.pixel_height,
                source: [
                    info.source_x,
                    info.source_y,
                    info.source_width,
                    info.source_height,
                ],
                z: p.z().unwrap_or(0),
            });
        }
    }
}

/// Expand a stored Kitty image to RGBA8.
fn to_rgba(fmt: ImageFormat, data: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let px = (w as usize).checked_mul(h as usize)?;
    let out = match fmt {
        ImageFormat::Rgba if data.len() >= px * 4 => data[..px * 4].to_vec(),
        ImageFormat::Rgb if data.len() >= px * 3 => data[..px * 3]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        ImageFormat::Gray if data.len() >= px => {
            data[..px].iter().flat_map(|&g| [g, g, g, 255]).collect()
        }
        ImageFormat::GrayAlpha if data.len() >= px * 2 => data[..px * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        _ => return None,
    };
    Some(out)
}

/// PNG → RGBA8 for Kitty `f=100` transmissions. (The crate's own
/// `RustPngDecoder` decodes into a zero-length buffer in 0.2.2, so we ship
/// our own.)
struct PngDecoder;

impl DecodePng for PngDecoder {
    fn decode_png<'alloc>(
        &mut self,
        alloc: &'alloc libghostty_vt::alloc::Allocator<'_>,
        data: &[u8],
    ) -> Option<DecodedImage<'alloc>> {
        const MAX_PIXELS: usize = 4096 * 4096;
        const MAX_BYTES: usize = MAX_PIXELS * 4;
        let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
        decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().ok()?;
        let hdr = reader.info();
        let hdr_px = (hdr.width as usize).checked_mul(hdr.height as usize)?;
        if hdr_px > MAX_PIXELS {
            return None;
        }
        let out_len = reader.output_buffer_size()?;
        if out_len > MAX_BYTES {
            return None;
        }
        let mut buf = vec![0u8; out_len];
        let info = reader.next_frame(&mut buf).ok()?;
        let (w, h) = (info.width, info.height);
        let px = (w as usize).checked_mul(h as usize)?;
        if px > MAX_PIXELS {
            return None;
        }
        let need = |stride: usize| buf.get(..px.checked_mul(stride)?);
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => need(4)?.to_vec(),
            png::ColorType::Rgb => need(3)?
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => need(2)?
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[0], c[0], c[1]])
                .collect(),
            png::ColorType::Grayscale => need(1)?.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            png::ColorType::Indexed => return None,
        };
        let mut bytes = libghostty_vt::alloc::Bytes::new_with_alloc(alloc, rgba.len()).ok()?;
        bytes.copy_from_slice(&rgba);
        Some(DecodedImage {
            width: w,
            height: h,
            data: bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(cols: u16, rows: u16) -> GhosttyEngine {
        GhosttyEngine::new(GridSize {
            cols,
            rows,
            cell_w_px: 8,
            cell_h_px: 16,
        })
        .expect("engine")
    }

    fn grid(e: &mut GhosttyEngine) -> RenderGrid {
        let mut g = RenderGrid::default();
        assert!(e.refresh(&mut g), "first refresh paints");
        g
    }

    #[test]
    fn applications_can_disable_alternate_screen_wheel_keys() {
        let mut e = engine(20, 4);
        e.feed(b"\x1b[?1049h");
        assert!(e.alt_screen() && e.alt_scroll());
        e.feed(b"\x1b[?1007l");
        assert!(e.alt_screen() && !e.alt_scroll());
        e.feed(b"\x1b[?1007h");
        assert!(e.alt_scroll());
    }

    #[test]
    fn parses_text_and_reports_cursor() {
        let mut e = engine(20, 4);
        e.feed(b"hello\r\nworld");
        let g = grid(&mut e);
        assert_eq!(g.lines()[..2], ["hello".to_string(), "world".to_string()]);
        let c = g.cursor.expect("cursor visible");
        assert_eq!((c.x, c.y), (5, 1));
        let mut g2 = g.clone();
        assert!(!e.refresh(&mut g2), "clean frames are skipped");
    }

    #[test]
    fn light_terminal_keeps_ansi_text_readable_and_preserves_app_colors() {
        let mut e = engine(40, 3);
        let mut theme = EngineTheme {
            fg: Rgb(45, 42, 37),
            bg: Rgb(255, 247, 239),
            cursor: ANSI_PALETTE[1],
            ansi: ANSI_PALETTE,
            dark: false,
        };
        e.set_theme(&theme);
        e.feed(b"\x1b[1;36mA\x1b[0;96mB\x1b[0;96;40mC\x1b[0;96;7mD\x1b[0;38;2;52;226;226mE\x1b[0;34mF\x1b[0;2;96mG");
        let g = grid(&mut e);
        let c = &g.rows[0].cells;
        let Rgb(r, g, b) = c[0].fg.unwrap();
        let luma = crate::theme::tokens::luminance;
        let contrast = (luma(egui::Color32::from_rgb(255, 247, 239)) + 0.05)
            / (luma(egui::Color32::from_rgb(r, g, b)) + 0.05);
        assert!(contrast >= 5.4, "bold cyan too light on cream: {contrast}");
        assert_eq!(c[0].fg, c[1].fg);
        assert_eq!(c[2].fg, Some(ANSI_PALETTE[14]), "explicit background");
        assert_eq!(c[3].fg, Some(ANSI_PALETTE[14]), "reverse video");
        assert_eq!(c[4].fg, Some(ANSI_PALETTE[14]), "truecolor");
        assert_eq!(c[5].fg, Some(ANSI_PALETTE[4]), "already legible");
        assert!(c[6].flags & attr::FAINT != 0);

        // An OSC override belongs to the program running inside the terminal.
        e.feed(b"\x1b]4;14;rgb:cc/ff/ee\x07");
        assert_eq!(grid(&mut e).rows[0].cells[0].fg, Some(Rgb(204, 255, 238)));
        e.feed(b"\x1b]104;14\x07");
        theme.dark = true;
        theme.bg = Rgb(28, 24, 21);
        e.set_theme(&theme);
        assert_eq!(grid(&mut e).rows[0].cells[0].fg, Some(ANSI_PALETTE[14]));
    }

    #[test]
    fn extracts_ansi_256_and_truecolor_with_attributes() {
        let mut e = engine(40, 3);
        e.feed(b"\x1b[1;31mR\x1b[0m\x1b[38;5;208mO\x1b[0m\x1b[38;2;1;2;3;48;2;9;8;7mT\x1b[0m");
        e.feed(b"\x1b[3;4;9;7mX\x1b[0m\x1b[2mD\x1b[0m");
        let g = grid(&mut e);
        let row = &g.rows[0];
        let c = &row.cells;
        // Bold red is drawn in bright red (palette 9).
        assert_eq!(c[0].fg, Some(ANSI_PALETTE[9]));
        assert!(c[0].flags & attr::BOLD != 0);
        assert!(
            c[1].fg.is_some(),
            "256-colour index resolves through the palette"
        );
        assert_eq!(c[2].fg, Some(Rgb(1, 2, 3)));
        assert_eq!(c[2].bg, Some(Rgb(9, 8, 7)));
        let x = c[3].flags;
        assert!(x & attr::ITALIC != 0 && x & attr::UNDERLINE != 0);
        assert!(x & attr::STRIKETHROUGH != 0 && x & attr::INVERSE != 0);
        assert!(c[4].flags & attr::FAINT != 0);
        assert_eq!(row.cell_text(&c[2]), "T");
    }

    #[test]
    fn wide_cells_get_a_spacer() {
        let mut e = engine(10, 2);
        e.feed("日a".as_bytes());
        let g = grid(&mut e);
        let c = &g.rows[0].cells;
        assert!(c[0].flags & attr::WIDE != 0);
        assert!(c[1].flags & attr::SPACER != 0);
        assert_eq!(g.rows[0].plain(), "日a");
    }

    #[test]
    fn encodes_keys_legacy_and_kitty() {
        let mut e = engine(10, 2);
        let k = |key, mods, text: Option<&str>| KeyInput {
            key,
            mods,
            action: KeyAction::Press,
            text: text.map(str::to_string),
        };
        let none = egui::Modifiers::NONE;
        assert_eq!(e.encode_key(&k(egui::Key::Enter, none, None)), b"\r");
        assert_eq!(e.encode_key(&k(egui::Key::A, none, Some("a"))), b"a");
        assert_eq!(
            e.encode_key(&k(egui::Key::C, egui::Modifiers::CTRL, None)),
            [0x03]
        );
        assert_eq!(e.encode_key(&k(egui::Key::ArrowUp, none, None)), b"\x1b[A");
        assert_eq!(e.encode_key(&k(egui::Key::Backspace, none, None)), [0x7f]);
        // Application cursor mode (DECCKM) switches arrows to SS3.
        e.feed(b"\x1b[?1h");
        assert_eq!(e.encode_key(&k(egui::Key::ArrowUp, none, None)), b"\x1bOA");
        // Kitty keyboard protocol (disambiguate): Shift+Enter is reported.
        e.feed(b"\x1b[>1u");
        let shift_enter = e.encode_key(&k(egui::Key::Enter, egui::Modifiers::SHIFT, None));
        assert_eq!(shift_enter, b"\x1b[13;2u");
    }

    #[test]
    fn bracketed_paste_wraps_only_when_enabled() {
        let mut e = engine(10, 2);
        assert_eq!(e.encode_paste("a\nb"), b"a\rb");
        e.feed(b"\x1b[?2004h");
        assert_eq!(e.encode_paste("x"), b"\x1b[200~x\x1b[201~");
    }

    #[test]
    fn answers_queries_through_pty_replies() {
        let mut e = engine(10, 3);
        e.feed(b"ab\x1b[6n");
        assert_eq!(e.take_replies(), b"\x1b[1;3R");
        e.feed(b"\x1b[c");
        let da = e.take_replies();
        assert!(da.starts_with(b"\x1b[?"), "{da:?}");
    }

    #[test]
    fn redrawable_prompt_reflows_once_without_erasing_command_output() {
        let mut e = engine(36, 10);
        e.feed(b"before\r\n");
        let prompt = b"\x1b]133;A;redraw=1\x07project/long-path$ \x1b]133;B\x07echo ok";
        e.feed(prompt);
        let mut size = e.size();
        size.cols = 15;
        e.resize(size);
        e.feed(prompt);
        let lines = grid(&mut e).lines().join("");
        assert_eq!(lines, "beforeproject/long-path$ echo ok");
        e.feed(b"\r\n\x1b]133;C\x07working...");
        size.cols = 32;
        e.resize(size);
        assert_eq!(
            grid(&mut e).lines().join(""),
            "beforeproject/long-path$ echo okworking..."
        );
    }

    #[test]
    fn zle_redraw_preserves_previous_rows_when_input_wraps() {
        let mut e = engine(85, 20);
        e.feed(b"AA\r\nBB\r\nCC\r\nDD\r\n");
        let prompt = format!(
            "\x1b]133;A;redraw=1\x07{} % \x1b]133;B\x07echo HOLD_1234567890",
            "p".repeat(71)
        );
        e.feed(prompt.as_bytes());
        e.feed(b"\x1b[?2004h");
        for n in [56, 78, 56, 85, 56, 90, 110] {
            let size = GridSize {
                cols: n,
                ..e.size()
            };
            e.resize(size);
            // ZLE jumps up one line from the wrapped input and redraws.
            e.feed(b"\x1b[A\r\r\x1b[0m\x1b[27m\x1b[24m\x1b[J");
            e.feed(prompt.as_bytes());
            let lines = grid(&mut e).lines();
            assert_eq!(
                lines.join(""),
                format!("AABBCCDD{} % echo HOLD_1234567890", "p".repeat(71)),
                "resizing to {n} gave {lines:?}"
            );
        }
    }

    #[test]
    fn tracks_osc_133_osc_7_and_title() {
        let mut e = engine(20, 3);
        assert_eq!(e.shell_state(), ShellState::Unknown);
        e.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!(e.shell_state(), ShellState::Prompt);
        e.feed(b"\x1b]133;C\x07");
        assert_eq!(e.shell_state(), ShellState::Running);
        e.feed(b"\x1b]133;D;0\x07");
        assert_eq!(e.shell_state(), ShellState::Finished(Some(0)));
        assert_eq!(e.take_marks().len(), 4);
        e.feed(b"\x1b]7;file://localhost/tmp/work\x07\x1b]2;vim\x07");
        assert!(e.pwd().contains("/tmp/work"), "{}", e.pwd());
        assert_eq!(e.title(), "vim");
    }

    #[test]
    fn scrollback_scroll_and_clear() {
        let mut e = engine(10, 3);
        for i in 0..20 {
            e.feed(format!("line{i}\r\n").as_bytes());
        }
        let s = e.scroll_state();
        assert!(s.total > 3 && s.at_bottom(), "{s:?}");
        e.scroll(-5);
        assert!(!e.scroll_state().at_bottom());
        e.scroll_to_bottom();
        assert!(e.scroll_state().at_bottom());
        let lines = e.screen_lines();
        assert!(lines.iter().any(|l| l == "line0"), "{lines:?}");
        e.clear_scrollback();
        let mut g = RenderGrid::default();
        e.refresh(&mut g);
        assert_eq!(e.scroll_state().total, 3);
        assert!(!e.screen_lines().iter().any(|l| l == "line0"));
    }

    #[test]
    fn selection_round_trips_to_text() {
        let mut e = engine(20, 3);
        e.feed(b"hello brave world");
        let total = e.scroll_state().total as u32;
        let row = total - 3;
        e.select_range(ScreenPos { row, col: 0 }, ScreenPos { row, col: 4 });
        assert_eq!(e.selection_text().as_deref(), Some("hello"));
        e.select_word(ScreenPos { row, col: 7 }, ScreenPos { row, col: 7 });
        assert_eq!(e.selection_text().as_deref(), Some("brave"));
        let g = grid(&mut e);
        assert_eq!(g.rows[0].selection, Some((6, 10)));
        e.select_line(ScreenPos { row, col: 3 }, ScreenPos { row, col: 3 });
        assert_eq!(e.selection_text().as_deref(), Some("hello brave world"));
        e.clear_selection();
        assert_eq!(e.selection_text(), None);
    }

    #[test]
    fn kitty_rgb_image_is_placed() {
        let mut e = engine(20, 5);
        // 2×1 RGB image, direct transmission, display immediately.
        let payload = "/wAAAP8A"; // ff0000 00ff00 base64
        e.feed(format!("\x1b_Ga=T,f=24,s=2,v=1,i=7;{payload}\x1b\\").as_bytes());
        let mut out = Vec::new();
        e.kitty_placements(&RenderGrid::default(), &mut |_, _, _| true, &mut out);
        assert_eq!(out.len(), 1, "{out:?}");
        let p = &out[0];
        assert_eq!((p.image_id, p.width, p.height), (7, 2, 1));
        assert_eq!(
            p.rgba.as_deref(),
            Some(&[255, 0, 0, 255, 0, 255, 0, 255][..])
        );
    }
    mod graphics_tests;
}
