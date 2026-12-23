//! The block host: what a drawn block may read and where its
//! actions go. The transcript installs one around its rows; anywhere else
//! there is none and fences stay plain code.
//!
//! Actions are queued as [`BlockIntent`]s in context memory and drained by
//! the app once per frame, so a block never needs `&mut AppState`.

use std::path::PathBuf;

use egui::{Context, Id, Ui};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockHost {
    /// `app_settings.rich_blocks_enabled` (only the literal "false" disables).
    pub enabled: bool,
    /// The message is still streaming: no repair, and a body that doesn't
    /// validate yet is a skeleton rather than an error.
    pub streaming: bool,
    pub workspace_id: Option<String>,
    /// Files and code excerpts are read from here only.
    pub worktree: Option<PathBuf>,
    /// Immutable snapshot shared with the Files tab and the file finder.
    pub files: Option<std::sync::Arc<crate::file_links::Index>>,
    pub source: Option<String>,
    /// Where Choose puts its reply; `None` draws no Choose buttons.
    pub chat_session_id: Option<String>,
    /// The block sits in this document id and version.
    pub document: Option<(String, u32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockIntent {
    /// Choose in a choice block: becomes a composer choice pill.
    Choose {
        chat_session_id: String,
        document: Option<(String, u32)>,
        option_id: String,
        option_name: String,
        caption: String,
    },
    ExternalFile(crate::file_links::ExternalFile),
    FileLink {
        workspace_id: String,
        target: crate::file_links::Target,
        edited: bool,
    },
    /// Open in editor (code block footer).
    OpenFile {
        workspace_id: String,
        path: String,
        line: usize,
    },
    /// "Accept in reply" under a decision: the app writes a reply into the
    /// composer.
    AcceptDecision {
        chat_session_id: String,
        document: Option<(String, u32)>,
        decided: String,
    },
}

fn hosts_id() -> Id {
    Id::unique("claudette-rich-block-hosts")
}

fn intents_id() -> Id {
    Id::unique("claudette-rich-block-intents")
}

/// Install `host` for drawing inside `f` (stack-like; the previous host is
/// back afterwards).
pub fn with_host<R>(ctx: &Context, host: BlockHost, f: impl FnOnce() -> R) -> R {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<BlockHost>>(hosts_id())
            .push(host)
    });
    let out = f();
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<BlockHost>>(hosts_id())
            .pop()
    });
    out
}

pub fn current_host(ctx: &Context) -> Option<BlockHost> {
    ctx.data(|d| {
        d.get_temp::<Vec<BlockHost>>(hosts_id())
            .and_then(|v| v.last().cloned())
    })
}

/// Queue an intent. Only an interactive (visible, enabled) `Ui` can: the
/// transcript's measuring pass draws rows invisibly and must not act.
pub fn push_intent(ui: &Ui, intent: BlockIntent) {
    if !ui.is_visible() || !ui.is_enabled() {
        return;
    }
    ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<BlockIntent>>(intents_id())
            .push(intent)
    });
}

/// Everything queued since the last call.
pub fn take_intents(ctx: &Context) -> Vec<BlockIntent> {
    ctx.data_mut(|d| d.remove_temp::<Vec<BlockIntent>>(intents_id()))
        .unwrap_or_default()
}
