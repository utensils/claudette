//! Search scoring for the command palette and file finder: path ranking
//! and the palette's tiered scoring for commands.

/// Score `candidate` against `query` (case-insensitive subsequence). Higher
/// is better; `None` means no match. Rewards contiguous runs, word starts,
/// and matches in the final path segment.
pub fn score(query: &str, candidate: &str) -> Option<i32> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    let c: Vec<char> = candidate.chars().collect();
    let lower: Vec<char> = c.iter().flat_map(|ch| ch.to_lowercase()).collect();
    if lower.len() != c.len() {
        // Non 1:1 lowercase mapping; fall back to a plain contains check.
        return candidate
            .to_lowercase()
            .contains(&query.to_lowercase())
            .then_some(1);
    }
    let last_sep = c
        .iter()
        .rposition(|ch| *ch == '/' || *ch == '\\')
        .map(|p| p + 1)
        .unwrap_or(0);
    let mut score = 0i32;
    let mut qi = 0;
    let mut prev_match: Option<usize> = None;
    for (i, ch) in lower.iter().enumerate() {
        if qi < q.len() && *ch == q[qi] {
            let mut s = 1;
            if prev_match == Some(i.wrapping_sub(1)) {
                s += 5;
            }
            let boundary = i == 0
                || matches!(c[i - 1], '/' | '\\' | '-' | '_' | ' ' | '.')
                || (c[i].is_uppercase() && c[i - 1].is_lowercase());
            if boundary {
                s += 8;
            }
            if i >= last_sep {
                s += 2;
            }
            score += s;
            prev_match = Some(i);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    // Prefer shorter candidates on ties.
    Some(score * 16 - c.len() as i32)
}

/// Rank paths: a match in
/// the file name outweighs any match spread over the directories.
pub fn rank<T, F: Fn(&T) -> &str>(
    query: &str,
    items: impl IntoIterator<Item = T>,
    key: F,
    limit: usize,
) -> Vec<T> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(lower)
        .collect();
    let mut scored: Vec<(f64, T)> = items
        .into_iter()
        .filter_map(|item| path_score(&q, key(&item)).map(|s| (s, item)))
        .collect();
    let order =
        |a: &(f64, T), b: &(f64, T)| b.0.total_cmp(&a.0).then_with(|| key(&a.1).cmp(key(&b.1)));
    if scored.len() > limit && limit > 0 {
        scored.select_nth_unstable_by(limit - 1, order);
    }
    scored.truncate(limit);
    scored.sort_by(order);
    scored.into_iter().map(|(_, t)| t).collect()
}

/// One char per char, so indices stay aligned with the original.
fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn path_score(q: &[char], path: &str) -> Option<f64> {
    let chars: Vec<char> = path.chars().collect();
    let low: Vec<char> = chars.iter().map(|&c| lower(c)).collect();
    let base = chars.iter().rposition(|c| *c == '/').map_or(0, |i| i + 1);
    let name = segment_score(q, &low[base..], &chars, base);
    let full = segment_score(q, &low, &chars, 0);
    if name.is_none() && full.is_none() {
        return None;
    }
    let name = name.map_or(0.0, |s| 550.0 + f64::from(s) * 1.8);
    Some(name + f64::from(full.unwrap_or(0)) - chars.len() as f64 * 0.6)
}

/// A greedy subsequence match with bonuses for exact and
/// prefix hits, word boundaries and runs. `offset` is where `target` starts
/// in `path`.
fn segment_score(q: &[char], target: &[char], path: &[char], offset: usize) -> Option<i32> {
    let mut score = 1_000;
    let mut previous: Option<usize> = None;
    let mut first = 0;
    let mut from = 0;
    for &c in q {
        let at = from + target[from..].iter().position(|&t| t == c)?;
        match previous {
            None => first = at,
            Some(p) if at == p + 1 => score += 70,
            Some(p) => score -= ((at - p - 1) as i32 * 18).min(280),
        }
        let i = at + offset;
        if i == 0 || matches!(path[i - 1], '/' | '-' | '_' | '.' | ' ') {
            score += 90 + 45;
        } else if path[i - 1].is_ascii_lowercase() && path[i].is_ascii_uppercase() {
            score += 90 + 35;
        }
        previous = Some(at);
        from = at + 1;
    }
    if target == q {
        score += 12_000;
    }
    if first == 0 && !q.is_empty() {
        score += 4_000;
    }
    Some(score - first as i32 * 2)
}

