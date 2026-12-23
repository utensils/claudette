//! Storage's pure parts: `formatBytes`, the checkpoint-retention parse, and
//! folding stats + orphans into the unified per-repo cards

use std::collections::HashMap;

use claudette::model::{Repository, Workspace, WorkspaceStatus};

use crate::backend::settings::workspace::{
    OrphanedWorktree, RepoStorageStats, WorkspaceStorageEntry,
};

pub const DEFAULT_RETENTION: i64 = 50;
pub const MIN_RETENTION: i64 = 1;
pub const MAX_RETENTION: i64 = 1000;

/// Binary units, one decimal, trailing `.0` dropped.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64 / 1024.0;
    let mut i = 0;
    while value >= 1024.0 && i < units.len() - 1 {
        value /= 1024.0;
        i += 1;
    }
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0} {}", units[i])
    } else {
        format!("{rounded:.1} {}", units[i])
    }
}

/// `parseStrictInteger`: `^[0-9]+$` only (what the backend's `usize` parse
/// accepts).
pub fn parse_strict_integer(raw: &str) -> Option<i64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

/// The stored retention as the page shows it: strict parse, clamped,
/// default when unset or invalid.
pub fn stored_retention(raw: Option<&str>) -> i64 {
    raw.and_then(parse_strict_integer)
        .map(|n| n.clamp(MIN_RETENTION, MAX_RETENTION))
        .unwrap_or(DEFAULT_RETENTION)
}

/// One `UnifiedRepoCard`.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub key: String,
    pub display_name: String,
    /// `(id, icon)` for a registered repository; `None` for an unknown slug.
    pub repo: Option<(String, Option<String>)>,
    pub archived_count: usize,
    pub active_bytes: u64,
    pub archived_bytes: u64,
    pub orphaned_bytes: u64,
    pub total_bytes: u64,
    pub workspaces: Vec<WorkspaceStorageEntry>,
    pub orphans: Vec<OrphanedWorktree>,
}

