//! Pure helpers for the documents views, kept apart from
//! drawing so each rule has a direct test.

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use claudette::model::{Document, DocumentDecision, DocumentProvenance, DocumentStatus};

/// Narrowest a grid card gets, and the gap between cards.
pub const MIN_CARD_PX: f32 = 260.0;
pub const GRID_GAP_PX: f32 = 16.0;
/// Agent-written metadata is untrusted: cap what is drawn.
pub const MAX_META_TEXT: usize = 60;

pub fn status_label(s: DocumentStatus) -> &'static str {
    match s {
        DocumentStatus::Draft => crate::i18n::t("documents", "lifecycle.status_draft"),
        DocumentStatus::InReview => crate::i18n::t("documents", "lifecycle.status_in_review"),
        DocumentStatus::Accepted => crate::i18n::t("documents", "lifecycle.status_accepted"),
        DocumentStatus::Superseded => crate::i18n::t("documents", "lifecycle.status_superseded"),
    }
}

/// Display names for the harness values the core stores.
pub fn harness_label(h: &str) -> String {
    match h {
        "claude_code" => "Claude Code",
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "copilot" => "Copilot",
        "CLI" => "CLI",
        other => other,
    }
    .to_string()
}

/// "repository / workspace" from the names recorded at write time.
pub fn provenance_label(p: &DocumentProvenance) -> String {
    [p.repository_name.as_deref(), p.workspace_name.as_deref()]
        .into_iter()
        .flatten()
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// How many grid columns fit (`gridColumns`).
pub fn grid_columns(width: f32, min_card: f32, gap: f32) -> usize {
    if width <= 0.0 {
        return 1;
    }
    (((width + gap) / (min_card + gap)).floor() as usize).max(1)
}

pub(super) fn parse_ts(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts)
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S")
                .ok()
                .map(|n| Utc.from_utc_datetime(&n))
        })
}

/// `formatTimeAgo`: `now`, `5m`, `3h`, `2d`, `1w`, `4mo`, `1y`.
pub fn time_ago(ts: &str, now: DateTime<Utc>) -> String {
    let Some(t) = parse_ts(ts) else {
        return String::new();
    };
    let seconds = ((now - t).num_milliseconds() as f64 / 1000.0).max(0.0);
    if seconds < 60.0 {
        return "now".into();
    }
    let minutes = seconds / 60.0;
    if minutes < 60.0 {
        return format!("{}m", minutes.round());
    }
    let hours = minutes / 60.0;
    if hours < 24.0 {
        return format!("{}h", hours.round());
    }
    let days = hours / 24.0;
    if days < 7.0 {
        return format!("{}d", days.round());
    }
    let weeks = days / 7.0;
    if weeks < 5.0 {
        return format!("{}w", weeks.round());
    }
    let months = days / 30.0;
    if months < 12.0 {
        return format!("{}mo", months.round());
    }
    format!("{}y", (days / 365.0).round())
}

/// `clipText`: whitespace folded, cut to `max` characters with an ellipsis.
pub fn clip(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        let mut s: String = flat.chars().take(max.saturating_sub(1)).collect();
        s.push('…');
        s
    } else {
        flat
    }
}

/// `canAccept`: offered only for the current version of a Draft or In
/// review document. The one place a document becomes Accepted.
pub fn can_accept(doc: &Document, shown: u32) -> bool {
    matches!(doc.status, DocumentStatus::Draft | DocumentStatus::InReview)
        && shown == doc.current_version
}

/// An agent or the CLI asked for acceptance and the user has not decided.
pub fn acceptance_proposed(doc: &Document) -> bool {
    doc.proposed_status == Some(DocumentStatus::Accepted)
        && matches!(doc.status, DocumentStatus::Draft | DocumentStatus::InReview)
}

/// Whether the status menu offers `to` for `doc` viewed at `shown`, and
/// why not when it doesn't. Mirrors the core's rules (`lifecycle.rs`) so
/// the menu never offers what the core refuses.
pub fn status_choice(doc: &Document, shown: u32, to: DocumentStatus) -> Result<(), &'static str> {
    use DocumentStatus::*;
    if to == doc.status {
        return Err("Current status");
    }
    match (doc.status, to) {
        (_, Superseded) => Err("Set when a document that replaces this one is accepted"),
        (Accepted, _) => Err("Accepted documents return to review when their content changes"),
        (Superseded, _) => Err("A superseded document's status cannot change"),
        (_, Accepted) if shown != doc.current_version => {
            Err("Only the latest version can be accepted")
        }
        _ => Ok(()),
    }
}

/// "Written by X · for Y" for the meta row.
pub fn meta_line(doc: &Document) -> String {
    let by = doc
        .author
        .clone()
        .filter(|a| !a.trim().is_empty())
        .or_else(|| doc.provenance.harness.as_deref().map(harness_label));
    let mut parts = Vec::new();
    if let Some(by) = by {
        parts.push(crate::i18n::tf(
            "documents",
            "lifecycle.written_by",
            &[("name", &(clip(&by, MAX_META_TEXT)))],
        ));
    }
    if let Some(a) = doc.audience.as_ref().filter(|a| !a.trim().is_empty()) {
        parts.push(crate::i18n::tf(
            "documents",
            "lifecycle.for",
            &[("name", &clip(a, MAX_META_TEXT))],
        ));
    }
    let mut shown: Vec<String> = doc
        .reviewers
        .iter()
        .map(|r| clip(r, MAX_META_TEXT))
        .filter(|r| !r.is_empty())
        .collect();
    if !shown.is_empty() {
        let more = shown.len().saturating_sub(4);
        shown.truncate(4);
        parts.push(if more > 0 {
            crate::i18n::tf(
                "documents",
                "lifecycle.reviewed_by_more",
                &[("names", &(shown.join(", "))), ("count", &(more))],
            )
        } else {
            crate::i18n::tf(
                "documents",
                "lifecycle.reviewed_by",
                &[("names", &(shown.join(", ")))],
            )
        });
    }
    parts.join(" · ")
}

