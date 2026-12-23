//! The agent status glyph: a 3×3 pixel
//! grid whose shape carries the state and whose colour confirms it.
//!
//! Geometry follows the CSS exactly: `--agent-status-cell` 3px (1x) / 6px
//! (2x) with a 1px gap, so the glyph is 11×11 (1x) or 20×20 (2x).

use std::time::Duration;

use egui::{Color32, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

use crate::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentState {
    Running,
    NeedsYou,
    Plan,
    Done,
    Stopped,
    Idle,
    Sleeping,
}

impl AgentState {
    pub fn label(self) -> &'static str {
        crate::i18n::t(
            "common",
            match self {
                Self::Running => "agent_status_running",
                Self::NeedsYou => "agent_status_needs_you",
                Self::Plan => "agent_status_plan",
                Self::Done => "agent_status_done",
                Self::Stopped => "agent_status_stopped",
                Self::Idle => "agent_status_idle",
                Self::Sleeping => "agent_status_sleeping",
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphSize {
    X1,
    #[allow(dead_code, reason = "2x glyph (`size=\"2x\"`); no current caller")]
    X2,
}

impl GlyphSize {
    pub fn cell(self) -> f32 {
        match self {
            Self::X1 => 3.0,
            Self::X2 => 6.0,
        }
    }

    /// Outer edge length: three cells and two 1px gaps.
    pub fn side(self) -> f32 {
        self.cell() * 3.0 + 2.0
    }
}

/// The outer ring, clockwise from the top-left corner.
pub const RING_ORDER: [usize; 8] = [0, 1, 2, 5, 8, 7, 6, 3];

/// `--pulse-step`: one step of the running snake.
pub const PULSE_STEP: Duration = Duration::from_millis(140);
/// The needs-you blink period.
pub const BLINK_PERIOD: Duration = Duration::from_millis(1600);

/// Cells lit at full opacity for each state (row-major 0..9).
pub fn glyph_cells(state: AgentState) -> &'static [usize] {
    match state {
        AgentState::Running => &[0, 1, 2],
        AgentState::NeedsYou => &[1, 3, 4, 5, 7],
        AgentState::Plan => &[0, 3, 6, 2, 5, 8],
        AgentState::Done => &[3, 7, 5, 2],
        AgentState::Stopped => &[0, 2, 4, 6, 8],
        AgentState::Idle => &[4],
        AgentState::Sleeping => &[0, 1, 3, 6, 7],
    }
}

pub fn state_color(t: &ThemeTokens, state: AgentState) -> Color32 {
    match state {
        AgentState::Running => t.c.status_running,
        AgentState::NeedsYou => t.c.badge_ask,
        AgentState::Plan => t.c.badge_plan,
        AgentState::Done => t.c.badge_done,
        AgentState::Stopped => t.c.status_stopped,
        AgentState::Idle | AgentState::Sleeping => t.c.text_dim,
    }
}

/// Per-cell opacity at `time_s` seconds. `animate = false` is the
/// prefers-reduced-motion freeze frame.
pub fn cell_opacities(state: AgentState, time_s: f64, animate: bool) -> [f32; 9] {
    let mut out = [0.0f32; 9];
    for &c in glyph_cells(state) {
        out[c] = 1.0;
    }
    match state {
        AgentState::Running => {
            // Every ring cell runs the same 8-step loop (lit 3 steps, dim 5),
            // offset by its ring position, so the lit run walks clockwise.
            let step = if animate {
                ((time_s / PULSE_STEP.as_secs_f64()).floor() as i64).rem_euclid(8)
            } else {
                2 // freeze on the top row: cells 0,1,2
            };
            for (k, &cell) in RING_ORDER.iter().enumerate() {
                let behind = (step - k as i64).rem_euclid(8);
                out[cell] = if behind < 3 { 1.0 } else { 0.2 };
            }
        }
        AgentState::NeedsYou if animate => {
            let phase = time_s.rem_euclid(BLINK_PERIOD.as_secs_f64()) / BLINK_PERIOD.as_secs_f64();
            let o = if phase < 0.5 { 1.0 } else { 0.25 };
            for &c in glyph_cells(state) {
                out[c] = o;
            }
        }
        _ => {}
    }
    out
}

/// Time until the next visual change, if the state animates.
pub fn next_repaint(state: AgentState, time_s: f64) -> Option<Duration> {
    match state {
        AgentState::Running => {
            let step = PULSE_STEP.as_secs_f64();
            let rem = step - time_s.rem_euclid(step);
            Some(Duration::from_secs_f64(rem.max(0.005)))
        }
        AgentState::NeedsYou => {
            let half = BLINK_PERIOD.as_secs_f64() / 2.0;
            let rem = half - time_s.rem_euclid(half);
            Some(Duration::from_secs_f64(rem.max(0.005)))
        }
        _ => None,
    }
}

/// Paint the glyph with its top-left at `rect.min`.
pub fn paint(
    ui: &Ui,
    rect: Rect,
    t: &ThemeTokens,
    state: AgentState,
    size: GlyphSize,
    animate: bool,
) {
    let animate = animate && !crate::theme::motion::still(ui.ctx());
    let time = ui.input(|i| i.time);
    let color = state_color(t, state);
    let cell = size.cell();
    let ops = cell_opacities(state, time, animate);
    let painter = ui.painter();
    for (i, o) in ops.iter().enumerate() {
        if *o <= 0.0 {
            continue;
        }
        let (row, col) = ((i / 3) as f32, (i % 3) as f32);
        let min = rect.min + vec2(col * (cell + 1.0), row * (cell + 1.0));
        let r = Rect::from_min_size(pos2(min.x.round(), min.y.round()), Vec2::splat(cell));
        painter.rect_filled(r, 0.0, color.gamma_multiply(*o));
    }
    if animate && let Some(after) = next_repaint(state, time) {
        ui.ctx().request_repaint_after(after);
    }
}

/// Allocate and paint an `AgentStatus` glyph; hovering shows its label.
pub fn agent_status(ui: &mut Ui, t: &ThemeTokens, state: AgentState, size: GlyphSize) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size.side()), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint(ui, rect, t, state, size, true);
    }
    resp.on_hover_text(state.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_seven_patterns_differ() {
        let states = [
            AgentState::Running,
            AgentState::NeedsYou,
            AgentState::Plan,
            AgentState::Done,
            AgentState::Stopped,
            AgentState::Idle,
            AgentState::Sleeping,
        ];
        for (i, a) in states.iter().enumerate() {
            for b in &states[i + 1..] {
                let mut ca = glyph_cells(*a).to_vec();
                let mut cb = glyph_cells(*b).to_vec();
                ca.sort_unstable();
                cb.sort_unstable();
                assert_ne!(ca, cb, "{a:?} and {b:?} share a pattern");
            }
        }
    }

    #[test]
    fn running_snake_walks_the_ring() {
        // Frozen frame: the top row.
        let frozen = cell_opacities(AgentState::Running, 0.0, false);
        assert_eq!(&frozen[0..3], &[1.0, 1.0, 1.0]);
        assert_eq!(frozen[4], 0.0);
        assert_eq!(frozen[5], 0.2);
        // Step 3 → head on ring index 3 (cell 5), tail on cells 1 and 2.
        let t = PULSE_STEP.as_secs_f64() * 3.0 + 0.001;
        let o = cell_opacities(AgentState::Running, t, true);
        assert_eq!((o[1], o[2], o[5]), (1.0, 1.0, 1.0));
        assert_eq!(o[0], 0.2);
        assert_eq!(o.iter().filter(|v| **v == 1.0).count(), 3);
    }

    #[test]
    fn needs_you_blinks() {
        let on = cell_opacities(AgentState::NeedsYou, 0.1, true);
        let off = cell_opacities(AgentState::NeedsYou, 1.0, true);
        assert_eq!(on[4], 1.0);
        assert_eq!(off[4], 0.25);
        assert_eq!(off[0], 0.0);
    }

    #[test]
    fn geometry_matches_css() {
        assert_eq!(GlyphSize::X1.side(), 11.0);
        assert_eq!(GlyphSize::X2.side(), 20.0);
        assert_eq!(RING_ORDER, [0, 1, 2, 5, 8, 7, 6, 3]);
        assert!(next_repaint(AgentState::Idle, 0.0).is_none());
        assert!(next_repaint(AgentState::Running, 0.05).unwrap() <= PULSE_STEP);
    }
}