/// Unknown-slug cards first, then repositories, each by total size desc
/// (stable for ties, like `Array.prototype.sort`).
pub fn build_cards(
    repos: &[Repository],
    workspaces: &[Workspace],
    stats: &[RepoStorageStats],
    orphans: &[OrphanedWorktree],
) -> Vec<Card> {
    let by_id: HashMap<&str, &RepoStorageStats> = stats
        .iter()
        .map(|s| (s.repository_id.as_str(), s))
        .collect();
    let mut archived: HashMap<&str, usize> = HashMap::new();
    for ws in workspaces
        .iter()
        .filter(|w| w.status == WorkspaceStatus::Archived)
    {
        *archived.entry(ws.repository_id.as_str()).or_default() += 1;
    }
    let mut matched: HashMap<&str, Vec<OrphanedWorktree>> = HashMap::new();
    let mut unknown: Vec<(String, Vec<OrphanedWorktree>)> = Vec::new();
    for o in orphans {
        if o.inferred_repo_name.is_some() {
            matched
                .entry(o.inferred_repo_slug.as_str())
                .or_default()
                .push(o.clone());
        } else if let Some((_, list)) = unknown.iter_mut().find(|(s, _)| *s == o.inferred_repo_slug)
        {
            list.push(o.clone());
        } else {
            unknown.push((o.inferred_repo_slug.clone(), vec![o.clone()]));
        }
    }
    let mut known: Vec<Card> = repos
        .iter()
        .map(|r| {
            let s = by_id.get(r.id.as_str());
            let orphans = matched.remove(r.path_slug.as_str()).unwrap_or_default();
            let orphaned_bytes: u64 = orphans.iter().map(|o| o.size_bytes).sum();
            Card {
                key: format!("repo:{}", r.id),
                display_name: r.name.clone(),
                repo: Some((r.id.clone(), r.icon.clone())),
                archived_count: archived.get(r.id.as_str()).copied().unwrap_or(0),
                active_bytes: s.map_or(0, |s| s.active_bytes),
                archived_bytes: s.map_or(0, |s| s.archived_bytes),
                orphaned_bytes,
                total_bytes: s.map_or(0, |s| s.total_bytes) + orphaned_bytes,
                workspaces: s.map(|s| s.workspaces.clone()).unwrap_or_default(),
                orphans,
            }
        })
        .collect();
    let mut unknown: Vec<Card> = unknown
        .into_iter()
        .map(|(slug, orphans)| {
            let bytes: u64 = orphans.iter().map(|o| o.size_bytes).sum();
            Card {
                key: format!("unknown:{slug}"),
                display_name: slug,
                repo: None,
                archived_count: 0,
                active_bytes: 0,
                archived_bytes: 0,
                orphaned_bytes: bytes,
                total_bytes: bytes,
                workspaces: Vec::new(),
                orphans,
            }
        })
        .collect();
    unknown.sort_by_key(|c| std::cmp::Reverse(c.total_bytes));
    known.sort_by_key(|c| std::cmp::Reverse(c.total_bytes));
    unknown.extend(known);
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_bytes_matches_the_react_helper() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(10 * 1024 * 1024), "10 MiB");
        assert_eq!(format_bytes(1024 * 1024 - 1), "1024 KiB");
        assert_eq!(
            format_bytes(3 * 1024 * 1024 * 1024 + 300 * 1024 * 1024),
            "3.3 GiB"
        );
        assert_eq!(format_bytes(5 * 1024u64.pow(5)), "5120 TiB");
    }

    #[test]
    fn retention_parse_is_strict_and_clamped() {
        assert_eq!(parse_strict_integer("60"), Some(60));
        for bad in ["", " 60", "1e2", "-1", "6.0", "+5"] {
            assert_eq!(parse_strict_integer(bad), None, "{bad}");
        }
        assert_eq!(stored_retention(None), 50);
        assert_eq!(stored_retention(Some("0")), 1);
        assert_eq!(stored_retention(Some("5000")), 1000);
        assert_eq!(stored_retention(Some("x")), 50);
    }

    fn repo(id: &str, slug: &str) -> Repository {
        Repository {
            id: id.into(),
            path: format!("/r/{id}"),
            name: format!("Repo {id}"),
            path_slug: slug.into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        }
    }

    fn orphan(path: &str, slug: &str, named: bool, size: u64) -> OrphanedWorktree {
        OrphanedWorktree {
            path: path.into(),
            size_bytes: size,
            inferred_repo_slug: slug.into(),
            inferred_repo_name: named.then(|| "x".into()),
        }
    }

    #[test]
    fn cards_nest_orphans_and_put_unknown_slugs_first() {
        let repos = [repo("a", "slug-a"), repo("b", "slug-b")];
        let stats = [RepoStorageStats {
            repository_id: "a".into(),
            active_bytes: 10,
            archived_bytes: 5,
            total_bytes: 15,
            workspaces: Vec::new(),
        }];
        let orphans = [
            orphan("/w/slug-b/x", "slug-b", true, 100),
            orphan("/w/dead/1", "dead", false, 1),
            orphan("/w/dead/2", "dead", false, 2),
            orphan("/w/zombie/1", "zombie", false, 50),
        ];
        let cards = build_cards(&repos, &[], &stats, &orphans);
        let keys: Vec<&str> = cards.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["unknown:zombie", "unknown:dead", "repo:b", "repo:a"]);
        assert_eq!(cards[1].orphans.len(), 2);
        assert_eq!(cards[1].total_bytes, 3);
        assert!(cards[1].repo.is_none());
        assert_eq!((cards[2].orphaned_bytes, cards[2].total_bytes), (100, 100));
        assert_eq!((cards[3].active_bytes, cards[3].total_bytes), (10, 15));
    }
}
