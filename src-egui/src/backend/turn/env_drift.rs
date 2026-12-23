//! A running agent keeps the environment it was spawned with. Each send
//! resolves it again and restarts the process when it differs
//! (`env_provider_drifted` in `commands/chat/send.rs`).

use claudette::env_provider::ResolvedEnv;
use claudette::env_provider::types::EnvMap;

/// The environment as a process was given it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    vars: EnvMap,
    /// Moves on a real re-evaluation that exports the same variables, as a
    /// devshell with changed shell functions does.
    sources: String,
}

impl Stamp {
    pub(crate) fn of(env: &ResolvedEnv) -> Self {
        Self {
            vars: env.vars.clone(),
            sources: env.source_signature(),
        }
    }

    /// The untrusted-code gate opened or closed since the process got
    /// `self`: it still has the config, hooks and MCP servers of the other
    /// side.
    pub(super) fn gate_moved(&self, now: &Self) -> bool {
        claudette::code_trust::gate_moved(&self.vars, &now.vars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::env_provider::ResolvedSource;
    use std::time::{Duration, UNIX_EPOCH};

    fn env(value: &str, evaluated: u64) -> ResolvedEnv {
        ResolvedEnv {
            vars: [("KEY".to_string(), Some(value.to_string()))]
                .into_iter()
                .collect(),
            sources: vec![ResolvedSource {
                plugin_name: "env-direnv".into(),
                detected: true,
                vars_contributed: 1,
                cached: false,
                evaluated_at: UNIX_EPOCH + Duration::from_secs(evaluated),
                error: None,
            }],
        }
    }

    #[test]
    fn a_changed_value_or_a_new_evaluation_is_drift_and_a_cache_hit_is_not() {
        let spawned = Stamp::of(&env("a", 1));
        let mut hit = env("a", 1);
        hit.sources[0].cached = true;
        assert_eq!(spawned, Stamp::of(&hit));
        assert_ne!(spawned, Stamp::of(&env("b", 1)));
        assert_ne!(spawned, Stamp::of(&env("a", 2)));
    }
}
