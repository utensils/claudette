//! The message transcript: user
//! blocks, markdown assistant prose, thinking, tool chips, system pills, the
//! live streaming turn, and a "Scroll to bottom" pill.
//!
//! Virtualized: every row's height is measured once per wrap width and
//! cached (`layout`), and a frame lays out and paints only the rows that
//! intersect the viewport, placed from prefix sums of those heights. The
//! view sticks to the bottom while at the end, keeps the row at the top in
//! place when older messages are prepended, and fetches the previous page
//! when scrolled near the top.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use claudette::model::{ChatMessage, ChatRole};
use egui::emath::GuiRounding as _;
use egui::{
    Align2, Frame, Id, Margin, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
    pos2, vec2,
};

use crate::chat_state::tasks::has_task_activity;
use crate::state::{Action, AppState, LiveSegment, LiveTurn, Transcript};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::blocks::{self, BlockHost};
use crate::ui::icons;
use crate::ui::markdown::{self, Block};
use crate::ui::primitives::{Button, loading_label, radius, text_font};
use crate::ui::scroll_now;
use crate::views::Cx;

use super::interactions::Pending;
use super::tool_groups::{self, ToolDisplayMode};

mod agents;
mod banner;
mod calls;
mod compaction;
mod conclusion;
pub(super) mod failure;
mod find;
mod find_bar;
mod footer;
pub(super) use footer::elapsed;
pub(super) mod gallery;
pub(super) mod hold;
mod invocation;
mod layout;
mod measure;
mod progress;
mod prompt;
mod setup;
pub(crate) mod sign_in;
mod typing;
mod working;

use layout::{Caches, Layout, Row, RowKind};
use measure::{measure_pending, measure_row};

/// Transcript padding: 20px 28px, plus 8px clear of the overlay scrollbar.
const PAD_LEFT: f32 = 28.0;
const PAD_RIGHT: f32 = 28.0 + 8.0;
const PAD_Y: f32 = 20.0;
/// Rows laid out beyond the viewport edges (absorbs in-frame height changes).
const OVERSCAN: f32 = 120.0;
/// Fetch the previous page when the viewport top is this close to the top
const LOAD_OLDER_WITHIN: f32 = 200.0;
/// The same once the user scrolls up: a fast flick covers this in about the
/// time a page takes to load, so it does not stop at the top.
const LOAD_OLDER_AHEAD: f32 = 2400.0;
/// Taller than any row; rows are laid out in a rect this high.
const ROW_MAX_H: f32 = 1.0e7;
const TAIL_KEY: u64 = 0x7a11;
const PROMPTS_KEY: u64 = 0x7a12;

fn caches(ctx: &egui::Context) -> Arc<Mutex<Caches>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Caches>>>(Id::unique("transcript-layout-caches"))
            .clone()
    })
}

fn hash_of(v: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// Cheap signature of everything that decides the row list and row keys.
fn shape(tr: &Transcript) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tr.messages.len().hash(&mut h);
    tr.local.last().map(|note| &note.id).hash(&mut h);
    tr.messages.first().map(|m| &m.id).hash(&mut h);
    tr.messages.last().map(|m| &m.id).hash(&mut h);
    tr.messages
        .iter()
        .map(|m| m.content.len() + m.thinking.as_ref().map_or(0, String::len))
        .sum::<usize>()
        .hash(&mut h);
    tr.gallery.revision().hash(&mut h);
    tr.history.revision().hash(&mut h);
    tr.turns.len().hash(&mut h);
    tr.turns
        .iter()
        .map(|t| t.activities.len())
        .sum::<usize>()
        .hash(&mut h);
    (tr.has_more, tr.loading, tr.loaded).hash(&mut h);
    h.finish()
}

fn build_rows(
    tr: &Transcript,
    mode: ToolDisplayMode,
    show_thinking: bool,
    show_conclusions: bool,
) -> Vec<Row> {
    let mut rows = Vec::with_capacity(tr.messages.len() + 2);
    let has_header = (tr.has_more && !tr.messages.is_empty()) || (!tr.loaded && tr.loading);
    if has_header {
        rows.push(Row {
            key: hash_of(("header", tr.has_more, tr.loading, tr.loaded)),
            kind: RowKind::Header,
        });
    }
    // Local replies survive reloading persisted rows, without changing
    // checkpoint boundaries, pagination, or which reply owns the footer.
    let mut notes = HashMap::<Option<&str>, Vec<Row>>::new();
    for (i, note) in tr.local.iter().enumerate() {
        notes.entry(note.after.as_deref()).or_default().push(Row {
            key: hash_of(("local", &note.id)),
            kind: RowKind::Local(i),
        });
    }
    if let Some(first) = notes.remove(&None) {
        rows.extend(first);
    }
    // Last turn wins when two anchor on one message (as the HashMap did).
    let anchors: HashMap<&str, usize> = tr
        .turns
        .iter()
        .enumerate()
        .filter(|(_, turn)| !turn.activities.is_empty())
        .map(|(i, turn)| (turn.message_id.as_str(), i))
        .collect();
    let placed = calls::place(&tr.messages, &tr.turns);
    for (i, m) in tr.messages.iter().enumerate() {
        let around = placed.get(&i).copied().unwrap_or_default();
        let near = [around.before, around.after].map(|c| Some(c?.signature(&tr.turns)));
        let tools = anchors.get(m.id.as_str()).copied();
        let tool_sig = tools.map(|j| {
            let acts = &tr.turns[j].activities;
            (
                acts.len(),
                acts.iter()
                    .map(|a| a.input_json.len() + a.result_text.len())
                    .sum::<usize>(),
            )
        });
        let key = hash_of((
            "msg",
            &m.id,
            tr.gallery.at(&m.id).len(),
            show_conclusions
                .then(|| {
                    let cards = tr.gallery.conclusions_at(&m.id);
                    cards.last().map(|c| (cards.len(), &c.id))
                })
                .flatten(),
            m.content.len(),
            m.thinking.as_ref().map(|th| (th.len(), show_thinking)),
            format!("{:?}", m.role),
            i == 0,
            footer::ends_turn(&tr.messages, i),
            tool_sig.map(|sig| (sig, mode)),
            (near != [None; 2]).then_some((near, mode)),
        ));
        rows.push(Row {
            key,
            kind: RowKind::Message {
                msg: i,
                tools,
                around,
            },
        });
        if !notes.is_empty()
            && let Some(group) = notes.remove(&Some(m.id.as_str()))
        {
            rows.extend(group);
        }
    }
    rows.push(Row {
        key: TAIL_KEY,
        kind: RowKind::Tail,
    });
    rows
}

/// What a row needs besides the `Ui`.
struct RowCx<'a> {
    archived: bool,
    intent: std::cell::Cell<Option<footer::Intent>>,
    t: &'a ThemeTokens,
    cs: &'a str,
    transcript: &'a Transcript,
    db_path: &'a std::path::Path,
    setup: Option<&'a crate::setup_state::Banner>,
    invocation: Option<&'a str>,
    live: Option<&'a LiveTurn>,
    /// Edited by the cards and written back after the scroll area.
    pending: std::cell::RefCell<Pending>,
    failure: Option<&'a String>,
    /// The workspace's worktree is being recreated.
    restoring: bool,
    net: &'a crate::views::settings::sections::agents::NetUi,
    agents: &'a crate::chat_state::AgentUi,
    docs: &'a crate::documents_state::DocsUi,
    proposals: &'a super::proposal_card::Proposals,
    mode: ToolDisplayMode,
    /// An older page of messages is on its way.
    paging: bool,
    /// The running task count after each turn.
    progress: Arc<[Option<crate::chat_state::tasks::Progress>]>,
    show_thinking: bool,
    show_conclusions: bool,
    /// Tool rows open to their input and output.
    extended_tools: bool,
}

/// Round a screen coordinate to the physical pixel grid.
fn snap(v: f32, pixels_per_point: f32) -> f32 {
    (v * pixels_per_point).round() / pixels_per_point
}

fn row_id(cs: &str, key: u64) -> Id {
    Id::unique(("transcript-row", cs, key))
}

/// Parsed markdown for assistant and multiline system rows, cached per row key.
fn row_blocks(lay: &mut Layout, rc: &RowCx, row: Row) -> Option<Arc<Vec<Block>>> {
    let text = match row.kind {
        RowKind::Message { msg, .. } => {
            let m = rc.transcript.messages.get(msg)?;
            if m.role != ChatRole::Assistant
                && !(m.role == ChatRole::System && system_block(&m.content))
            {
                return None;
            }
            &m.content
        }
        RowKind::Local(i) => {
            let text = &rc.transcript.local.get(i)?.text;
            if !system_block(text) {
                return None;
            }
            text
        }
        _ => return None,
    };
    Some(
        lay.blocks
            .entry(row.key)
            .or_insert_with(|| Arc::new(markdown::parse_blocks(text)))
            .clone(),
    )
}