/// `isSupersededDecision`.
pub fn decision_superseded(d: &DocumentDecision) -> bool {
    d.status == DocumentStatus::Superseded || d.superseded_by.is_some()
}

/// Counts for the status chips: `[all, draft, in-review, accepted,
/// superseded]` → `(label, status, count)`.
pub fn status_chips(counts: &[u64; 5]) -> Vec<(&'static str, Option<DocumentStatus>, u64)> {
    let mut out = vec![("All", None, counts[0])];
    for (i, s) in DocumentStatus::ALL.into_iter().enumerate() {
        out.push((status_label(s), Some(s), counts[i + 1]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(status: DocumentStatus, current: u32) -> Document {
        Document {
            id: "d".into(),
            title: "T".into(),
            description: String::new(),
            tags: vec![],
            current_version: current,
            pinned: false,
            archived: false,
            provenance: DocumentProvenance {
                harness: Some("claude_code".into()),
                ..Default::default()
            },
            created_at: String::new(),
            updated_at: String::new(),
            status,
            proposed_status: None,
            author: None,
            audience: None,
            reviewers: vec![],
            links: vec![],
            supersedes: None,
            superseded_by: None,
            accepted_at: None,
            accepted_version: None,
        }
    }

    #[test]
    fn time_ago_buckets() {
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 12, 0, 0).unwrap();
        let at = |secs: i64| (now - chrono::Duration::seconds(secs)).to_rfc3339();
        assert_eq!(time_ago(&at(5), now), "now");
        assert_eq!(time_ago(&at(5 * 60), now), "5m");
        assert_eq!(time_ago(&at(3 * 3600), now), "3h");
        assert_eq!(time_ago(&at(2 * 86400), now), "2d");
        assert_eq!(time_ago(&at(14 * 86400), now), "2w");
        assert_eq!(time_ago(&at(90 * 86400), now), "3mo");
        assert_eq!(time_ago(&at(800 * 86400), now), "2y");
        assert_eq!(time_ago("2026-12-19 11:00:00", now), "1h");
        assert_eq!(time_ago("garbage", now), "");
    }

    #[test]
    fn labels_and_grid() {
        assert_eq!(harness_label("claude_code"), "Claude Code");
        assert_eq!(harness_label("custom"), "custom");
        let p = DocumentProvenance {
            repository_name: Some("claudette".into()),
            workspace_name: Some("docs-pane".into()),
            ..Default::default()
        };
        assert_eq!(provenance_label(&p), "claudette / docs-pane");
        assert_eq!(provenance_label(&DocumentProvenance::default()), "");
        assert_eq!(grid_columns(0.0, MIN_CARD_PX, GRID_GAP_PX), 1);
        assert_eq!(grid_columns(259.0, MIN_CARD_PX, GRID_GAP_PX), 1);
        assert_eq!(grid_columns(536.0, MIN_CARD_PX, GRID_GAP_PX), 2);
        assert_eq!(grid_columns(1100.0, MIN_CARD_PX, GRID_GAP_PX), 4);
        assert_eq!(grid_columns(1000.0, MIN_CARD_PX, GRID_GAP_PX), 3);
        assert_eq!(clip("a   b\nc", 60), "a b c");
        assert_eq!(clip("abcdef", 4), "abc…");
    }

    #[test]
    fn status_menu_follows_the_core_rules() {
        use DocumentStatus::*;
        let draft = doc(Draft, 3);
        assert!(status_choice(&draft, 3, InReview).is_ok());
        assert!(status_choice(&draft, 3, Accepted).is_ok());
        assert!(status_choice(&draft, 2, Accepted).is_err(), "older version");
        assert!(status_choice(&draft, 3, Superseded).is_err());
        assert!(status_choice(&draft, 3, Draft).is_err());
        let accepted = doc(Accepted, 3);
        assert!(status_choice(&accepted, 3, Draft).is_err());
        assert!(status_choice(&accepted, 3, InReview).is_err());
        let gone = doc(Superseded, 1);
        assert!(status_choice(&gone, 1, Draft).is_err());
        assert!(can_accept(&draft, 3));
        assert!(!can_accept(&draft, 2));
        assert!(!can_accept(&accepted, 3));
    }

    #[test]
    fn meta_line_and_proposal() {
        let mut d = doc(DocumentStatus::InReview, 1);
        assert_eq!(meta_line(&d), "Written by Claude Code");
        d.audience = Some("the team".into());
        d.reviewers = (1..=6).map(|i| format!("r{i}")).collect();
        assert_eq!(
            meta_line(&d),
            "Written by Claude Code · for the team · reviewed by r1, r2, r3, r4 and 2 more"
        );
        assert!(!acceptance_proposed(&d));
        d.proposed_status = Some(DocumentStatus::Accepted);
        assert!(acceptance_proposed(&d));
    }

    #[test]
    fn chips_are_in_lifecycle_order() {
        let chips = status_chips(&[9, 4, 3, 1, 1]);
        assert_eq!(
            chips.iter().map(|c| (c.0, c.2)).collect::<Vec<_>>(),
            vec![
                ("All", 9),
                ("Draft", 4),
                ("In review", 3),
                ("Accepted", 1),
                ("Superseded", 1)
            ]
        );
    }
}
