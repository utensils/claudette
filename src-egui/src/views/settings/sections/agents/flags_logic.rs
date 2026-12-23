//! Claude CLI flags page rules.

use claudette::claude_help::ClaudeFlagDef;

use crate::backend::settings::agents::ops::FlagState;

/// What a row shows and whether it is a repository override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowState {
    pub enabled: bool,
    pub value: String,
    pub is_override: bool,
}

/// `rowStateFor` (`repo = true` for a repository scope).
pub fn row_state(def: &ClaudeFlagDef, s: &FlagState, repo: bool) -> RowState {
    if repo && let Some(v) = s.repo.get(&def.name) {
        return RowState {
            enabled: v.enabled,
            value: v.value.clone().unwrap_or_default(),
            is_override: true,
        };
    }
    let g = s.global.get(&def.name);
    RowState {
        enabled: g.is_some_and(|v| v.enabled),
        value: g.and_then(|v| v.value.clone()).unwrap_or_default(),
        is_override: false,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Partition {
    pub configured: Vec<ClaudeFlagDef>,
    pub repo_overrides: Vec<ClaudeFlagDef>,
    pub inherited: Vec<ClaudeFlagDef>,
    pub browse: Vec<ClaudeFlagDef>,
}

/// `partitionFlags` (sorted by name, like `sortFlags`).
pub fn partition(defs: &[ClaudeFlagDef], s: &FlagState, repo: bool) -> Partition {
    let mut sorted = defs.to_vec();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut p = Partition::default();
    for d in sorted {
        let in_global = s.global.contains_key(&d.name);
        if !repo {
            if in_global {
                p.configured.push(d);
            } else {
                p.browse.push(d);
            }
            continue;
        }
        let in_repo = s.repo.contains_key(&d.name);
        if in_repo {
            p.repo_overrides.push(d.clone());
        }
        if in_global {
            p.inherited.push(d.clone());
        }
        if !in_repo && !in_global {
            p.browse.push(d);
        }
    }
    p
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Boolean,
    TakesValue,
    Dangerous,
}

impl Filter {
    pub fn value(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Boolean => "boolean",
            Filter::TakesValue => "takes_value",
            Filter::Dangerous => "dangerous",
        }
    }
    pub fn from_value(v: &str) -> Self {
        match v {
            "boolean" => Filter::Boolean,
            "takes_value" => Filter::TakesValue,
            "dangerous" => Filter::Dangerous,
            _ => Filter::All,
        }
    }
}

/// `filterFlags`: mode, then a case-insensitive match on name, short,
/// description or an enum choice.
pub fn filter(defs: &[ClaudeFlagDef], query: &str, mode: Filter) -> Vec<ClaudeFlagDef> {
    let q = query.trim().to_lowercase();
    defs.iter()
        .filter(|d| match mode {
            Filter::Boolean => !d.takes_value,
            Filter::TakesValue => d.takes_value,
            Filter::Dangerous => d.is_dangerous,
            Filter::All => true,
        })
        .filter(|d| {
            q.is_empty()
                || d.name.to_lowercase().contains(&q)
                || d.short
                    .as_ref()
                    .is_some_and(|s| s.to_lowercase().contains(&q))
                || d.description.to_lowercase().contains(&q)
                || d.enum_choices
                    .as_ref()
                    .is_some_and(|c| c.iter().any(|x| x.to_lowercase().contains(&q)))
        })
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    None,
    Text,
    Select,
}

/// `flagInputKind`.
pub fn input_kind(d: &ClaudeFlagDef) -> InputKind {
    if !d.takes_value {
        InputKind::None
    } else if d.enum_choices.as_ref().is_some_and(|c| !c.is_empty()) {
        InputKind::Select
    } else {
        InputKind::Text
    }
}

/// `handlePromote`: the enabled state a promoted row starts with. An
/// inherited global keeps its state; anything else starts on.
pub fn promote_enabled(def: &ClaudeFlagDef, s: &FlagState, repo: bool) -> bool {
    if repo && s.global.contains_key(&def.name) {
        row_state(def, s, repo).enabled
    } else {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::agents::ops::FlagVal;

    fn def(name: &str, takes_value: bool, danger: bool) -> ClaudeFlagDef {
        ClaudeFlagDef {
            name: name.into(),
            short: None,
            takes_value,
            value_placeholder: None,
            enum_choices: None,
            description: format!("about {name}"),
            is_dangerous: danger,
        }
    }

    fn val(enabled: bool, v: Option<&str>) -> FlagVal {
        FlagVal {
            enabled,
            value: v.map(str::to_string),
        }
    }

    #[test]
    fn rows_and_partitions_by_scope() {
        let defs = vec![
            def("--zeta", false, false),
            def("--alpha", true, false),
            def("--mid", false, true),
        ];
        let mut s = FlagState::default();
        s.global.insert("--alpha".into(), val(true, Some("g")));
        s.repo.insert("--zeta".into(), val(false, None));
        let g = partition(&defs, &s, false);
        assert_eq!(g.configured.len(), 1);
        assert_eq!(
            g.browse.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["--mid", "--zeta"]
        );
        let r = partition(&defs, &s, true);
        assert_eq!(r.repo_overrides[0].name, "--zeta");
        assert_eq!(r.inherited[0].name, "--alpha");
        assert_eq!(r.browse[0].name, "--mid");

        let row = row_state(&defs[1], &s, true);
        assert_eq!(
            row,
            RowState {
                enabled: true,
                value: "g".into(),
                is_override: false
            }
        );
        assert!(row_state(&defs[0], &s, true).is_override);
        assert!(!row_state(&defs[0], &s, false).is_override);
        assert!(promote_enabled(&defs[2], &s, true));
    }

    #[test]
    fn filter_modes_and_query() {
        let mut d = def("--model-x", true, false);
        d.enum_choices = Some(vec!["fast".into(), "slow".into()]);
        let defs = vec![d, def("--yolo", false, true), def("--debug", false, false)];
        assert_eq!(filter(&defs, "", Filter::Boolean).len(), 2);
        assert_eq!(filter(&defs, "", Filter::TakesValue).len(), 1);
        assert_eq!(filter(&defs, "", Filter::Dangerous)[0].name, "--yolo");
        assert_eq!(filter(&defs, "SLOW", Filter::All)[0].name, "--model-x");
        assert_eq!(filter(&defs, "about --deb", Filter::All).len(), 1);
        assert_eq!(input_kind(&defs[0]), InputKind::Select);
        assert_eq!(input_kind(&defs[1]), InputKind::None);
        assert_eq!(input_kind(&def("--x", true, false)), InputKind::Text);
        assert_eq!(
            Filter::from_value(Filter::TakesValue.value()),
            Filter::TakesValue
        );
    }
}