/// Lay out (and, unless the `Ui` is invisible, paint) one row.
fn draw_row(
    ui: &mut Ui,
    rc: &RowCx,
    row: Row,
    blocks: Option<&[Block]>,
    load_older: &mut Option<String>,
) {
    let t = rc.t;
    let tr = rc.transcript;
    ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
    match row.kind {
        RowKind::Invocation => {
            if let Some(raw) = rc.invocation {
                invocation::show(ui, t, rc.cs, raw);
            }
        }
        RowKind::Setup => {
            if let Some(banner) = rc.setup {
                setup::show(ui, t, rc.cs, banner);
            }
        }
        RowKind::Header => {
            if rc.paging {
                ui.vertical_centered(|ui| {
                    let line = crate::i18n::t("chat", "loading_older_messages");
                    crate::ui::primitives::label(
                        ui,
                        crate::ui::primitives::text(
                            line,
                            crate::theme::fonts::Type::Body,
                            t.c.text_muted,
                        ),
                    );
                });
                ui.add_space(12.0);
            } else if tr.has_more
                && let Some(first) = tr.messages.first()
            {
                ui.vertical_centered(|ui| {
                    if Button::ghost("Load earlier messages")
                        .small()
                        .show(ui, t)
                        .clicked()
                    {
                        *load_older = Some(first.id.clone());
                    }
                });
                ui.add_space(12.0);
            }
            if !tr.loaded && tr.loading {
                ui.add_space(8.0);
                loading_label(ui, t, "Loading messages", std::time::Instant::now());
            }
        }
        RowKind::Local(i) => {
            if let Some(note) = tr.local.get(i) {
                system_note(ui, t, &note.id, &note.text, blocks);
            }
        }
        RowKind::Message { msg, tools, around } => {
            let Some(m) = tr.messages.get(msg) else {
                return;
            };
            let first = msg == 0;
            calls::show(ui, rc, around.before);
            message(ui, rc, m, first, blocks);
            calls::show(ui, rc, around.after);
            if rc.show_conclusions {
                for card in tr.gallery.conclusions_at(&m.id) {
                    ui.push_id(&card.id, |ui| conclusion::show(ui, t, card));
                }
            }
            // Under a turn that ends in a reply, only if it changed the list.
            let touched = |j: usize| {
                let calls = tr.turns.get(j).map_or(&[][..], |t| &t.activities);
                around.after.is_some()
                    || has_task_activity(calls.iter().map(|a| a.tool_name.as_str()))
            };
            if let Some(p) = tools
                .filter(|j| touched(*j))
                .and_then(|j| *rc.progress.get(j)?)
            {
                progress::bar(ui, t, p);
            }
            if let Some(turn) = tools.and_then(|j| tr.turns.get(j)) {
                super::edit_card::show(ui, t, &m.id, &turn.activities);
            }
            let proposals = rc.proposals.lists.get(rc.cs);
            super::proposal_card::show_at(ui, t, proposals, &tr.messages, Some(&m.id));
            if footer::ends_turn(&tr.messages, msg)
                && (msg + 1 < tr.messages.len() || rc.live.is_none())
            {
                footer::show(ui, rc, msg);
            }
        }
        RowKind::Tail => {
            if let Some(live) = rc.live {
                live_turn(ui, rc, live);
            }
            if let Some(err) = rc.failure
                && rc.live.is_none()
                && !sign_in::tail(ui, rc, err)
            {
                failure::show(ui, rc, err);
            }
            sign_in::panel(ui, rc);
            let proposals = rc.proposals.lists.get(rc.cs);
            super::proposal_card::show_at(ui, rc.t, proposals, &rc.transcript.messages, None);
        }
        RowKind::Prompts => rc.pending.borrow_mut().show(ui, t, rc.cs),
    }
}

