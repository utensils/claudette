# epaint, patched

epaint 0.38.1 as published on crates.io (MIT OR Apache-2.0), used through
`[patch.crates-io]` in the root `Cargo.toml`. The benchmarks, dev-dependencies
and lint tables are left out.

Three changes, each marked "Claudette" in the code.

Right-to-left runs (`src/text/text_layout.rs`):

- egui relies on one glyph per character. After every Arabic or Hebrew run
  epaint added about as many empty glyphs again, so the caret, selection, copying
  and editing were off for the rest of the text.
- A run never mixes right-to-left text with anything else, also when one font
  has both, so words stay in reading order and lines break where they should.

`src-egui/src/ui/bidi.rs` then puts the words of a line in order. Its tests
(`bidi_tests.rs`) cover both parts.

Emoji (`src/text/family.rs`): a face named `emoji:…` draws emoji even when a text
font before it in the chain has the character (`theme/script_fonts.rs` adds it on
Linux). epaint otherwise takes the first face, which can be a black and white one.

Speed, without a difference in the text:

- Shaping is what laying out new text takes longest for. The shaper's plan is
  kept for every face, script, language and direction, and the glyphs of the
  last few thousand short runs are kept too (`src/text/shape_cache.rs`).
- `FontsView::layout_keyed` (`src/text/fonts.rs`, `galley_cache.rs`) returns last
  frame's galley for a key, so the caller need not build the `LayoutJob` again.
- `FontsView::atlas_generation` (`src/text/fonts.rs`) exposes a monotonic token
  bumped on font, DPI (`TextOptions`), or glyph-atlas resets so external
  `Arc<Galley>` caches (such as the code editor) never keep stale UVs.
- Meshes start with room for all the shapes that go into them (`mesh_for_run` in
  `src/tessellator.rs`).
- `vello_cpu` keeps only `u8_pipeline` (`Cargo.toml`), dropping the unused
  `f32_pipeline`.

`src-egui/src/repaint/shape_cache_tests.rs` covers the first two.

To update: copy the new release over, apply the changes again (search for
"Claudette"), and drop this directory once egui handles this itself.
