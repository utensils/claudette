# eframe, patched

eframe 0.38.1 as published on crates.io (MIT OR Apache-2.0), used through
`[patch.crates-io]` in the root `Cargo.toml`. The web backend, dev-dependencies
and lint tables are left out.

The changes are marked "Claudette" in the code. With the `glow` renderer an app can
paint and present the root window itself (`App::paints_glow`, `paint_glow`,
`present_glow` in `src/epi.rs`, called from `src/native/glow_integration.rs`).
`src-egui/src/repaint/` uses it to redraw only what changed. eframe otherwise
clears, tessellates, uploads and swaps the whole window every frame. The app is
also told when the window system needs a frame even though nothing changed.

With the `wgpu` renderer an app can leave out a frame that looks like the one on
screen (`App::leaves_wgpu_frame`, called from `src/native/wgpu_integration.rs`).
eframe keeps presenting when it has to: after a resize, for a screenshot, or when
the window system asks for a redraw (`REDRAW_BY_SYSTEM` in `src/native/run.rs`),
and until a frame got there after one that did not (`missed`).

On Wayland a key press, a click or a finished IME text is painted when it comes,
not at the next `RedrawRequested` (`shows_at_once` in `src/native/run.rs`), at
most twice in between, for a button that goes down and up. Several frames within
one refresh are fine for `repaint/`: it goes by the age of each buffer it gets.

After a frame that was not shown, nothing holds the next one back until the
display is ready. The app then says when it may start (`hold_next_frame`), and
the event loop waits for that, or for a click or key.

A second native window would stay blank while the CPU paints the root window:
eframe paints it with OpenGL, but the textures go only to the CPU (`paint` in
`src-egui/src/repaint/paint.rs`). The app opens none; fix that before it does.

`AppTitleIconSetter` (`src/native/epi_integration.rs`, `src/native/app_icon.rs`,
`src/icon_data.rs`, `Cargo.toml`) no longer falls back to egui's bundled
`data/icon.png` when `viewport.icon` is `None`, and gates `image` to Windows so
macOS does not pull `image` + `moxcms` into the binary or overwrite the `.app`
bundle's `icon.icns`.

To update: copy the new release over and apply the change again (search for
"Claudette").