/// The rich block host for a session's rows: `rich_blocks_enabled` (only
/// the literal "false" turns it off), the workspace's worktree for files
/// and code excerpts, and the session as the Choose target.
pub(super) fn block_host(s: &AppState, workspace_id: &str, cs: &str) -> BlockHost {
    BlockHost {
        enabled: s
            .settings
            .get("rich_blocks_enabled")
            .is_none_or(|v| v != "false"),
        streaming: false,
        workspace_id: Some(workspace_id.to_string()),
        files: s
            .file_lists
            .get(workspace_id)
            .and_then(|l| l.files.as_ref()?.as_ref().ok())
            .cloned(),
        source: None,
        worktree: s
            .workspace(workspace_id)
            .and_then(|w| w.worktree_path.as_deref())
            .map(std::path::PathBuf::from),
        chat_session_id: (!s.is_archived(workspace_id)).then(|| cs.to_string()),
        document: None,
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, workspace_id: &str, cs: &str) {
    let t = cx.t;
    if let Some(find) = s.agents.find.get_mut(workspace_id).filter(|f| f.open) {
        find_bar::show(ui, t, find, workspace_id, cs);
    }
    let jump_id = Id::unique(("jump-bottom", cs));
    let jump = ui
        .data_mut(|d| d.remove_temp::<bool>(jump_id))
        .unwrap_or(false);

    let empty = crate::state::Transcript::default();
    let st: &AppState = s;
    super::proposal_card::ensure(ui, &st.factory.chat, cs);
    let transcript = st.transcripts.get(cs).unwrap_or(&empty);
    let mut rc = RowCx {
        archived: st.is_archived(workspace_id),
        intent: std::cell::Cell::new(None),
        t,
        db_path: cx.db_path,
        cs,
        transcript,
        setup: st.setup.banners.get(cs),
        invocation: st
            .sessions
            .get(workspace_id)
            .and_then(|rows| rows.iter().find(|r| r.id == cs))
            .and_then(|row| row.cli_invocation.as_deref())
            .filter(|s| !s.trim().is_empty()),
        live: st.live.get(cs),
        pending: Pending::collect(st, cs).into(),
        failure: st.failed_turns.get(cs),
        restoring: st.ws_ops.in_flight(workspace_id),
        net: &st.settings_ui.agents.net,
        agents: &st.agents,
        progress: Arc::default(),
        docs: &st.documents,
        proposals: &st.factory.chat,
        show_thinking: super::composer::show_thinking(st, cs),
        show_conclusions: st
            .settings
            .get(claudette::agent_mcp::CLAUDETTE_MCP_SETTING)
            .is_some_and(|v| v == "true"),
        paging: false,
        mode: ToolDisplayMode::from_settings(&st.settings),
        extended_tools: super::tool_chip::extended(&st.settings),
    };
    // The idle state fills the message viewport. Keep it outside the
    // virtual rows so its position follows window and composer resizes.
    if transcript.loaded
        && transcript.messages.is_empty()
        && transcript.local.is_empty()
        && rc.setup.is_none()
        && rc.invocation.is_none()
        && rc.live.is_none()
        && rc.failure.is_none()
        && rc.pending.borrow().is_empty()
    {
        let archived = rc.archived;
        if let Some(find) = s.agents.find.get_mut(workspace_id) {
            find.update_total(0, false);
        }
        if archived {
            super::empty_state(ui, t, crate::i18n::t("common", "dashboard_no_messages"));
        } else if let Some(hint) = s.environment.hint(workspace_id) {
            empty_preparing(ui, t, &hint);
        } else {
            empty_chat(ui, t);
        }
        return;
    }
    let host = block_host(st, workspace_id, cs);
    let mut load_older: Option<String> = None;

    // Row geometry, identical for the measuring pass and the scroll area.
    let margin = ui.spacing().scroll.content_margin;
    let x = ui.max_rect().left() + margin.leftf() + PAD_LEFT;
    let width = (ui.available_width() - margin.sum().x - PAD_LEFT - PAD_RIGHT).max(40.0);
    let rows_origin = margin.topf() + PAD_Y;

    let ctx = ui.ctx().clone();
    let caches = caches(ui.ctx());
    let mut caches = caches.lock().unwrap_or_else(|e| e.into_inner());
    let lay = caches.touch(cs);
    let restale = lay.set_measure(width, ui.ctx().pixels_per_point());
    lay.resizing = restale;
    let shape = hash_of((
        shape(transcript),
        rc.archived,
        rc.mode,
        rc.show_thinking,
        rc.show_conclusions,
        rc.extended_tools,
        rc.setup.map(|b| (b.status, &b.after_message)),
        rc.invocation,
        rc.pending.borrow().is_empty(),
    ));
    if lay.shape != Some(shape) {
        let mut rows = build_rows(transcript, rc.mode, rc.show_thinking, rc.show_conclusions);
        if let Some(banner) = rc.setup {
            setup::insert(&mut rows, transcript, banner);
        }
        if let Some(line) = rc.invocation {
            rows.insert(
                0,
                Row {
                    key: hash_of(("invocation", line)),
                    kind: RowKind::Invocation,
                },
            );
        }
        if !rc.pending.borrow().is_empty() {
            rows.push(Row {
                key: PROMPTS_KEY,
                kind: RowKind::Prompts,
            });
        }
        lay.progress = crate::chat_state::tasks::progress_by_turn(&transcript.turns).into();
        progress::key_rows(&mut rows, &lay.progress);
        lay.set_rows(shape, rows);
        measure::guess_heights(lay, &rc, width);
    }
    rc.progress = lay.progress.clone();
    if lay.older_requested.as_deref() != transcript.messages.first().map(|m| m.id.as_str())
        || !transcript.has_more
    {
        lay.older_requested = None;
    }
    rc.paging = lay.older_requested.is_some();

    let search = st.agents.find.get(workspace_id);
    find::begin(lay, search);
    // Rows last frame's viewport would draw: measured by drawing them.
    let view_h = ui.available_height();
    let predicted = lay.anchored_top().map_or(0..0, |top| {
        lay.visible(top - OVERSCAN, top + view_h + OVERSCAN)
    });
    let (left, found) = blocks::with_host(&ctx, host.clone(), || {
        let left = measure_pending(ui, lay, &rc, x, width, view_h, predicted);
        let found = find::prepare(ui, lay, &rc, x, width, search);
        (left, found)
    });
    lay.rebuild_tops();
    if left || restale {
        ui.ctx().request_repaint();
    }

    let mut placed = false;
    let mut area = ScrollArea::vertical()
        .id_salt(("transcript", cs))
        .min_scrolled_height(1.)
        .auto_shrink([false, false])
        .stick_to_bottom(true);
    // Keep the row at the viewport top in place when rows above it changed
    // height or older messages were prepended (stick-to-bottom owns the
    // view when it was at the end).
    let mut kept = lay.last_top;
    if let Some(after) = lay.moved_to() {
        area = area.vertical_scroll_offset(rows_origin + after);
        placed = true;
        kept = Some(after);
    }
    // A live turn follows its output, unless it is waiting on a card.
    let follows = rc.live.is_some() && rc.pending.borrow().is_empty();
    if !follows && hold::held(ui) {
        area = area
            .vertical_scroll_offset(lay.offset)
            .stick_to_bottom(false);
        placed = true;
    }
    if banner::take_reveal(ui, cs) {
        area = area.vertical_scroll_offset(0.).stick_to_bottom(false);
        placed = true;
    }
    if let Some((tool, offset)) = super::workflow::take_reveal(ui, cs)
        && let Some(i) = lay.rows.iter().position(|row| match row.kind {
            RowKind::Message { around, .. } => [around.before, around.after]
                .into_iter()
                .flatten()
                .any(|c| c.has(&transcript.turns, &tool)),
            RowKind::Tail => rc.live.is_some_and(|l| {
                l.segments
                    .iter()
                    .any(|s| matches!(s,LiveSegment::Tool(t) if t.id==tool))
            }),
            _ => false,
        })
    {
        area = area
            .vertical_scroll_offset((rows_origin + lay.tops[i] + offset - 6.).max(0.))
            .stick_to_bottom(false);
        placed = true;
    }
    if let Some(offset) = found.scroll_to {
        area = area.vertical_scroll_offset(offset).stick_to_bottom(false);
        placed = true;
    }
    // Offsets reach row placement before ScrollArea clamps them. A
    // sentinel like f32::MAX overflows when snapped to a Retina pixel.
    let bottom = (lay.total() + 2. * PAD_Y + margin.sum().y - view_h)
        .max(0.)
        .round_ui();
    // At the end, rows measured above it move the end itself: go along in
    // this frame rather than catch up in the next.
    let moved = lay.at_end() && !placed && bottom != lay.end;
    if jump || moved {
        // The first bit of a scroll up may not have left the end yet.
        let short = Some(lay.end - lay.offset).filter(|s| !jump && *s > 0.5);
        area = area.vertical_scroll_offset((bottom - short.unwrap_or(0.)).max(0.));
        placed = true;
    }
    lay.end = bottom;
    // egui spreads a turn of the wheel over many frames.
    let (turned, glides) = ui.input(|i| {
        let wheel = |e: &egui::Event| matches!(e, egui::Event::MouseWheel { .. });
        (i.events.iter().any(wheel), i.smooth_scroll_delta.y != 0.)
    });
    lay.landed = !turned && (jump || (lay.landed && (glides || ui.ctx().current_pass_index() > 0)));
    if lay.landed && ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
        ui.input_mut(|i| i.smooth_scroll_delta.y = 0.);
    }
    let wheel = Id::unique(("transcript-wheel", cs));
    let mut ahead = None;
    if let Some(back) = scroll_now::back(ui, wheel) {
        area = area.vertical_scroll_offset(back).stick_to_bottom(false);
    } else if !placed
        && !lay.stretched
        && let Some((to, step)) = scroll_now::ahead(
            ui,
            wheel,
            ui.available_rect_before_wrap(),
            lay.offset,
            bottom,
        )
    {
        area = area.vertical_scroll_offset(to).stick_to_bottom(false);
        ahead = Some(step);
    }
    // Debug-driver scrolls (`bench_scroll`, `scroll_transcript`); a no-op
    // unless the opt-in automation server is running. Like a user scroll,
    // they leave stick-to-bottom (which would snap the offset back).
    if let Some(y) = crate::debug_server::take_scroll_request(ui.ctx(), cs) {
        area = area
            .vertical_scroll_offset(y.clamp(0., bottom))
            .stick_to_bottom(false);
        placed = true;
    }
    // A placed offset can lie past last frame's end when rows were added
    // above; rubber-banding would treat that as overscroll and spring it
    // back against the old bounds. Bounds from this frame's content apply
    // once the area ends, so skip the spring for this frame.
    let kinetic = ui.spacing().scroll.kinetic;
    if placed {
        ui.spacing_mut().scroll.kinetic.rubber_band = false;
    }
    let ppp = ui.ctx().pixels_per_point();
    let mut drawn = 0.;
    let view_top = ui.available_rect_before_wrap().top();
    let draw_rows = |ui: &mut Ui, viewport: Rect| {
        drawn = viewport.min.y;
        let corner = ui.max_rect().min;
        let mut origin = corner;
        // egui rounds the content's origin to a pixel, on top of the row's
        // own: go from the view, which does not move.
        origin.y = view_top + margin.topf() - viewport.min.y;
        let top = viewport.min.y - rows_origin;
        let bottom = viewport.max.y - rows_origin;
        let range = lay.visible(top - OVERSCAN, bottom + OVERSCAN);
        let mut y = lay.tops.get(range.start).copied().unwrap_or(0.0);
        let mut changed = false;
        let mut i = range.start;
        while i < lay.rows.len() {
            if i >= range.end && y >= bottom + OVERSCAN {
                // The prompts stay drawn while scrolled away, so a field
                // being typed in keeps its focus.
                let last = lay.rows.len() - 1;
                if lay.rows[last].kind != RowKind::Prompts {
                    break;
                }
                (i, y) = (last, lay.tops[last]);
            }
            let row = lay.rows[i];
            let blocks = row_blocks(lay, &rc, row);
            // Rows start on a physical pixel, so their pixel-rounded height
            // barely moves with the sub-pixel scroll offset (`record`
            // absorbs what is left).
            // A half pixel always goes the same way: offsets are good to a
            // 64th of a point.
            let top = snap(origin.y + PAD_Y + y + 1. / 64., ppp);
            let rect = Rect::from_min_size(pos2(x, top), vec2(width, ROW_MAX_H));
            let mut child = ui.new_child(
                UiBuilder::new()
                    .scope_id(row_id(cs, row.key))
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            let (_, hits) = lay.find.draw(row, rc.t, || {
                draw_row(
                    &mut child,
                    &rc,
                    row,
                    blocks.as_deref().map(Vec::as_slice),
                    &mut load_older,
                )
            });
            lay.find.record(row, hits);
            let h = child.min_rect().height().round_ui();
            changed |= lay.record(row.key, h);
            // What `tops` counts: summing `h` itself would depend on which
            // row is the first one drawn.
            y += lay.row_height(row.key) + lay.gap(i);
            i += 1;
        }
        if changed {
            lay.rebuild_tops();
            // Positions after this row (and stick-to-bottom) settle next frame.
            ui.ctx().request_repaint();
            if lay.last_top.is_none() {
                ui.ctx().request_discard("a chat opens where it stays");
            }
        }
        let content = vec2(ui.available_width(), PAD_Y * 2.0 + lay.total());
        ui.allocate_rect(Rect::from_min_size(corner, content), Sense::hover());
        scroll_now::drawn(ui, ahead);
    };
    let out = blocks::with_host(&ctx, host, || area.show_viewport(ui, draw_rows));
    ui.spacing_mut().scroll.kinetic = kinetic;

    // "Scroll to bottom" pill when scrolled up.
    let content_h = out.content_size.y;
    let view_h = out.inner_rect.height();
    let max_offset = (content_h - view_h).max(0.0);
    let mut offset = out.state.clamped_offset().y;
    if !follows && hold::held(ui) {
        // A row that opened in this very frame already moved the end.
        offset = drawn.clamp(0., max_offset);
    }
    lay.at_bottom = offset >= max_offset - 1.0;
    if jump && !lay.at_bottom {
        // The reply has grown since it was last drawn. Now its height is
        // known: go to the end it has.
        lay.at_bottom = true;
        ui.ctx().request_discard("a jump lands at the end");
    }
    lay.offset = offset;
    lay.stretched = out.state.unclamped_offset().y != out.state.clamped_offset().y;
    lay.last_top = Some(offset - rows_origin);
    lay.anchor = lay.reanchor(offset - rows_origin, kept);
    // Older page: the button, or the viewport reaching the top.
    if load_older.is_none()
        && lay.older_requested.is_none()
        && transcript.has_more
        && transcript.loaded
        && (offset < LOAD_OLDER_WITHIN || (!lay.at_bottom && offset < LOAD_OLDER_AHEAD))
        && let Some(first) = transcript.messages.first()
    {
        load_older = Some(first.id.clone());
    }
    if let Some(before) = &load_older {
        if lay.older_requested.as_ref() == Some(before) {
            load_older = None;
        } else {
            lay.older_requested = Some(before.clone());
        }
    }
    drop(caches);
    let intent = rc.intent.take();
    let pending = rc.pending.take();
    if let Some(find) = s.agents.find.get_mut(workspace_id).filter(|f| f.open) {
        find::update(ui, find, found);
    }
    if let Some(intent) = intent {
        intent.apply(ui, s, workspace_id, cs);
    }
    pending.finish(s, cs);
    if let Some(before) = load_older {
        s.act(Action::LoadOlder {
            chat_session_id: cs.to_string(),
            before,
        });
    }

    crate::debug_server::store_scroll_metrics(
        ui.ctx(),
        cs,
        offset,
        content_h - view_h,
        out.inner_rect,
    );
    if content_h - (offset + view_h) > 80.0 {
        let label = crate::i18n::t("chat", "scroll_to_bottom");
        let text = ui.painter().layout_no_wrap(
            crate::i18n::t("chat", "scroll_new_messages").into(),
            sans(12., Weight::Medium),
            egui::Color32::PLACEHOLDER,
        );
        let full_w = text.size().x + 50.;
        // Leave the text column clear when the composer and tabs consume
        // most of a short window. Retain the same action and keyboard target.
        let compact = view_h < 200. || out.inner_rect.width() < full_w * 2.;
        let pill = Rect::from_center_size(
            pos2(
                if compact {
                    out.inner_rect.right() - 27.
                } else {
                    out.inner_rect.center().x
                },
                out.inner_rect.bottom() - 18.5,
            ),
            vec2(if compact { 29. } else { full_w }, 29.),
        );
        let resp = ui.interact(pill, Id::unique(("jump-pill", cs)), Sense::click());
        let p = ui.painter();
        p.add(t.shadow_md.to_egui().as_shape(pill, radius(14.5)));
        p.rect_filled(pill, radius(14.5), t.c.chat_input_bg);
        let fg = t.c.accent_primary;
        let (fill, line) = if resp.hovered() {
            (t.c.hover_bg, fg)
        } else {
            (t.c.chat_input_bg, t.c.divider)
        };
        let line = Stroke::new(1.0, line);
        p.rect(pill, radius(14.5), fill, line, StrokeKind::Inside);
        let icon_x = if compact {
            pill.center().x
        } else {
            pill.left() + 22.
        };
        icons::paint(
            p,
            Rect::from_center_size(pos2(icon_x, pill.center().y), Vec2::splat(14.)),
            "chevron-down",
            fg,
        );
        if resp.has_focus() {
            crate::ui::primitives::paint_focus_ring(p, pill, 14.5, t);
        }
        if !compact {
            p.galley(
                pos2(pill.left() + 35., pill.center().y - text.size().y * 0.5),
                text,
                fg,
            );
        }
        let resp = if compact {
            resp.on_hover_text(label)
        } else {
            resp
        };
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(jump_id, true));
            ui.ctx().request_repaint();
        }
    }
}

