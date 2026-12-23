//! The requested sidebar widths belong to the user. Project them onto the
//! available width without persisting a temporary squeeze or collapse.
use crate::documents_state::{PANE_MAX, PANE_MIN};
use crate::state::{AppState, View};
use crate::view_state::{WIDTH_MAX, WIDTH_MIN};

const CENTER: f32 = 400.0;
/// Minimum width of the view beside a document.
const DOC_CENTER: f32 = 480.0;
const RAIL: f32 = 210.0;
const COMPACT: f32 = 292.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Plan {
    pub left: f32,
    pub right: f32,
    pub doc: f32,
    pub reader_only: bool,
    pub left_limit: f32,
    pub right_limit: f32,
    pub doc_limit: f32,
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
enum Priority {
    #[default]
    Auto,
    Left,
    Right,
}

#[derive(Default)]
pub struct Responsive {
    auto_left: bool,
    auto_right: bool,
    priority: Priority,
    last: Option<Plan>,
}

impl Responsive {
    /// The panels the user has open, with any the window is too narrow for.
    pub fn wanted(&self, s: &AppState) -> (bool, bool) {
        (
            self.auto_left || s.left_open,
            self.auto_right || s.right_open,
        )
    }

    pub fn prepare(&mut self, s: &mut AppState, available: f32) -> (Plan, bool) {
        if std::mem::take(&mut s.widths_dirty) {
            *self = Self::default();
        }
        let ws = s
            .selected_workspace
            .as_deref()
            .filter(|id| s.view == View::Workspace && !s.is_archived(id));
        let doc = ws
            .and_then(|id| s.documents.pane_for(id))
            .map(|_| s.documents.pane_width);
        let want_left = self.auto_left || s.left_open;
        let want_right = self.auto_right || s.right_open;
        if self.auto_left && s.left_open {
            self.priority = Priority::Left;
        }
        if self.auto_right && s.right_open {
            self.priority = Priority::Right;
        }
        if !want_left && self.priority == Priority::Left
            || !want_right && self.priority == Priority::Right
        {
            self.priority = Priority::Auto;
        }
        let plan = fit(
            available,
            want_left.then_some(s.sidebar_width),
            (want_right && ws.is_some()).then_some(s.right_sidebar_width),
            doc,
            self.priority,
        );
        self.auto_left = want_left && plan.left == 0.0;
        self.auto_right = want_right && plan.right == 0.0 && ws.is_some();
        s.left_open = want_left && !self.auto_left;
        s.right_open = want_right && !self.auto_right;
        if !self.auto_left && !self.auto_right && available >= CENTER + RAIL * 2.0 {
            self.priority = Priority::Auto;
        }
        let changed = self.last.replace(plan) != Some(plan);
        (plan, changed)
    }
}

fn fit(
    width: f32,
    left: Option<f32>,
    right: Option<f32>,
    doc: Option<f32>,
    priority: Priority,
) -> Plan {
    // `computePaneLayout`: the document pane docks only where it and a 480px
    // centre fit beside the rails, else it covers the centre. The rails stay.
    if let Some(doc) = doc {
        let mut p = fit(width, left, right, None, priority);
        let shared = width - p.left - p.right;
        if shared < PANE_MIN + DOC_CENTER {
            p.reader_only = true;
        } else {
            p.doc = doc.clamp(PANE_MIN, PANE_MAX).min(shared - DOC_CENTER);
            p.doc_limit = (shared - DOC_CENTER).clamp(PANE_MIN, PANE_MAX);
        }
        return p;
    }
    let mut p = Plan::default();
    let floor = |v: f32| v.min(RAIL);
    let mut left = left.unwrap_or(0.0);
    let mut right = right.unwrap_or(0.0);
    let mut center = CENTER;
    // First remove extra width, then fold the secondary rail. On a small
    // window the most recently requested sidebar wins, even at large zoom.
    if width - center < floor(left) + floor(right) {
        if priority == Priority::Right && right > 0.0 {
            left = 0.0;
        } else if left > 0.0 {
            right = 0.0;
        }
    }
    if width - center < floor(left) + floor(right) {
        if priority == Priority::Auto || width < COMPACT + WIDTH_MIN {
            left = 0.0;
            right = 0.0;
        } else {
            center = COMPACT;
        }
    }
    let budget = (width - center).max(0.0);
    let min_left = floor(left);
    let min_right = floor(right);
    let total = left + right;
    if total > budget {
        let spare = (budget - min_left - min_right).max(0.0);
        let extra = (total - min_left - min_right).max(1.0);
        let share = (spare / extra).min(1.0);
        left = min_left + ((left - min_left) * share).floor();
        right = min_right + ((right - min_right) * share).floor();
    }
    // If even the normal rail minimum cannot fit, the last explicit toggle
    // may still open a single compact rail beside a usable center.
    p.left = left.min(budget).max(0.0);
    p.right = right.min(budget - p.left).max(0.0);
    p.left_limit = (budget - p.right).clamp(WIDTH_MIN, WIDTH_MAX);
    p.right_limit = (budget - p.left).clamp(WIDTH_MIN, WIDTH_MAX);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_keeps_the_right_panel_preference_but_reserves_no_space() {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            right_open: true,
            workspaces: vec![crate::state::tests_support::workspace("w")],
            ..Default::default()
        };
        let mut responsive = Responsive::default();
        let wide = responsive.prepare(&mut s, 1300.).0;
        assert!(wide.right > 0.);
        s.workspaces[0].status = claudette::model::WorkspaceStatus::Archived;
        let archived = responsive.prepare(&mut s, 1300.).0;
        assert_eq!(archived.right, 0.);
        assert!(s.right_open);
        s.workspaces[0].status = claudette::model::WorkspaceStatus::Active;
        assert_eq!(responsive.prepare(&mut s, 1300.).0, wide);
    }

    #[test]
    fn narrow_wide_round_trip_preserves_requested_widths() {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            right_open: true,
            ..Default::default()
        };
        let mut responsive = Responsive::default();
        let original = (s.sidebar_width, s.right_sidebar_width);
        for width in [1300.0, 870.0, 760.0, 601.0, 480.0, 700.0, 1300.0] {
            let (plan, _) = responsive.prepare(&mut s, width);
            assert!(
                width - plan.left - plan.right >= CENTER,
                "{plan:?} at {width}"
            );
            assert_eq!(original, (s.sidebar_width, s.right_sidebar_width));
            if width == 1300.0 {
                assert_eq!((plan.left, plan.right), original);
            }
        }
    }

    #[test]
    fn explicit_toggle_wins_when_only_one_rail_fits() {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            right_open: true,
            ..Default::default()
        };
        let mut responsive = Responsive::default();
        responsive.prepare(&mut s, 640.0);
        assert!(s.left_open && !s.right_open);
        s.right_open = true;
        responsive.prepare(&mut s, 640.0);
        assert!(!s.left_open && s.right_open);
        s.right_open = false;
        responsive.prepare(&mut s, 1250.0);
        assert!(s.left_open && !s.right_open);
    }

    #[test]
    fn a_document_docks_only_beside_a_480px_centre_and_keeps_the_rails() {
        let full = fit(820., Some(260.), None, Some(560.), Priority::Auto);
        assert!(full.reader_only);
        assert_eq!((full.left, full.doc), (260., 0.));
        let side = fit(1200., Some(260.), None, Some(560.), Priority::Auto);
        assert_eq!((side.left, side.doc, side.reader_only), (260., 460., false));
    }

    #[test]
    fn preserve_readable_center_with_oversized_sidebars_and_documents() {
        for available in (440..1700).step_by(5) {
            let width = available as f32;
            for priority in [Priority::Auto, Priority::Left, Priority::Right] {
                let p = fit(width, Some(590.0), Some(530.0), Some(810.0), priority);
                assert!(
                    width - p.left - p.right - p.doc >= COMPACT,
                    "{p:?} at {width}"
                );
                assert!(p.doc >= PANE_MIN || p.reader_only);
                assert!(p.left == 0.0 || p.left >= WIDTH_MIN);
                assert!(p.right == 0.0 || p.right >= WIDTH_MIN);
            }
        }
    }
}
