//! Pinned prompts page rules (`promptSummary`, `mergePinnedPrompts`).

use std::collections::HashSet;

use claudette::model::PinnedPrompt;

use crate::backend::settings::agents::ops::PromptFields;

/// `MAX_PINNED_PROMPT_PILLS`.
pub const PILL_COUNT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Repo,
    Global,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub prompt: PinnedPrompt,
    pub scope: Scope,
    /// 1..=PILL_COUNT for a pill, 0 for "More", `None` when shadowed.
    pub slot: Option<usize>,
    pub shadowed: bool,
}

/// `buildPinnedList`: composer order (repository prompts, then globals not
/// shadowed by a same-named repository prompt), then the shadowed globals.
pub fn build_list(repo: &[PinnedPrompt], globals: &[PinnedPrompt], has_repo: bool) -> Vec<Entry> {
    let mut merged: Vec<(PinnedPrompt, Scope)> = Vec::new();
    if has_repo {
        let names: HashSet<&str> = repo.iter().map(|p| p.display_name.as_str()).collect();
        merged.extend(repo.iter().cloned().map(|p| (p, Scope::Repo)));
        merged.extend(
            globals
                .iter()
                .filter(|g| !names.contains(g.display_name.as_str()))
                .cloned()
                .map(|p| (p, Scope::Global)),
        );
    } else {
        merged.extend(globals.iter().cloned().map(|p| (p, Scope::Global)));
    }
    let shown: HashSet<i64> = merged.iter().map(|(p, _)| p.id).collect();
    let mut out: Vec<Entry> = merged
        .into_iter()
        .enumerate()
        .map(|(i, (prompt, scope))| Entry {
            prompt,
            scope,
            slot: Some(if i < PILL_COUNT { i + 1 } else { 0 }),
            shadowed: false,
        })
        .collect();
    if has_repo {
        for g in globals.iter().filter(|g| !shown.contains(&g.id)) {
            out.push(Entry {
                prompt: g.clone(),
                scope: Scope::Global,
                slot: None,
                shadowed: true,
            });
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    Repo,
    Global,
    More,
    Shadowed,
}

/// `headBefore`.
pub fn head_before(entries: &[Entry], i: usize, has_repo_scope: bool) -> Option<Head> {
    let e = &entries[i];
    let prev = i.checked_sub(1).map(|p| &entries[p]);
    if e.shadowed {
        return prev.filter(|p| !p.shadowed).map(|_| Head::Shadowed);
    }
    if e.slot == Some(0) && prev.is_none_or(|p| p.slot != Some(0)) {
        return Some(Head::More);
    }
    if !has_repo_scope {
        return None;
    }
    if prev.is_none_or(|p| p.scope != e.scope || p.shadowed) {
        return Some(match e.scope {
            Scope::Repo => Head::Repo,
            Scope::Global => Head::Global,
        });
    }
    None
}

/// `moveWithinScope`: the scope's ids after moving `id` to `to`.
pub fn move_within(ids: &[i64], id: i64, to: usize) -> Option<Vec<i64>> {
    let from = ids.iter().position(|x| *x == id)?;
    if to >= ids.len() || from == to {
        return None;
    }
    let mut next = ids.to_vec();
    let moved = next.remove(from);
    next.insert(to, moved);
    Some(next)
}

/// The scope's stored ids after moving `id` one visible step (`handleMove`):
/// shadowed globals never absorb the move.
pub fn step(entries: &[Entry], scope_ids: &[i64], id: i64, dir: i32) -> Option<Vec<i64>> {
    let entry = entries.iter().find(|e| e.prompt.id == id)?;
    let visible: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.scope == entry.scope && !e.shadowed)
        .collect();
    let pos = visible.iter().position(|e| e.prompt.id == id)? as i32 + dir;
    let neighbour = visible.get(usize::try_from(pos).ok()?)?;
    let to = scope_ids.iter().position(|x| *x == neighbour.prompt.id)?;
    move_within(scope_ids, id, to)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldError {
    NameRequired,
    NameUnique,
    PromptRequired,
}

impl FieldError {
    pub fn key(self) -> &'static str {
        match self {
            FieldError::NameRequired => "pinned_prompts_error_name_required",
            FieldError::NameUnique => "pinned_prompts_error_name_unique",
            FieldError::PromptRequired => "pinned_prompts_error_prompt_required",
        }
    }
}

/// `validateFields`.
pub fn validate(f: &PromptFields, taken: &HashSet<String>) -> Option<FieldError> {
    let name = f.display_name.trim();
    if name.is_empty() {
        Some(FieldError::NameRequired)
    } else if taken.contains(name) {
        Some(FieldError::NameUnique)
    } else if f.prompt.trim().is_empty() {
        Some(FieldError::PromptRequired)
    } else {
        None
    }
}

/// `fieldsEqual` (names compare trimmed).
pub fn fields_equal(a: &PromptFields, b: &PromptFields) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.display_name = a.display_name.trim().to_string();
    b.display_name = b.display_name.trim().to_string();
    a == b
}

/// `duplicateName`: "X copy", then "X copy 2", "X copy 3"…
pub fn duplicate_name(first: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(first) {
        return first.to_string();
    }
    (2..1000)
        .map(|n| format!("{first} {n}"))
        .find(|c| !taken.contains(c))
        .unwrap_or_else(|| format!("{first} {}", chrono::Utc::now().timestamp_millis()))
}

