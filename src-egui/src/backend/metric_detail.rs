//! Dashboard metric detail reads (`claudette::metrics::metric_detail`) and
//! the Usage panel's per-model breakdown
//! (`turn_usage_metrics::usage_breakdown`). Both are local SQLite reads.

use std::path::Path;

use claudette::metrics::{MetricDetailError, MetricsRange};
use claudette::model::usage_breakdown::{UsageBreakdown, UsageRange};
use claudette::model::{MetricDetail, MetricKind, MetricSplit};

use super::{Event, Worker};

#[derive(Debug, Clone)]
pub enum MetricCmd {
    Workspace {
        req: u64,
        id: String,
    },
    Analytics {
        req: u64,
        range: MetricsRange,
        ids: Vec<String>,
    },
    /// One metric's drill-down. `range: None` is all time.
    Load {
        req: u64,
        kind: MetricKind,
        range: Option<MetricsRange>,
        split: MetricSplit,
    },
    /// The Usage panel's "Usage by model" list.
    Breakdown {
        req: u64,
        range: UsageRange,
    },
}

/// What a detail read answered.
#[derive(Debug, Clone)]
pub enum DetailResult {
    Ready(Box<MetricDetail>),
    /// The core has no query for this metric yet (cost, tokens).
    NotAvailable,
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum MetricUpdate {
    Workspace {
        req: u64,
        totals: Option<claudette::metrics::WorkspaceUsageTotals>,
    },
    Analytics {
        req: u64,
        costs: std::collections::HashMap<String, f64>,
        totals: std::collections::HashMap<String, claudette::model::WorkspaceMetrics>,
        result: Result<Box<claudette::model::AnalyticsMetrics>, String>,
    },
    Detail {
        req: u64,
        result: DetailResult,
    },
    Breakdown {
        req: u64,
        result: Result<UsageBreakdown, String>,
    },
}

/// The Usage panel's breakdown state, owned by `UsageState`.
#[derive(Debug, Clone)]
pub struct BreakdownState {
    /// Starts at 7 days.
    pub range: UsageRange,
    /// Latest request id; older answers are dropped.
    pub req: u64,
    pub rows: Option<Vec<claudette::model::usage_breakdown::UsageBreakdownRow>>,
    pub error: Option<String>,
}

impl Default for BreakdownState {
    fn default() -> Self {
        Self {
            range: UsageRange::Week,
            req: 0,
            rows: None,
            error: None,
        }
    }
}

impl BreakdownState {
    /// The command for a fresh read of the current range.
    pub fn request(&mut self) -> MetricCmd {
        self.req += 1;
        MetricCmd::Breakdown {
            req: self.req,
            range: self.range,
        }
    }

