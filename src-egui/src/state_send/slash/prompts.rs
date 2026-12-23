//! Seed text for the native slash commands. Keep user guidance and
//! repository details outside the shared templates.
use super::AppState;

fn context(s: &AppState, ws: &str, init: bool) -> String {
    let Some(w) = s.workspace(ws) else {
        return String::new();
    };
    let repo = s.repos.iter().find(|r| r.id == w.repository_id);
    let mut lines = Vec::new();
    if let Some(repo) = repo {
        lines.push(format!("- Repository: {}", repo.name));
        lines.push(format!("- Repository path: {}", repo.path));
    }
    if let Some(path) = &w.worktree_path {
        lines.push(format!("- Worktree: {path}"));
    }
    lines.push(format!("- Current branch: {}", w.branch_name));
    let base = s
        .base_branches
        .get(&w.repository_id)
        .filter(|x| !x.is_empty())
        .map(String::as_str)
        .or_else(|| repo.and_then(|r| r.base_branch.as_deref()));
    if let Some(base) = base {
        let hint = if init {
            "hint"
        } else {
            "hint only — not guaranteed to be this branch's review base"
        };
        lines.push(format!("- Repo default branch ({hint}): {base}"));
    }
    lines.join("\n")
}

pub(super) fn expand(s: &AppState, ws: &str, name: &str, args: &str) -> String {
    let template = match name {
        "review" => include_str!("prompts/review.txt"),
        "security-review" => include_str!("prompts/security-review.txt"),
        "pr-comments" => include_str!("prompts/pr-comments.txt"),
        "init" => include_str!("prompts/init.txt"),
        _ => unreachable!("unknown prompt expansion"),
    }
    .trim_end();
    let details = context(s, ws, name == "init");
    let mut result = if name == "init" {
        if details.is_empty() {
            template.into()
        } else {
            format!("{template}\n\nWorkspace context:\n{details}")
        }
    } else {
        let mut header="You are reviewing work inside a Claudette workspace. Ground your review in this context:".to_owned();
        if !details.is_empty() {
            header.push('\n');
            header.push_str(&details);
        }
        let seed = template.replace(
            "{review_base}",
            include_str!("prompts/review-base.txt").trim_end(),
        );
        format!("{header}\n\n{seed}")
    };
    if !args.is_empty() {
        result.push_str("\n\nAdditional guidance from user: ");
        result.push_str(args);
    }
    result
}