/// `promptSummary` parts: sends/inserts, new chat, model.
pub fn summary(p: &PinnedPrompt, sends: &str, inserts: &str, new_chat: &str) -> String {
    let mut parts = vec![if p.auto_send { sends } else { inserts }.to_string()];
    if p.new_session {
        parts.push(new_chat.to_string());
    }
    if let Some(m) = &p.model {
        parts.push(m.clone());
    }
    parts.join(" · ")
}

/// `pinnedPromptBehaviour` → the row icon.
pub fn behaviour_icon(p: &PinnedPrompt) -> &'static str {
    if p.new_session {
        "chat-new"
    } else if p.auto_send {
        "send"
    } else {
        "edit"
    }
}

/// The launch-model select value: `<backend>/<model>`, bare id for Claude
/// Code's own models (`optionValue` / `modelOptionValue`).
pub fn model_option_value(model: &str, provider: Option<&str>) -> String {
    match provider {
        Some(p) if !p.is_empty() && p != "anthropic" => format!("{p}/{model}"),
        Some(_) | None => model.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: i64, name: &str, repo: Option<&str>) -> PinnedPrompt {
        PinnedPrompt {
            id,
            repo_id: repo.map(str::to_string),
            display_name: name.into(),
            prompt: "x".into(),
            auto_send: false,
            plan_mode: None,
            fast_mode: None,
            thinking_enabled: None,
            chrome_enabled: None,
            new_session: false,
            model: None,
            model_provider: None,
            sort_order: id as i32,
            created_at: String::new(),
        }
    }

    #[test]
    fn list_orders_repo_first_and_shadows_same_names() {
        let repo = vec![p(1, "Review", Some("r"))];
        let globals: Vec<PinnedPrompt> = (10..16).map(|i| p(i, &format!("G{i}"), None)).collect();
        let mut globals = globals;
        globals.push(p(20, "Review", None));
        let list = build_list(&repo, &globals, true);
        assert_eq!(list[0].scope, Scope::Repo);
        assert_eq!(list[0].slot, Some(1));
        assert_eq!(list[5].slot, Some(0), "sixth entry is under More");
        let last = list.last().unwrap();
        assert!(last.shadowed && last.prompt.id == 20 && last.slot.is_none());
        assert_eq!(head_before(&list, 0, true), Some(Head::Repo));
        assert_eq!(head_before(&list, 1, true), Some(Head::Global));
        assert_eq!(head_before(&list, 5, true), Some(Head::More));
        assert_eq!(
            head_before(&list, list.len() - 1, true),
            Some(Head::Shadowed)
        );
        assert_eq!(head_before(&list, 1, false), None);
        // Without a repository only globals are listed, none shadowed.
        assert!(
            build_list(&repo, &globals, false)
                .iter()
                .all(|e| !e.shadowed)
        );
    }

    #[test]
    fn moves_stay_in_scope_and_skip_shadowed() {
        assert_eq!(move_within(&[1, 2, 3], 3, 0), Some(vec![3, 1, 2]));
        assert_eq!(move_within(&[1, 2], 1, 0), None);
        assert_eq!(move_within(&[1, 2], 1, 5), None);
        let repo = vec![p(1, "A", Some("r"))];
        let globals = vec![p(2, "A", None), p(3, "B", None), p(4, "C", None)];
        let list = build_list(&repo, &globals, true);
        // Visible globals: 3, 4 (2 is shadowed). Moving 3 down swaps with 4.
        assert_eq!(step(&list, &[2, 3, 4], 3, 1), Some(vec![2, 4, 3]));
        assert_eq!(
            step(&list, &[2, 3, 4], 3, -1),
            None,
            "top of the visible group"
        );
    }

    #[test]
    fn validation_and_duplicate_names() {
        let mut f = PromptFields::default();
        let taken: HashSet<String> = ["Taken".to_string()].into();
        assert_eq!(validate(&f, &taken), Some(FieldError::NameRequired));
        f.display_name = " Taken ".into();
        assert_eq!(validate(&f, &taken), Some(FieldError::NameUnique));
        f.display_name = "New".into();
        assert_eq!(validate(&f, &taken), Some(FieldError::PromptRequired));
        f.prompt = "go".into();
        assert_eq!(validate(&f, &taken), None);
        let mut g = f.clone();
        g.display_name = " New ".into();
        assert!(fields_equal(&f, &g));

        let taken: HashSet<String> = ["X copy".to_string(), "X copy 2".to_string()].into();
        assert_eq!(duplicate_name("X copy", &taken), "X copy 3");
        assert_eq!(duplicate_name("Y copy", &taken), "Y copy");
    }

    #[test]
    fn summary_icon_and_model_value() {
        let mut q = p(1, "A", None);
        assert_eq!(summary(&q, "Sends", "Inserts", "New chat"), "Inserts");
        q.auto_send = true;
        q.new_session = true;
        q.model = Some("sonnet".into());
        assert_eq!(
            summary(&q, "Sends", "Inserts", "New chat"),
            "Sends · New chat · sonnet"
        );
        assert_eq!(behaviour_icon(&q), "chat-new");
        assert_eq!(model_option_value("opus", Some("anthropic")), "opus");
        assert_eq!(
            model_option_value("hf.co/a/b", Some("ollama")),
            "ollama/hf.co/a/b"
        );
    }
}