    /// Apply an answer unless a newer request superseded it.
    pub fn apply(&mut self, req: u64, result: Result<UsageBreakdown, String>) {
        if req != self.req {
            return;
        }
        match result {
            Ok(b) => {
                self.rows = Some(b.rows);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }
}

/// `get_metric_detail`, with "not available" kept apart from failures.
pub fn read_detail(
    db_path: &Path,
    kind: MetricKind,
    range: Option<MetricsRange>,
    split: MetricSplit,
) -> DetailResult {
    match claudette::metrics::metric_detail(db_path, kind, range, Some(split)) {
        Ok(d) => DetailResult::Ready(Box::new(d)),
        Err(MetricDetailError::NotAvailable(_)) => DetailResult::NotAvailable,
        Err(e) => DetailResult::Failed(e.to_string()),
    }
}

pub fn read_breakdown(db_path: &Path, range: UsageRange) -> Result<UsageBreakdown, String> {
    claudette::usage::turn_usage_metrics::usage_breakdown(db_path, range).map_err(|e| e.to_string())
}

pub async fn dispatch(w: &Worker, cmd: MetricCmd) {
    let path = w.db_path.clone();
    let update = crate::backend::blocking(move || match cmd {
        MetricCmd::Workspace { req, id } => MetricUpdate::Workspace {
            req,
            totals: claudette::metrics::workspace_usage_totals(
                &path,
                std::slice::from_ref(&id),
                None,
            )
            .ok()
            .and_then(|mut totals| totals.remove(&id)),
        },
        MetricCmd::Analytics { req, range, ids } => MetricUpdate::Analytics {
            // Card activity is all-time, only the cost follows the range.
            totals: claudette::metrics::workspace_metrics_batch(&path, &ids).unwrap_or_default(),
            costs: claudette::metrics::workspace_usage_totals(&path, &ids, Some(range))
                .unwrap_or_default()
                .into_iter()
                .map(|(id, row)| (id, row.cost_usd))
                .collect(),
            req,
            result: claudette::metrics::analytics_metrics_in_range(&path, Some(range))
                .map(Box::new)
                .map_err(|e| e.to_string()),
        },
        MetricCmd::Load {
            req,
            kind,
            range,
            split,
        } => MetricUpdate::Detail {
            req,
            result: read_detail(&path, kind, range, split),
        },
        MetricCmd::Breakdown { req, range } => MetricUpdate::Breakdown {
            req,
            result: read_breakdown(&path, range),
        },
    })
    .await;
    match update {
        Ok(u) => w.emitter.emit(Event::MetricDetail(Box::new(u))),
        Err(e) => tracing::warn!(target: "claudette::egui", error = %e, "metric read panicked"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::db::Database;
    use claudette::model::turn_usage::{CostSource, TurnUsage};

    struct Fixture {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        db: Database,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        Fixture {
            _dir: dir,
            path,
            db,
        }
    }

    fn exec(f: &Fixture, sql: &str) {
        rusqlite::Connection::open(&f.path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
    }

    fn seed(f: &Fixture) {
        exec(
            f,
            "INSERT INTO repositories (id, path, name, path_slug) VALUES ('r1', '/tmp/r1', 'shop', 'shop');
             INSERT INTO workspaces (id, repository_id, name, branch_name) VALUES ('w1', 'r1', 'alpha', 'alpha');
             INSERT INTO agent_sessions (id, workspace_id, repository_id, started_at, last_message_at, ended_at, turn_count, completed_ok)
               VALUES ('s1', 'w1', 'r1', datetime('now'), datetime('now'), datetime('now'), 3, 1),
                      ('s2', 'w1', 'r1', datetime('now'), datetime('now'), datetime('now'), 5, 0);
             INSERT INTO agent_commits (commit_hash, workspace_id, repository_id, session_id, additions, deletions, files_changed, committed_at)
               VALUES ('abc', 'w1', 'r1', 's1', 12, 3, 2, datetime('now'));",
        );
    }

    #[test]
    fn detail_reads_an_empty_database() {
        let f = fixture();
        for kind in [
            MetricKind::Sessions,
            MetricKind::Success,
            MetricKind::Commits,
            MetricKind::Churn,
        ] {
            let r = read_detail(
                &f.path,
                kind,
                Some(MetricsRange::SevenDays),
                MetricSplit::None,
            );
            assert!(matches!(r, DetailResult::Ready(_)), "{kind}: {r:?}");
        }
        // No per-turn query yet: an unavailable state, not an error.
        for kind in [MetricKind::Cost, MetricKind::Tokens] {
            let r = read_detail(&f.path, kind, None, MetricSplit::None);
            assert!(matches!(r, DetailResult::NotAvailable), "{kind}: {r:?}");
        }
        // A split the metric does not take is a failure the modal shows.
        let r = read_detail(&f.path, MetricKind::Sessions, None, MetricSplit::Workspace);
        assert!(matches!(r, DetailResult::Failed(_)));
    }

    #[test]
    fn every_split_the_modal_offers_is_one_the_core_takes() {
        let f = fixture();
        seed(&f);
        for kind in [
            MetricKind::Sessions,
            MetricKind::Success,
            MetricKind::Commits,
            MetricKind::Churn,
        ] {
            for (split, _) in crate::views::metrics_modal::model::split_options(kind) {
                let r = read_detail(&f.path, kind, None, split);
                assert!(matches!(r, DetailResult::Ready(_)), "{kind} by {split:?}");
            }
        }
    }

    #[test]
    fn detail_reads_seeded_sessions_and_commits() {
        let f = fixture();
        seed(&f);
        let DetailResult::Ready(d) = read_detail(
            &f.path,
            MetricKind::Success,
            Some(MetricsRange::SevenDays),
            MetricSplit::Repository,
        ) else {
            panic!("success detail failed");
        };
        let MetricDetail::Success(s) = *d else {
            panic!("wrong metric");
        };
        assert_eq!(s.average.ended, 2);
        assert_eq!(s.average.completed_ok, 1);
        assert_eq!(s.failed_sessions.rows.len(), 1);
        assert_eq!(s.repositories[0].name.as_deref(), Some("shop"));

        let DetailResult::Ready(d) = read_detail(
            &f.path,
            MetricKind::Churn,
            Some(MetricsRange::SevenDays),
            MetricSplit::None,
        ) else {
            panic!("churn detail failed");
        };
        let MetricDetail::Churn(c) = *d else {
            panic!("wrong metric");
        };
        assert_eq!((c.total.additions, c.total.deletions), (12, 3));
        assert_eq!(c.commits.rows[0].workspace_name.as_deref(), Some("alpha"));
        assert_eq!(c.sessions.rows[0].agent_session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn breakdown_reads_turn_usage_by_model() {
        let f = fixture();
        assert!(
            read_breakdown(&f.path, UsageRange::Week)
                .unwrap()
                .rows
                .is_empty()
        );
        let created_at: String = rusqlite::Connection::open(&f.path)
            .unwrap()
            .query_row("SELECT datetime('now')", [], |r| r.get(0))
            .unwrap();
        f.db.upsert_turn_usage(&TurnUsage {
            message_id: "m1".into(),
            chat_session_id: "c1".into(),
            workspace_id: "w1".into(),
            repository_id: None,
            backend_id: None,
            backend_kind: Some("anthropic".into()),
            harness: Some("claude_code".into()),
            model: Some("claude-opus-5-5".into()),
            effort: None,
            input_tokens: Some(100),
            output_tokens: Some(50),
            cache_read_tokens: Some(0),
            cache_creation_tokens: Some(0),
            subagent_tokens: None,
            cost_usd: Some(0.25),
            cost_source: Some(CostSource::Reported),
            duration_ms: None,
            created_at,
        })
        .unwrap();
        let b = read_breakdown(&f.path, UsageRange::Day).unwrap();
        assert_eq!(b.rows.len(), 1);
        assert_eq!(b.rows[0].model, "claude-opus-5-5");
        assert_eq!(b.rows[0].turns, 1);
    }

    #[test]
    fn breakdown_state_drops_stale_answers() {
        let mut s = BreakdownState::default();
        let MetricCmd::Breakdown { req: first, .. } = s.request() else {
            unreachable!()
        };
        s.range = UsageRange::Month;
        let _ = s.request();
        s.apply(
            first,
            Ok(UsageBreakdown {
                range: UsageRange::Week,
                rows: vec![],
            }),
        );
        assert!(s.rows.is_none(), "an older range's answer is ignored");
        s.apply(s.req, Err("boom".into()));
        assert_eq!(s.error.as_deref(), Some("boom"));
    }
}
