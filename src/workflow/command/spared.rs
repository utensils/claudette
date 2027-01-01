//! The processes that are never ended, whatever a saved pid or a parent says.
//!
//! A bot can start Claudette itself, for example with `make dev`. That one may
//! find what an earlier Claudette left, which is then what it runs in.

use std::collections::{HashMap, HashSet};

use crate::process_tree::{self, ProcessInfo};

/// As the OS names them: Linux cuts a name after 15 bytes.
const APPS: [&str; 2] = ["claudette-app", "claudette-serve"];
/// What the app's binary is started with to help an agent. Such a process is
/// part of that agent.
const HELPERS: [&str; 4] = [
    "--agent-mcp",
    "--agent-hook",
    "--claudette-send-chat",
    "--agent-id",
];

/// Processes that count as another Claudette in a test, whatever they run.
#[cfg(test)]
pub(super) static ACTS_AS_APP: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

pub(in crate::workflow) struct Spared {
    /// This process and what it runs in, and the first of the machine.
    own: HashSet<u32>,
    /// Every other Claudette, with everything below it. Empty for what this
    /// start of the app began: that ends with all it started.
    others: HashSet<u32>,
}

impl Spared {
    /// `None` when this process is not in the list: nothing is known then, so
    /// nothing may be ended. For what this start of the app began.
    pub fn now(all: &[ProcessInfo]) -> Option<Self> {
        let of = Self::of(all, std::process::id(), |_| Vec::new())?;
        Some(Self {
            others: HashSet::new(),
            ..of
        })
    }

    /// The same for what an earlier start of the app left.
    pub fn of_left(all: &[ProcessInfo]) -> Option<Self> {
        Self::of(all, std::process::id(), process_tree::argv)
    }

    fn of(all: &[ProcessInfo], me: u32, argv: impl Fn(u32) -> Vec<String>) -> Option<Self> {
        let by_pid: HashMap<u32, &ProcessInfo> = all.iter().map(|p| (p.pid, p)).collect();
        by_pid.get(&me)?;
        let above = |pid: u32| {
            let mut above = Vec::new();
            let mut now = pid;
            while let Some(p) = by_pid.get(&now)
                && p.ppid != pid
                && !above.contains(&p.ppid)
            {
                above.push(p.ppid);
                now = p.ppid;
            }
            above
        };
        let mut own = HashSet::from([0, 1, me]);
        own.extend(above(me));
        let is_app = |p: &ProcessInfo| {
            #[cfg(test)]
            if ACTS_AS_APP.lock().unwrap().contains(&p.pid) {
                return true;
            }
            APPS.iter().any(|app| p.name.starts_with(app))
                && !argv(p.pid).iter().any(|a| HELPERS.contains(&a.as_str()))
        };
        let apps: HashSet<u32> = all
            .iter()
            .filter(|p| !own.contains(&p.pid) && is_app(p))
            .map(|p| p.pid)
            .collect();
        let others = all
            .iter()
            .map(|p| p.pid)
            .filter(|pid| apps.contains(pid) || above(*pid).iter().any(|a| apps.contains(a)))
            .collect();
        Some(Self { own, others })
    }

    /// Those of `found`, which was found from `root`, that may be ended. `None`
    /// when this process runs in it, or `root` is another Claudette's: then all
    /// of it is to be left alone. Without a `root` when a stranger has its pid
    /// by now.
    pub fn allow(&self, root: Option<u32>, mut found: HashSet<u32>) -> Option<HashSet<u32>> {
        let untouchable = root.is_some_and(|r| self.own.contains(&r) || self.others.contains(&r))
            || found.iter().any(|pid| self.own.contains(pid));
        found.retain(|pid| !self.others.contains(pid));
        (!untouchable).then_some(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_tree::with_descendants;

    fn p(pid: u32, ppid: u32, name: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            name: name.into(),
            argv: Vec::new(),
            started_at_ms: Some(pid.into()),
        }
    }

    /// Made up: an agent that runs `make dev`, and others.
    fn machine() -> Vec<ProcessInfo> {
        vec![
            p(1, 0, "init"),
            p(100, 1, "claude"),
            p(101, 100, "claudette-app"),
            p(110, 100, "make"),
            p(111, 110, "vite"),
            p(120, 110, "claudette-app"),
            p(121, 120, "claude"),
            p(122, 121, "sh"),
            p(200, 1, "claude"),
            p(201, 200, "sh"),
            p(300, 1, "claudette-server"),
            p(301, 300, "claude"),
        ]
    }

    /// What may be ended from `root` on, for the process `me`.
    fn ended(me: u32, root: u32) -> Option<Vec<u32>> {
        let all = machine();
        let argv = |pid| match pid {
            101 => vec!["claudette-app".into(), "--agent-mcp".into()],
            _ => Vec::new(),
        };
        let found = with_descendants(&all, &[root]);
        let allowed = Spared::of(&all, me, argv)?.allow(Some(root), found)?;
        let mut allowed: Vec<u32> = allowed.into_iter().collect();
        allowed.sort_unstable();
        Some(allowed)
    }

    #[test]
    fn nothing_this_process_runs_in_is_ended() {
        for root in [0, 1, 100, 110, 120] {
            assert_eq!(ended(120, root), None, "{root}");
        }
        // Also when only a part of what was found is above it.
        let spared = Spared::of(&machine(), 120, |_| Vec::new()).unwrap();
        assert_eq!(spared.allow(Some(99), HashSet::from([111, 110])), None);
        // A stranger with the pid says nothing about the rest.
        let rest = HashSet::from([201]);
        assert_eq!(spared.allow(None, rest.clone()), Some(rest));
    }

    #[test]
    fn what_this_process_did_not_come_from_is_ended() {
        assert_eq!(ended(120, 200), Some(vec![200, 201]));
        // Its own agents too, although it runs in another Claudette.
        assert_eq!(ended(120, 121), Some(vec![121, 122]));
    }

    #[test]
    fn another_claudette_and_what_is_below_it_go_on() {
        assert_eq!(ended(300, 100), Some(vec![100, 101, 110, 111]));
        assert_eq!(ended(300, 120), None);
        assert_eq!(ended(300, 121), None);
        assert_eq!(ended(120, 301), None);
    }

    #[test]
    fn without_itself_in_the_list_it_ends_nothing() {
        assert_eq!(ended(999, 200), None);
    }

    #[test]
    fn a_circle_of_parents_ends() {
        let all = [p(10, 11, "a"), p(11, 12, "b"), p(12, 11, "c")];
        let spared = Spared::of(&all, 10, |_| Vec::new()).unwrap();
        assert_eq!(spared.allow(Some(12), HashSet::from([12])), None);
    }
}
