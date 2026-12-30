//! The name an imported item is saved under.

use std::collections::HashSet;

use crate::bots::model::{MAX_HANDLE_CHARS, handle_key};
use crate::factory::templates::MAX_TEMPLATE_NAME_CHARS;
use crate::workflow::catalog::{MAX_WORKFLOW_ID_LEN, id_key};
use crate::workflow::text::MAX_TITLE_CHARS;

use super::ConflictResolution;

/// How one kind of item is named.
struct Rules {
    max_chars: usize,
    /// The form names are compared in.
    key: fn(&str) -> String,
    /// What the nth copy (from 1) has after its name.
    suffix: fn(usize) -> String,
}

fn dashed(n: usize) -> String {
    match n {
        1 => "-imported".into(),
        n => format!("-imported-{n}"),
    }
}

fn in_brackets(n: usize) -> String {
    match n {
        1 => " (imported)".into(),
        n => format!(" (imported {n})"),
    }
}

/// Gives each imported item of one kind its name.
pub(super) struct Naming {
    rules: Rules,
    policy: ConflictResolution,
    /// The keys of every name in use, those given out here included.
    taken: HashSet<String>,
    given: HashSet<String>,
}

impl Naming {
    fn new(rules: Rules, policy: ConflictResolution, taken: HashSet<String>) -> Self {
        Self {
            rules,
            policy,
            taken,
            given: HashSet::new(),
        }
    }

    pub(super) fn bots(policy: ConflictResolution, taken: HashSet<String>) -> Self {
        let rules = Rules {
            max_chars: MAX_HANDLE_CHARS,
            key: handle_key,
            suffix: dashed,
        };
        Self::new(rules, policy, taken)
    }

    pub(super) fn workflows(policy: ConflictResolution, taken: HashSet<String>) -> Self {
        let rules = Rules {
            max_chars: MAX_WORKFLOW_ID_LEN,
            key: id_key,
            suffix: dashed,
        };
        Self::new(rules, policy, taken)
    }

    /// `names`: those of the saved templates.
    pub(super) fn templates<'a>(
        policy: ConflictResolution,
        names: impl Iterator<Item = &'a str>,
    ) -> Self {
        let rules = Rules {
            max_chars: MAX_TEMPLATE_NAME_CHARS,
            key: template_key,
            suffix: in_brackets,
        };
        Self::new(rules, policy, names.map(template_key).collect())
    }

    /// What bots are shown as. They have no length limit.
    pub(super) fn bot_names<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        Self::shown(usize::MAX, names)
    }

    pub(super) fn workflow_titles<'a>(titles: impl Iterator<Item = &'a str>) -> Self {
        Self::shown(MAX_TITLE_CHARS, titles)
    }

    /// Names people read, which only copies are made of.
    fn shown<'a>(max_chars: usize, names: impl Iterator<Item = &'a str>) -> Self {
        let rules = Rules {
            max_chars,
            key: template_key,
            suffix: in_brackets,
        };
        let taken = names.map(template_key).collect();
        Self::new(rules, ConflictResolution::Rename, taken)
    }

    /// The name to save `name` under, over what has it; `None` to skip it.
    /// Two items of one bundle never replace each other.
    pub(super) fn place(&mut self, name: &str) -> Option<String> {
        let key = (self.rules.key)(name);
        let place = if !self.taken.contains(&key) {
            name.to_string()
        } else {
            match self.policy {
                ConflictResolution::Skip => return None,
                ConflictResolution::Overwrite if !self.given.contains(&key) => name.to_string(),
                _ => self.copy_name(name),
            }
        };
        Some(self.give(place))
    }

    /// The name of a copy of `name`, whatever the policy.
    pub(super) fn place_copy(&mut self, name: &str) -> String {
        let place = self.copy_name(name);
        self.give(place)
    }

    fn give(&mut self, place: String) -> String {
        let key = (self.rules.key)(&place);
        self.taken.insert(key.clone());
        self.given.insert(key);
        place
    }

    /// The first free name for a copy of `name`, cut to fit the limit.
    fn copy_name(&self, name: &str) -> String {
        let mut n = 1;
        loop {
            let suffix = (self.rules.suffix)(n);
            let room = self.rules.max_chars.saturating_sub(suffix.len());
            let base: String = name.trim().chars().take(room).collect();
            let candidate = format!("{}{suffix}", base.trim_end());
            if !self.taken.contains(&(self.rules.key)(&candidate)) {
                return candidate;
            }
            n += 1;
        }
    }
}

pub(super) fn template_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::model::is_valid_handle;
    use crate::factory::templates::clean_template_name;
    use crate::workflow::catalog::validate_id;

    /// Two copies of an item whose name is as long as it may be.
    fn copies(mut naming: Naming, name: &str) -> [String; 2] {
        [naming.place(name).unwrap(), naming.place(name).unwrap()]
    }

    #[test]
    fn copies_of_the_longest_names_fit_the_limit() {
        let policy = ConflictResolution::Rename;
        let handle = "h".repeat(MAX_HANDLE_CHARS);
        let bots = copies(Naming::bots(policy, [handle.clone()].into()), &handle);
        assert!(bots.iter().all(|h| is_valid_handle(h)), "{bots:?}");
        assert!(bots[1].ends_with("-imported-2"));

        let id = "w".repeat(MAX_WORKFLOW_ID_LEN);
        let ids = copies(Naming::workflows(policy, [id.clone()].into()), &id);
        assert!(ids.iter().all(|id| validate_id(id).is_ok()), "{ids:?}");

        let name = "é".repeat(MAX_TEMPLATE_NAME_CHARS);
        let naming = Naming::templates(policy, [name.as_str()].into_iter());
        let names = copies(naming, &name);
        assert!(
            names.iter().all(|n| clean_template_name(n).is_ok()),
            "{names:?}"
        );
    }

    #[test]
    fn items_of_one_bundle_do_not_replace_each_other() {
        let mut naming = Naming::bots(ConflictResolution::Overwrite, ["a".to_string()].into());
        assert_eq!(naming.place("a").as_deref(), Some("a"));
        assert_eq!(naming.place("A").as_deref(), Some("A-imported"));
    }
}
