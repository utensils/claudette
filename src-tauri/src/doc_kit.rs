//! The documents' block kit (`blocks.js`, rich blocks D3/D12): the shared
//! block components built as custom elements by `bun run build:kit`.
//!
//! - Release builds embed the file; `build.rs` refuses to build without it
//!   and emits `cfg(kit_embedded)`.
//! - Debug builds read `src/ui/dist-kit/blocks.js` at request time, so no
//!   Rust build ever needs the frontend built, and a rebuilt kit shows on the
//!   next document load. A missing file is a 404 and a warning naming the
//!   command to run.

use std::borrow::Cow;

#[cfg(kit_embedded)]
const EMBEDDED: &str = include_str!(concat!(env!("OUT_DIR"), "/blocks.js"));

/// The kit's JavaScript, or `None` when it is not built (debug only).
#[cfg(kit_embedded)]
pub fn kit_js() -> Option<Cow<'static, str>> {
    Some(Cow::Borrowed(EMBEDDED))
}

/// The kit's JavaScript, or `None` when it is not built (debug only).
#[cfg(not(kit_embedded))]
pub fn kit_js() -> Option<Cow<'static, str>> {
    const DEV_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/ui/dist-kit/blocks.js");
    match std::fs::read_to_string(DEV_PATH) {
        Ok(kit) if !kit.trim().is_empty() => Some(Cow::Owned(kit)),
        _ => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                tracing::warn!(
                    target: "claudette::documents",
                    path = DEV_PATH,
                    "the documents block kit is not built; run `cd src/ui && bun run build:kit`"
                );
            });
            None
        }
    }
}