fn message(ui: &mut Ui, rc: &RowCx, msg: &ChatMessage, first: bool, blocks: Option<&[Block]>) {
    let t = rc.t;
    let show_thinking = rc.show_thinking;
    if sign_in::message(ui, rc, msg) {
        return;
    }
    match msg.role {
        ChatRole::User => {
            if !first {
                ui.add_space(20.0);
            }
            prompt::show(
                ui,
                t,
                &msg.id,
                &msg.content,
                msg.scheduled_task_id.is_some(),
                rc,
            );
        }
        ChatRole::Assistant => {
            if show_thinking
                && let Some(th) = msg.thinking.as_deref().filter(|s| !s.trim().is_empty())
            {
                ui.add_space(4.0);
                thinking_block(ui, t, &msg.id, th, false);
            }
            Frame::NONE
                .inner_margin(Margin::symmetric(2, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    gallery::show(ui, rc, &msg.id);
                    let style = markdown::Style::chat(t);
                    match blocks {
                        Some(b) => markdown::render_blocks(ui, t, b, &style, msg.id.as_str()),
                        None => markdown::render(ui, t, &msg.content, &style, msg.id.as_str()),
                    }
                });
        }
        ChatRole::System => system_note(ui, t, &msg.id, &msg.content, blocks),
    }
}

/// Human label for persisted system rows (sentinels included).
pub fn system_label(content: &str) -> String {
    if let Some(rest) = content.strip_prefix("COMPACTION:") {
        let trigger = rest.split(':').next().unwrap_or("auto");
        return format!("Context compacted ({trigger})");
    }
    content.lines().next().unwrap_or("").to_string()
}

fn thinking_label(live: bool) -> &'static str {
    let key = if live {
        "thinking_streaming"
    } else {
        "thinking_chip"
    };
    crate::i18n::t("chat", key)
}

pub(super) fn thinking_block(ui: &mut Ui, t: &ThemeTokens, id: &str, body: &str, live: bool) {
    let key = Id::unique(("thinking", id));
    let reveal = crate::ui::text_search::reveal(body);
    let mut open = reveal || ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(live);
    let frame = Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(10, 6));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
        let fg = if resp.hovered() {
            t.c.text_primary
        } else {
            t.c.text_dim
        };
        icons::paint(
            ui.painter(),
            Rect::from_min_size(pos2(rect.left(), rect.center().y - 7.0), Vec2::splat(14.0)),
            "thinking",
            fg,
        );
        ui.painter().text(
            pos2(rect.left() + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            thinking_label(live),
            sans(12.0, Weight::Medium),
            fg,
        );
        icons::paint(
            ui.painter(),
            Rect::from_min_size(
                pos2(rect.right() - 12.0, rect.center().y - 6.0),
                Vec2::splat(12.0),
            ),
            if open {
                "chevron-down"
            } else {
                "chevron-right"
            },
            t.c.text_dim,
        );
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && !reveal
        {
            open = !open;
            hold::hold(ui);
            ui.data_mut(|d| d.insert_temp(key, open));
        }
        if open {
            ui.add_space(4.0);
            crate::ui::text_search::plain(
                ui,
                body,
                sans(13., Weight::Regular),
                t.c.text_muted,
                20.,
            );
        }
    });
}

/// Chat keeps compact single-line notes centered,
/// while a plan or setup script can contain a whole Markdown document.
fn system_block(content: &str) -> bool {
    content.contains('\n') && !content.starts_with("COMPACTION:") && !compaction::owns(content)
}

fn system_note(ui: &mut Ui, t: &ThemeTokens, id: &str, content: &str, blocks: Option<&[Block]>) {
    if compaction::show(ui, t, id, content) {
        return;
    }
    ui.add_space(12.);
    let bg = Frame::NONE.fill(t.c.chat_system_bg);
    if system_block(content) {
        bg.corner_radius(radius(10.))
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let style = markdown::Style::chat(t);
                if let Some(blocks) = blocks {
                    markdown::render_blocks(ui, t, blocks, &style, id);
                } else {
                    markdown::render(ui, t, content, &style, id);
                }
            });
    } else {
        markdown::system_pill(ui, t, &system_label(content));
    }
    ui.add_space(12.);
}

