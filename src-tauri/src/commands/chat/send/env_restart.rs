//! What a turn does with a running agent whose environment changed.

/// See [`on_env_change`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnvChange {
    Keep,
    /// Background tasks run in the process: restart on a later turn.
    WaitForBackgroundTasks,
    /// A restart would give Claude Remote Control a new URL.
    WaitForRemoteControl,
    Restart,
}

pub(super) struct RunningAgent {
    pub has_process: bool,
    pub env_drifted: bool,
    /// The untrusted-code gate opened or closed
    /// (`claudette::code_trust::gate_moved`).
    pub gate_moved: bool,
    pub background_tasks: bool,
    pub remote_control_live: bool,
}

/// An ordinary change waits for background tasks and Remote Control. A moved
/// untrusted-code gate waits for nothing: the process still has the config,
/// hooks and MCP servers of the other side.
pub(super) fn on_env_change(agent: RunningAgent) -> EnvChange {
    if agent.has_process && agent.gate_moved {
        EnvChange::Restart
    } else if !agent.env_drifted {
        EnvChange::Keep
    } else if agent.background_tasks {
        EnvChange::WaitForBackgroundTasks
    } else if !agent.has_process {
        EnvChange::Keep
    } else if agent.remote_control_live {
        EnvChange::WaitForRemoteControl
    } else {
        EnvChange::Restart
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy(gate_moved: bool, background_tasks: bool, remote_control_live: bool) -> RunningAgent {
        RunningAgent {
            has_process: true,
            env_drifted: true,
            gate_moved,
            background_tasks,
            remote_control_live,
        }
    }

    #[test]
    fn a_moved_code_gate_waits_for_nothing() {
        for (background, remote) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(
                on_env_change(busy(true, background, remote)),
                EnvChange::Restart
            );
        }
    }

    #[test]
    fn an_ordinary_change_still_waits() {
        assert_eq!(on_env_change(busy(false, false, false)), EnvChange::Restart);
        assert_eq!(
            on_env_change(busy(false, true, true)),
            EnvChange::WaitForBackgroundTasks
        );
        assert_eq!(
            on_env_change(busy(false, false, true)),
            EnvChange::WaitForRemoteControl
        );
        let quiet = RunningAgent {
            env_drifted: false,
            ..busy(false, true, true)
        };
        assert_eq!(on_env_change(quiet), EnvChange::Keep);
        let stopped = RunningAgent {
            has_process: false,
            ..busy(true, false, false)
        };
        assert_eq!(on_env_change(stopped), EnvChange::Keep);
    }
}