/// Rank a command by where the
/// query appears. Exact name 100, name prefix 80, word prefix 60, name
/// substring 40, description 20, keyword 10, otherwise 0 (no match).
/// Case-insensitive; the query is used as typed, not trimmed.
pub fn score_command<S: AsRef<str>>(
    name: &str,
    description: Option<&str>,
    keywords: &[S],
    query: &str,
) -> u32 {
    let n = name.to_lowercase();
    let q = query.to_lowercase();
    if n == q {
        100
    } else if n.starts_with(&q) {
        80
    } else if n.split_whitespace().any(|w| w.starts_with(&q)) {
        60
    } else if n.contains(&q) {
        40
    } else if description.is_some_and(|d| d.to_lowercase().contains(&q)) {
        20
    } else if keywords
        .iter()
        .any(|k| k.as_ref().to_lowercase().contains(&q))
    {
        10
    } else {
        0
    }
}

/// Filter and order `items` the way the palette does: keep scores > 0,
/// best first, ties in their original order (a stable sort).
pub fn rank_commands<T>(items: Vec<T>, query: &str, score: impl Fn(&T, &str) -> u32) -> Vec<T> {
    let mut scored: Vec<(u32, T)> = items
        .into_iter()
        .map(|item| (score(&item, query), item))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    scored.into_iter().map(|(_, t)| t).collect()
}

/// Char indices of `candidate` that a greedy, case-insensitive subsequence
/// match of `query` lands on (whitespace in the query is ignored). Empty
/// when the query is empty or does not match.
pub fn match_positions(query: &str, candidate: &str) -> Vec<usize> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(q.len());
    let mut qi = 0;
    for (i, ch) in candidate.chars().enumerate() {
        if qi < q.len() && ch.to_lowercase().eq(std::iter::once(q[qi])) {
            out.push(i);
            qi += 1;
        }
    }
    if qi < q.len() { Vec::new() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_and_ranking() {
        assert!(score("abc", "a_b_c").is_some());
        assert!(score("abd", "abc").is_none());
        assert_eq!(score("", "x"), Some(0));
        let files = ["src/ui/markdown.rs", "src/main.rs", "docs/mainframe.md"];
        let ranked = rank("main", files.iter().copied(), |s| s, 10);
        assert_eq!(ranked[0], "src/main.rs");
        let ranked = rank("mdrs", files.iter().copied(), |s| s, 10);
        assert_eq!(ranked, vec!["src/ui/markdown.rs"]);
    }

    // The file name wins over the path.
    #[test]
    fn file_names_rank_before_directory_matches() {
        let files = [
            "app/user/index.ts",
            "src/components/AdminUserCard.tsx",
            "docs/super.md",
            "lib/user.rs",
        ];
        let ranked = rank("user", files.iter().copied(), |s| s, 10);
        assert_eq!(ranked, [files[3], files[1], files[0]]);
        assert_eq!(rank("user", files.iter().copied(), |s| s, 2), ranked[..2]);
    }

    #[test]
    fn word_starts_beat_scattered_matches() {
        let a = score("nw", "New workspace").unwrap();
        let b = score("nw", "unwrap").unwrap();
        assert!(a > b);
    }

    // Command ranking tiers.
    #[test]
    fn score_command_tiers() {
        let none: [&str; 0] = [];
        assert_eq!(score_command("Stop Agent", None, &none, "stop agent"), 100);
        assert_eq!(score_command("Stop Agent", None, &none, "stop"), 80);
        assert_eq!(score_command("Change Theme", None, &none, "the"), 60);
        assert_eq!(score_command("Gather", None, &none, "the"), 40);
        assert_eq!(
            score_command(
                "Stop Agent",
                Some("Kill the running agent process"),
                &none,
                "kill"
            ),
            20
        );
        assert_eq!(
            score_command("Stop Agent", None, &["halt", "cancel"], "cancel"),
            10
        );
        assert_eq!(
            score_command("Stop Agent", Some("Kill the process"), &none, "xyz"),
            0
        );
    }

    #[test]
    fn score_command_ranks_theme_above_stop_and_ignores_case() {
        let none: [&str; 0] = [];
        let theme = score_command("Change Theme", Some("12 themes available"), &none, "the");
        let stop = score_command(
            "Stop Agent",
            Some("Kill the running agent process"),
            &none,
            "the",
        );
        assert!(theme > stop);
        assert_eq!(score_command("Change Theme", None, &none, "THE"), 60);
        assert_eq!(score_command("CHANGE THEME", None, &none, "the"), 60);
    }

    #[test]
    fn rank_commands_is_stable_and_drops_misses() {
        let items = vec!["Zoom In", "Zoom Out", "Toggle Sidebar", "Reset Zoom"];
        let none: [&str; 0] = [];
        let ranked = rank_commands(items, "zoom", |n, q| score_command(n, None, &none, q));
        assert_eq!(ranked, vec!["Zoom In", "Zoom Out", "Reset Zoom"]);
    }

    #[test]
    fn match_positions_are_greedy_subsequence() {
        assert_eq!(match_positions("mrs", "main.rs"), vec![0, 5, 6]);
        assert_eq!(match_positions("M R", "main.rs"), vec![0, 5]);
        assert!(match_positions("zz", "main.rs").is_empty());
        assert!(match_positions("", "main.rs").is_empty());
    }
}