/// One tool call: a subagent / advisor card or the plain tool chip.
struct Activity<'a> {
    key: &'a str,
    tool_use_id: &'a str,
    name: &'a str,
    input: &'a str,
    result: Option<&'a str>,
    /// What an agent did, as saved.
    nested: &'a str,
    thinking: &'a str,
    is_error: bool,
    running: bool,
    place: super::tool_chip::Place,
}

/// The later call that retried `card`'s refused edit, if it is a conflict.
fn retry(rc: &RowCx, tool_use_id: &str, card: &super::doc_card::Card) -> Option<(u32, u32)> {
    let super::doc_card::Card::Conflict { id: Some(id), .. } = card else {
        return None;
    };
    let done = rc
        .transcript
        .turns
        .iter()
        .flat_map(|turn| &turn.activities)
        .map(|a| {
            (
                a.tool_use_id.as_str(),
                a.tool_name.as_str(),
                a.input_json.as_str(),
                a.result_text.as_str(),
            )
        });
    let running = rc
        .live
        .iter()
        .flat_map(|l| &l.segments)
        .filter_map(|s| match s {
            LiveSegment::Tool(t) => Some((
                t.id.as_str(),
                t.name.as_str(),
                t.input.as_str(),
                t.result.as_deref().unwrap_or(""),
            )),
            _ => None,
        });
    super::doc_card::conflict_retry(done.chain(running), tool_use_id, id)
}

fn activity(ui: &mut Ui, rc: &RowCx, a: Activity) {
    use super::{doc_card, subagents};
    if let Some(card) = doc_card::card(a.name, a.input, a.result.unwrap_or(""), a.running) {
        let cx = doc_card::Cx {
            t: rc.t,
            chat_session: rc.cs,
            docs: &rc.docs.cards,
            thumbnails: &rc.docs.thumbnails,
            retry: retry(rc, a.tool_use_id, &card),
        };
        doc_card::show(ui, &cx, a.key, &card);
    } else if a.name == "Workflow" {
        super::workflow::show(
            ui,
            rc.t,
            super::workflow::Run {
                cs: rc.cs,
                tool: a.tool_use_id,
                input: a.input,
                result: a.result,
                error: a.is_error,
                card: rc.agents.card(rc.cs, a.tool_use_id),
            },
        );
    } else if subagents::is_subagent_tool(a.name) {
        agents::card(ui, rc, &a);
    } else if subagents::is_advisor_tool(a.name) {
        subagents::advisor_card(
            ui,
            rc.t,
            a.key,
            rc.agents.advisors.get(a.tool_use_id),
            a.result,
            a.running,
        );
    } else {
        super::tool_chip::tool_chip(
            ui,
            rc.t,
            a.place,
            rc.extended_tools,
            &super::tool_chip::Call {
                key: a.key,
                name: a.name,
                input: a.input,
                result: a.result,
                is_error: a.is_error,
                running: a.running,
            },
        );
    }
}

fn live_turn(ui: &mut Ui, rc: &RowCx, live: &LiveTurn) {
    let (t, cs) = (rc.t, rc.cs);
    let waiting = rc.pending.borrow().blocks_turn();
    let drawn = |s: &LiveSegment| !matches!(s, LiveSegment::Thinking(_)) || rc.show_thinking;
    // Only the timer on its own is set apart from the prompt.
    if !waiting && !live.segments.iter().any(drawn) {
        ui.add_space(10.0);
    }
    let mut i = 0;
    while let Some(seg) = live.segments.get(i) {
        match seg {
            LiveSegment::Steering { id, text } => {
                ui.add_space(20.);
                prompt::show(ui, t, id, text, false, rc);
            }
            LiveSegment::Note(text) => system_note(ui, t, &format!("{cs}-live-{i}"), text, None),
            LiveSegment::Thinking(_) if !rc.show_thinking => {}
            LiveSegment::Thinking(th) => thinking_block(ui, t, &format!("{cs}-live-{i}"), th, true),
            LiveSegment::Text(txt) => {
                let shown = typing::visible(ui, cs, live, i, txt);
                Frame::NONE
                    .inner_margin(Margin::symmetric(2, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // Still streaming: no repair, and a fence that
                        // doesn't validate yet is a skeleton.
                        let ctx = ui.ctx().clone();
                        let host = BlockHost {
                            streaming: true,
                            ..blocks::current_host(&ctx).unwrap_or_default()
                        };
                        blocks::with_host(&ctx, host, || {
                            markdown::render(ui, t, shown, &markdown::Style::chat(t), (cs, i))
                        });
                        if i + 1 == live.segments.len() {
                            typing::caret(ui, t);
                        }
                    });
            }
            LiveSegment::Tool(_) => {
                // A run of consecutive tool calls groups per `tool_display_mode`.
                let tools: Vec<&crate::state::ToolCall> = live.segments[i..]
                    .iter()
                    .map_while(|seg| match seg {
                        LiveSegment::Tool(tool) => Some(tool),
                        _ => None,
                    })
                    .collect();
                let items: Vec<tool_groups::Item> = tools
                    .iter()
                    .map(|tool| agents::live(ui, rc, tool))
                    .collect();
                // Groups of one run touch margins only.
                let gap = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
                let stop = tool_groups::show(ui, t, cs, &items, rc.mode, 0, |ui, j, place| {
                    let tool = tools[j];
                    activity(
                        ui,
                        rc,
                        Activity {
                            key: &format!("{cs}-{}", tool.id),
                            tool_use_id: &tool.id,
                            name: &tool.name,
                            input: &tool.input,
                            result: tool.result.as_deref(),
                            nested: "",
                            thinking: "",
                            is_error: tool.is_error,
                            running: true,
                            place,
                        },
                    );
                });
                ui.spacing_mut().item_spacing.y = gap;
                ui.add_space(gap);
                agents::stop(rc, stop);
                i += tools.len();
                continue;
            }
        }
        i += 1;
    }
    progress::live(ui, rc, live);
    if !waiting {
        working::show(ui, t, live);
    }
}

fn empty_chat(ui: &mut Ui, t: &ThemeTokens) {
    use crate::ui::mascot::{MascotSize, Pose, mascot};

    // Empty state, including the 14px label's line box.
    ui.set_min_height(ui.available_height());
    let size = MascotSize::S64;
    let gap = 8.0;
    let line_height = 22.0;
    let top = ((ui.available_height() - size.height() - gap - line_height) / 2.0).max(0.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(top);
        mascot(ui, Pose::Idle, size, t);
        ui.add_space(gap);
        ui.add(
            egui::Label::new(text_font(
                crate::i18n::t("chat", "send_message_to_start"),
                sans(14.0, Weight::Regular),
                t.c.text_faint,
            ))
            .wrap()
            .halign(egui::Align::Center),
        );
    });
}

fn empty_preparing(ui: &mut Ui, t: &ThemeTokens, hint: &str) {
    use crate::ui::mascot::{MascotSize, Pose, mascot};

    ui.set_min_height(ui.available_height());
    let size = MascotSize::S64;
    let gap = 8.0;
    let sub_gap = 4.0;
    let title_h = 22.0;
    let sub_h = 18.0;
    let top =
        ((ui.available_height() - size.height() - gap - title_h - sub_gap - sub_h) / 2.0).max(0.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(top);
        mascot(ui, Pose::Working, size, t);
        ui.add_space(gap);
        ui.add(
            egui::Label::new(text_font(hint, sans(14.0, Weight::Regular), t.c.text_muted))
                .wrap()
                .halign(egui::Align::Center),
        );
        ui.add_space(sub_gap);
        ui.add(
            egui::Label::new(text_font(
                crate::i18n::t("chat", "empty_preparing_env_subtitle"),
                sans(12.5, Weight::Regular),
                t.c.text_faint,
            ))
            .wrap()
            .halign(egui::Align::Center),
        );
    });
}

#[cfg(test)]
mod tests {
    mod agent_tests;
    mod find_tests;
    mod open_tests;
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn system_labels() {
        assert!(system_block("Setup finished\nmore"));
        assert!(!system_block("Conversation cleared."));
        assert!(!system_block("COMPACTION:auto:1000:200:5\ninternal"));
        assert_eq!(
            system_label("COMPACTION:auto:1000:200:5"),
            "Context compacted (auto)"
        );
        assert_eq!(system_label("Setup finished\nmore"), "Setup finished");
    }

