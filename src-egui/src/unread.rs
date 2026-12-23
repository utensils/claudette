//! Workspaces with a finished turn nobody has looked at since
//! (`unreadCompletions`): marked when a turn ends, the open workspace too,
//! until it is selected again or its next turn starts.

use claudette::model::FactoryStatus;

use crate::backend::factory::live::notifications::FACTORY_SUBAGENT_NOTIFICATIONS_KEY;
use crate::state::AppState;

/// A factory's workers finish all day; its lead speaks for them.
fn quiet(s: &AppState, workspace_id: &str) -> bool {
    let opted_in = s.settings.get(FACTORY_SUBAGENT_NOTIFICATIONS_KEY);
    opted_in.is_none_or(|v| v != "true")
        && s.factory.member(workspace_id).is_some_and(|m| {
            matches!(m.status, FactoryStatus::Active | FactoryStatus::Paused)
                && m.lead_workspace_id != workspace_id
        })
}

pub fn finished(s: &mut AppState, workspace_id: &str) {
    if !quiet(s, workspace_id) {
        s.unseen_done.insert(workspace_id.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::factory::Member;
    use claudette::model::MembershipRole;

    #[test]
    fn a_finished_turn_marks_the_open_workspace_but_not_a_factory_worker() {
        let mut s = AppState {
            selected_workspace: Some("open".into()),
            ..Default::default()
        };
        finished(&mut s, "open");
        assert!(s.unseen_done.contains("open"));
        for (id, role) in [
            ("lead", MembershipRole::Lead),
            ("worker", MembershipRole::Worker),
        ] {
            let member = Member {
                factory_id: "f".into(),
                factory_name: "F".into(),
                status: FactoryStatus::Active,
                role,
                lead_workspace_id: "lead".into(),
                task_id: None,
                task_title: None,
                order: None,
                stage: None,
                running: 0,
                awaiting: 0,
            };
            s.factory.members.insert(id.into(), member);
            finished(&mut s, id);
        }
        assert!(s.unseen_done.contains("lead"));
        assert!(!s.unseen_done.contains("worker"));
        s.settings
            .insert(FACTORY_SUBAGENT_NOTIFICATIONS_KEY.into(), "true".into());
        finished(&mut s, "worker");
        assert!(s.unseen_done.contains("worker"));
    }
}