    pub(super) fn msg(id: &str, role: ChatRole, content: &str) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            workspace_id: "w".into(),
            chat_session_id: "cs".into(),
            role,
            content: content.into(),
            cost_usd: None,
            duration_ms: None,
            created_at: String::new(),
            thinking: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            scheduled_task_id: None,
        }
    }

    pub(super) fn turn(message_id: &str, tools: usize) -> claudette::model::CompletedTurnData {
        claudette::model::CompletedTurnData {
            checkpoint_id: "c".into(),
            message_id: message_id.into(),
            turn_index: 0,
            message_count: 1,
            commit_hash: None,
            activities: (0..tools)
                .map(|i| {
                    // Only the fields the transcript reads; the rest default.
                    serde_json::from_value(serde_json::json!({
                        "id": format!("a{i}"), "checkpoint_id": "c", "tool_use_id": "t",
                        "tool_name": "Read", "input_json": "{}", "result_text": "",
                        "summary": "", "sort_order": i, "assistant_message_ordinal": 0,
                        "agent_task_id": null, "agent_description": null,
                        "agent_last_tool_name": null, "agent_tool_use_count": null,
                        "agent_status": null, "agent_tool_calls_json": "[]",
                    }))
                    .expect("TurnToolActivity from JSON")
                })
                .collect(),
        }
    }

    #[test]
    fn history_files_are_routed_to_the_correct_speaker_across_pages() {
        use claudette::model::{
            AttachmentMeta,
            AttachmentOrigin::{Agent, User},
        };
        let file = |id: &str, origin| AttachmentMeta {
            id: id.into(),
            message_id: "u".into(),
            filename: format!("{id}.png"),
            media_type: "image/png".into(),
            width: None,
            height: None,
            size_bytes: 12,
            origin,
        };
        let mut tr = Transcript::default();
        tr.messages.push(msg("s", ChatRole::System, "notice"));
        tr.messages.push(msg("a", ChatRole::Assistant, "done"));
        tr.gallery
            .page(&tr.messages, vec![file("reply", Agent)], vec![], false);
        assert_eq!(tr.gallery.at("a")[0].id, "reply");
        tr.messages.insert(0, msg("u", ChatRole::User, "send"));
        tr.gallery.page(
            &tr.messages,
            vec![file("reply", Agent), file("prompt", User)],
            vec![],
            true,
        );
        assert_eq!(tr.gallery.at("u")[0].id, "prompt");
        assert_eq!(tr.gallery.at("a").len(), 1);
        assert_eq!(tr.gallery.at("a")[0].id, "reply");
        tr.gallery.page(&tr.messages, vec![], vec![], false);
        assert!(tr.gallery.at("a").is_empty());
    }

    #[test]
    fn conclusions_move_to_the_reply_and_remeasure_when_the_feature_changes() {
        use crate::backend::Event;
        let mut h = Harness::new(vec![msg("u", ChatRole::User, "go")]);
        let card = claudette::model::AgentConclusion {
            id: "finish".into(),
            chat_session_id: "cs".into(),
            workspace_id: "w".into(),
            message_id: Some("u".into()),
            title: Some("  Summary  ".into()),
            summary: "**Done**".into(),
            artifacts: vec!["main.rs:2".into(), "  ".into(), "a".repeat(300)],
            created_at: String::new(),
        };
        let height = |h: &mut Harness| {
            h.settle();
            h.with_layout(|l| l.total())
        };
        let plain = height(&mut h);
        for _ in 0..2 {
            h.s.apply_event(Event::AgentConclusion(Box::new(card.clone())));
        }
        assert_eq!(height(&mut h), plain);
        let key = claudette::agent_mcp::CLAUDETTE_MCP_SETTING;
        h.s.settings.insert(key.into(), "true".into());
        let extra = height(&mut h) - plain;
        assert!((230.0..260.0).contains(&extra), "{extra}");
        let reload = |messages, conclusions, prepended| Event::Messages {
            chat_session_id: "cs".into(),
            messages,
            attachments: vec![],
            conclusions,
            turns: vec![],
            checkpoints: None,
            prepended,
            has_more: false,
        };
        h.s.apply_event(reload(
            vec![msg("a", ChatRole::Assistant, "Sent")],
            vec![card.clone()],
            false,
        ));
        assert_eq!(h.s.transcripts["cs"].gallery.conclusions_at("a").len(), 1);
        h.s.apply_event(reload(
            vec![msg("u", ChatRole::User, "go")],
            vec![card.clone()],
            true,
        ));
        assert_eq!(h.s.transcripts["cs"].gallery.conclusions_at("a").len(), 1);
        assert!(h.s.transcripts["cs"].gallery.conclusions_at("u").is_empty());
        let shown = height(&mut h);
        h.s.settings.insert(key.into(), "false".into());
        assert!((shown - height(&mut h) - extra).abs() < 2.);
        h.s.settings.insert(key.into(), "true".into());
        assert_eq!(height(&mut h), shown);
        let rows = h.s.transcripts["cs"].messages.clone();
        h.s.apply_event(reload(rows, vec![], false));
        assert!((shown - height(&mut h) - extra).abs() < 2.);
    }

    #[test]
    fn rows_cover_header_messages_tools_and_tail() {
        let tr = Transcript {
            messages: vec![
                msg("u1", ChatRole::User, "hi"),
                msg("a1", ChatRole::Assistant, "**yo**"),
            ],
            turns: vec![turn("a1", 2), turn("u1", 0)],
            loaded: true,
            has_more: true,
            ..Transcript::default()
        };
        let rows = build_rows(&tr, ToolDisplayMode::Grouped, false, false);
        let kinds: Vec<RowKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                RowKind::Header,
                RowKind::Message {
                    msg: 0,
                    tools: None,
                    around: Default::default(),
                },
                RowKind::Message {
                    msg: 1,
                    tools: Some(0),
                    around: calls::Around {
                        before: Some(calls::Calls {
                            turn: 0,
                            from: 0,
                            to: 2
                        }),
                        after: None,
                    },
                },
                RowKind::Tail,
            ]
        );
        // Keys are stable across rebuilds and unique per row.
        assert_eq!(
            rows,
            build_rows(&tr, ToolDisplayMode::Grouped, false, false)
        );
        let keys: std::collections::HashSet<u64> = rows.iter().map(|r| r.key).collect();
        assert_eq!(keys.len(), rows.len());
    }

    #[test]
    fn shape_tracks_appends_and_pages_but_not_identity() {
        let mut tr = Transcript {
            messages: vec![msg("u1", ChatRole::User, "hi")],
            loaded: true,
            ..Transcript::default()
        };
        let s0 = shape(&tr);
        assert_eq!(s0, shape(&tr.clone()));
        tr.messages.push(msg("a1", ChatRole::Assistant, "yo"));
        let s1 = shape(&tr);
        assert_ne!(s0, s1);
        // Older page prepended: first id changes.
        tr.messages.insert(0, msg("u0", ChatRole::User, "older"));
        assert_ne!(s1, shape(&tr));
        // A message edited in place (same ids, new length) is caught too.
        let s2 = shape(&tr);
        tr.messages[1].content.push_str(" there");
        assert_ne!(s2, shape(&tr));
    }

    #[test]
    fn invocation_appears_above_the_first_turn_and_copy_keeps_the_quoted_line() {
        let mut h = Harness::new(vec![msg("u", ChatRole::User, "input")]);
        h.s.sessions.insert(
            "w".into(),
            vec![crate::state::tests_support::session("cs", "w")],
        );
        h.settle();
        let raw = "'/tmp/Demo Agent/claude' --model haiku --verbose --settings <redacted>";
        h.s.sessions.get_mut("w").unwrap()[0].cli_invocation = Some(raw.to_owned());
        h.settle();
        let out = h.frame(Vec::new());
        let find = |o: &egui::FullOutput, name: &str| {
            o.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(x) if x.galley.job.text == name => {
                    Some(x.galley.rect.translate(x.pos.to_vec2()))
                }
                _ => None,
            })
        };
        let header = find(&out, "claude · haiku · 3 flags").expect("missing invocation");
        assert!(find(&out, "--model").is_none());
        let click = |h: &mut Harness, p: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            h.frame(vec![egui::Event::PointerMoved(p), button(true)]);
            h.frame(vec![button(false)])
        };
        let copy_pos = pos2(h.size.x - PAD_RIGHT - 20., header.center().y);
        let copy = click(&mut h, copy_pos);
        assert!(
            copy.platform_output
                .commands
                .iter()
                .any(|c| matches!(c,egui::OutputCommand::CopyText(line) if line==raw))
        );
        let collapsed = h.frame(Vec::new());
        assert!(find(&collapsed, "--model").is_none());
        // A short conversation can fit entirely before expansion. Opening
        // its command must not let sticky scrolling push the toggle away.
        h.size.y = 210.;
        for _ in 0..3 {
            h.frame(Vec::new());
        }
        click(&mut h, header.center());
        for _ in 0..4 {
            h.frame(Vec::new());
        }
        let extended = h.frame(Vec::new());
        let expanded_header = find(&extended, "claude · haiku · 3 flags").expect("lost the toggle");
        assert!(
            (expanded_header.top() - header.top()).abs() <= 1.,
            "{header:?} {expanded_header:?}"
        );
        h.size.y = 700.;
        h.size.x = 246.;
        h.frame(Vec::new());
        let expanded = h.frame(Vec::new());
        for key in ["--settings", "<redacted>", "--model", "haiku"] {
            let r = find(&expanded, key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(r.left() >= 0. && r.right() < h.size.x, "{r:?}");
        }
    }

    #[test]
    fn setup_replaces_the_empty_state_and_scrolls_with_chat() {
        use crate::setup_state::{Banner, Status};
        let mut h = Harness::new(Vec::new());
        h.s.setup.banners.insert(
            "cs".into(),
            Banner {
                workspace_id: "w".into(),
                source: ".claudette.json",
                status: Status::Running(Instant::now()),
                output: String::new(),
                after_message: None,
            },
        );
        h.frame(Vec::new());
        h.with_layout(|lay| {
            assert_eq!(
                lay.rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
                [RowKind::Setup, RowKind::Tail]
            )
        });
        let t = h.s.transcripts.get_mut("cs").unwrap();
        t.messages
            .push(msg("u", ChatRole::User, "a message during setup"));
        h.frame(Vec::new());
        h.with_layout(|lay| assert_eq!(lay.rows[1].kind, RowKind::Setup));
        let banner = h.s.setup.banners.get_mut("cs").unwrap();
        banner.after_message = Some("u".into());
        banner.status = Status::Failed;
        banner.output = "diagnostic-output".into();
        h.s.transcripts.get_mut("cs").unwrap().messages.push(msg(
            "a",
            ChatRole::Assistant,
            "after setup",
        ));
        h.settle();
        h.with_layout(|lay| assert_eq!(lay.rows[1].kind, RowKind::Setup));
        let frame = h.frame(Vec::new());
        assert!(frame.shapes.iter().any(
            |s| matches!(&s.shape,egui::Shape::Text(txt) if txt.galley.text()=="diagnostic-output")
        ));
    }

    #[test]
    fn scheduled_prompt_and_multi_message_reply_have_one_footer_after_reflow() {
        let mut user = msg("u1", ChatRole::User, "Hello, *literal*");
        user.scheduled_task_id = Some("schedule".into());
        let mut a = msg("a1", ChatRole::Assistant, "First");
        a.duration_ms = Some(900);
        a.input_tokens = Some(512);
        a.output_tokens = Some(2);
        let mut b = msg("a2", ChatRole::Assistant, "Second");
        b.duration_ms = Some(61100);
        b.input_tokens = Some(712);
        b.output_tokens = Some(6);
        let mut h = Harness::new(vec![user, a, msg("s", ChatRole::System, "notice"), b]);
        for width in [700., 292., 900.] {
            h.size.x = width;
            h.settle();
            let out = h.frame(vec![]);
            let labels: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(txt) => Some(txt.galley.text()),
                    _ => None,
                })
                .collect();
            for expected in [
                "YOU",
                "SCHEDULED",
                "Hello, *literal*",
                "1.2k in · 8 out",
                "1m 2s",
            ] {
                assert_eq!(
                    labels.iter().filter(|s| s.contains(expected)).count(),
                    1,
                    "missing or duplicate {expected}: {labels:?}"
                );
            }
        }
    }

    /// Headless frames of the real transcript view.
    struct Harness {
        ctx: egui::Context,
        s: AppState,
        themes: crate::theme::ThemeRegistry,
        tokens: Arc<ThemeTokens>,
        time: f64,
        size: Vec2,
    }

    impl Harness {
        fn new(messages: Vec<ChatMessage>) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::theme::fonts::definitions());
            let themes = crate::theme::ThemeRegistry::load();
            let tokens = themes.get(crate::theme::DEFAULT_DARK);
            ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
            let mut s = AppState::default();
            s.transcripts.insert(
                "cs".into(),
                Transcript {
                    messages,
                    loaded: true,
                    ..Transcript::default()
                },
            );
            Self {
                ctx,
                s,
                themes,
                tokens,
                time: 0.0,
                size: vec2(900.0, 700.0),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            self.time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let appearance = crate::theme::Appearance::default();
            let db = std::path::PathBuf::new();
            let cx = Cx {
                t: &self.tokens,
                chrome: crate::ui::panel_header::Chrome {
                    mac_overlay: false,
                    left_sidebar_open: true,
                    zoom: 1.0,
                },
                themes: &self.themes,
                appearance: &appearance,
                db_path: &db,
                version: "test",
            };
            let s = &mut self.s;
            let mut out = self.ctx.run_ui(input, |ui| show(ui, s, &cx, "w", "cs"));
            out.textures_delta.clear(); // no renderer here
            out
        }

        /// Frames until nothing asks for another one (or panic). Scroll
        /// physics (momentum, rubber-banding) can take a few seconds.
        fn settle(&mut self) {
            for _ in 0..600 {
                let out = self.frame(Vec::new());
                if out.viewport_output[&egui::ViewportId::ROOT].repaint_delay == Duration::MAX {
                    return;
                }
            }
            panic!(
                "the transcript keeps requesting repaints: {:?}",
                self.ctx.repaint_causes()
            );
        }

        fn with_layout<R>(&self, f: impl FnOnce(&mut Layout) -> R) -> R {
            let c = caches(&self.ctx);
            let mut c = c.lock().unwrap();
            f(c.touch("cs"))
        }

        fn text_shapes(&mut self) -> usize {
            let out = self.frame(Vec::new());
            out.shapes
                .iter()
                .filter(|s| matches!(s.shape, egui::Shape::Text(_)))
                .count()
        }
    }

    fn chat(n: usize) -> Vec<ChatMessage> {
        (0..n)
            .map(|i| {
                if i % 2 == 0 {
                    msg(&format!("m{i}"), ChatRole::User, &format!("question {i}"))
                } else {
                    let body = format!(
                        "Answer **{i}** with `code` and a list:\n\n- one\n- two\n\n```rust\n{}```\n\nMore prose that wraps across the line a few times so heights vary. {}",
                        "let x = 1;\n".repeat(i % 15),
                        "word ".repeat(i * 7 % 90)
                    );
                    msg(&format!("m{i}"), ChatRole::Assistant, &body)
                }
            })
            .collect()
    }

    #[test]
    fn idle_transcript_requests_no_repaint_and_sticks_to_bottom() {
        let mut h = Harness::new(chat(300));
        h.settle();
        assert!(h.with_layout(|l| l.unmeasured().count() == 0));
        assert!(h.with_layout(|l| l.at_bottom), "opens at the end");
        // A new message while at the end keeps the view at the end.
        let m = msg("new", ChatRole::Assistant, "fresh reply");
        h.s.transcripts.get_mut("cs").unwrap().messages.push(m);
        h.settle();
        assert!(h.with_layout(|l| l.at_bottom));
    }

    #[test]
    fn opening_the_last_row_keeps_it_where_it_was_clicked() {
        let mut messages = chat(40);
        let body = format!("SYNTHETIC_SUMMARY:\n{}", "a line\n".repeat(60));
        messages.push(msg("sum", ChatRole::System, &body));
        let mut h = Harness::new(messages);
        h.settle();
        assert!(h.with_layout(|l| l.at_bottom));
        let label = crate::i18n::t("chat", "pre_compaction_summary");
        let find = |out: &egui::FullOutput| {
            out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(x) if x.galley.text() == label => Some(x.pos),
                _ => None,
            })
        };
        let at = find(&h.frame(vec![])).expect("the summary row") + vec2(4., 4.);
        h.frame(vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            h.frame(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        h.settle();
        assert!(!h.with_layout(|l| l.at_bottom), "the row grew");
        let after = find(&h.frame(vec![])).expect("still on screen");
        assert!((after.y + 4. - at.y).abs() < 1.5, "{after:?} was {at:?}");
    }

    #[test]
    fn jump_to_bottom_on_retina_keeps_row_positions_finite() {
        let mut h = Harness::new(chat(35));
        h.ctx.set_zoom_factor(2.);
        h.settle();
        h.frame(wheel(2300.));
        h.settle();
        assert!(!h.with_layout(|l| l.at_bottom));
        h.ctx
            .data_mut(|d| d.insert_temp(Id::unique(("jump-bottom", "cs")), true));
        let positioned = h.frame(vec![]);
        assert!(positioned.shapes.iter().all(|s| match &s.shape {
            egui::Shape::Text(x) => x.pos.is_finite(),
            _ => true,
        }));
        h.settle();
        assert!(h.with_layout(|l| l.at_bottom));
    }

    #[test]
    fn only_visible_rows_are_painted() {
        let mut small = Harness::new(chat(30));
        small.settle();
        let mut big = Harness::new(chat(600));
        big.settle();
        let (a, b) = (small.text_shapes(), big.text_shapes());
        assert!(a > 0);
        // 20× the messages, about the same paint work (one viewport).
        assert!(b < a * 2, "{b} text shapes for 600 messages vs {a} for 30");
    }

    #[test]
    fn prepending_older_messages_keeps_the_view_in_place() {
        let mut h = Harness::new(chat(200));
        h.s.transcripts.get_mut("cs").unwrap().has_more = true;
        h.settle();
        // Scroll up by a few screens with the wheel (pointer over the view).
        h.frame(wheel(3000.0));
        h.settle();
        let before = h.with_layout(|l| (l.anchor, l.at_bottom));
        let anchor = before.0.expect("an anchor row");
        assert!(!before.1, "scrolled away from the end");
        // The older page arrives above.
        let older: Vec<ChatMessage> = (0..50)
            .map(|i| msg(&format!("old{i}"), ChatRole::User, "an older prompt"))
            .collect();
        let tr = h.s.transcripts.get_mut("cs").unwrap();
        let mut all = older;
        all.append(&mut tr.messages);
        tr.messages = all;
        h.settle();
        let after = h.with_layout(|l| l.anchor).expect("an anchor row");
        assert_eq!(after.key, anchor.key, "same row at the top");
        assert!(
            (after.delta - anchor.delta).abs() <= 1.5,
            "{anchor:?} -> {after:?}"
        );
    }

    fn wheel(dy: f32) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos2(450.0, 350.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            },
        ]
    }

    #[test]
    fn resizing_re_measures_in_the_background_then_goes_idle() {
        let mut h = Harness::new(chat(400));
        h.settle();
        let before = h.with_layout(|l| l.total());
        h.size = vec2(600.0, 700.0);
        h.frame(Vec::new());
        // Narrower: stale rows keep their old height until re-measured.
        assert!(h.with_layout(|l| l.unmeasured().any(|(_, stale)| stale)));
        h.settle();
        assert!(h.with_layout(|l| l.unmeasured().count() == 0));
        assert!(h.with_layout(|l| l.total()) > before, "wrapping got taller");
        assert!(h.with_layout(|l| l.at_bottom));
    }

    #[test]
    fn scrolling_up_loads_the_older_page_before_the_top() {
        let mut h = Harness::new(chat(120));
        h.s.transcripts.get_mut("cs").unwrap().has_more = true;
        h.settle();
        let loads = |s: &AppState| {
            s.actions
                .iter()
                .any(|a| matches!(a, Action::LoadOlder { .. }))
        };
        let top = h.with_layout(|l| l.offset);
        assert!(top > LOAD_OLDER_AHEAD, "{top}");
        h.frame(wheel(top - LOAD_OLDER_AHEAD - 200.));
        h.settle();
        assert!(!loads(&h.s));
        h.frame(wheel(400.));
        h.settle();
        h.frame(Vec::new());
        assert!(h.with_layout(|l| l.offset) > LOAD_OLDER_WITHIN);
        assert!(loads(&h.s));
    }

    #[test]
    fn an_older_page_is_laid_out_over_several_frames() {
        let mut h = Harness::new(chat(60));
        h.settle();
        h.frame(wheel(3000.));
        h.settle();
        let (top, anchor) = h.with_layout(|l| (l.last_top.unwrap(), l.anchor.unwrap()));
        let tr = h.s.transcripts.get_mut("cs").unwrap();
        let long = "word ".repeat(4000);
        let mut older: Vec<_> = (0..200)
            .map(|i| {
                msg(
                    &format!("old{i}"),
                    ChatRole::Assistant,
                    &format!("{i} {long}"),
                )
            })
            .collect();
        older.append(&mut tr.messages);
        tr.messages = older;
        h.frame(Vec::new());
        let (left, near) = h.with_layout(|l| {
            let at = l.index_of(anchor.key).unwrap();
            (l.unmeasured().count(), l.is_fresh(l.rows[at - 1].key))
        });
        assert!(left > 0, "the page took one frame");
        assert!(near, "the row above the view is measured first");
        assert_eq!(h.with_layout(|l| l.anchor.unwrap()), anchor);
        for _ in 0..400 {
            h.frame(Vec::new());
            assert_eq!(h.with_layout(|l| l.anchor.unwrap().key), anchor.key);
        }
        h.with_layout(|l| {
            assert_eq!(l.unmeasured().count(), 0);
            assert!((l.anchor.unwrap().delta - anchor.delta).abs() < 1.);
            assert!(l.last_top.unwrap() > top);
        });
    }

    #[test]
    fn reaching_the_top_loads_the_older_page_once() {
        let mut h = Harness::new(chat(120));
        h.s.transcripts.get_mut("cs").unwrap().has_more = true;
        h.settle();
        let older = |s: &AppState| {
            s.actions
                .iter()
                .filter(|a| matches!(a, Action::LoadOlder { before, .. } if before == "m0"))
                .count()
        };
        assert_eq!(older(&h.s), 0, "not while at the end");
        h.frame(wheel(1.0e6));
        h.settle();
        h.frame(Vec::new());
        assert_eq!(older(&h.s), 1, "one request while the page is in flight");
    }

    #[test]
    fn thinking_visibility_only_remeasures_rows_with_traces() {
        let mut tr = Transcript {
            messages: vec![
                msg("a", ChatRole::User, "ask"),
                msg("b", ChatRole::Assistant, "answer"),
            ],
            loaded: true,
            ..Default::default()
        };
        tr.messages[1].thinking = Some("trace".into());
        let hidden = build_rows(&tr, ToolDisplayMode::Grouped, false, false);
        let shown = build_rows(&tr, ToolDisplayMode::Grouped, true, false);
        assert_eq!(hidden[0].key, shown[0].key);
        assert_ne!(hidden[1].key, shown[1].key);
    }

    #[test]
    fn row_key_changes_with_content_so_heights_are_not_reused() {
        let a = build_rows(
            &Transcript {
                messages: vec![msg("m", ChatRole::Assistant, "short")],
                loaded: true,
                ..Transcript::default()
            },
            ToolDisplayMode::Grouped,
            false,
            false,
        );
        let b = build_rows(
            &Transcript {
                messages: vec![msg("m", ChatRole::Assistant, "much longer text")],
                loaded: true,
                ..Transcript::default()
            },
            ToolDisplayMode::Grouped,
            false,
            false,
        );
        assert_ne!(a[0].key, b[0].key);
        assert_eq!(a[1].key, b[1].key, "the tail keeps its key");
    }

    #[test]
    fn display_mode_rekeys_only_rows_with_tools() {
        let tr = Transcript {
            messages: vec![
                msg("u", ChatRole::User, "hi"),
                msg("a", ChatRole::Assistant, "done"),
            ],
            turns: vec![turn("a", 3)],
            loaded: true,
            ..Transcript::default()
        };
        let grouped = build_rows(&tr, ToolDisplayMode::Grouped, false, false);
        let inline = build_rows(&tr, ToolDisplayMode::Inline, false, false);
        assert_eq!(grouped[0].key, inline[0].key, "no tools: same height");
        assert_ne!(grouped[1].key, inline[1].key, "tools re-measure");
    }

    /// Grouped (the default) folds three Reads under one collapsed header;
    /// switching the setting to `inline` shows every chip on the next frame.
    #[test]
    fn tool_display_mode_applies_live() {
        let mut h = Harness::new(vec![
            msg("u", ChatRole::User, "go"),
            msg("a", ChatRole::Assistant, "done"),
        ]);
        h.s.transcripts.get_mut("cs").unwrap().turns = vec![turn("a", 3)];
        let painted = |h: &mut Harness| {
            h.settle();
            let out = h.frame(Vec::new());
            let mut texts = Vec::new();
            for clipped in &out.shapes {
                if let egui::Shape::Text(t) = &clipped.shape {
                    texts.push(t.galley.text().to_string());
                }
            }
            texts
        };
        let grouped = painted(&mut h);
        // The turn's last group counts its messages too.
        assert!(
            grouped.iter().any(|t| t == "3 tool calls, 1 message"),
            "{grouped:?}"
        );
        assert!(!grouped.iter().any(|t| t == "Read"), "collapsed by default");
        h.s.settings
            .insert(tool_groups::SETTING.into(), "inline".into());
        let inline = painted(&mut h);
        assert_eq!(
            inline.iter().filter(|t| *t == "Read").count(),
            3,
            "{inline:?}"
        );
        assert!(!inline.iter().any(|t| t == "3 tool calls"));
    }
}
