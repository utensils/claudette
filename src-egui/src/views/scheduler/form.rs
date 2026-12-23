//! The create / edit modal's state and validation, kept pure so it is tested without a UI.

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use claudette::scheduling::{
    ScheduleTarget, ScheduledTaskKind, cron_to_human, parse_cron_expression,
};

use crate::backend::scheduler::{Submit, TaskView};

/// The Workspace select: an existing workspace, or "✦ New workspace each run".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsChoice {
    NewEachRun,
    Existing(String),
}

/// The Session select: an existing session, or "✦ New session each run".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionChoice {
    NewEachRun,
    Existing(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// The task being edited; `None` creates.
    pub edit_id: Option<String>,
    pub kind: ScheduledTaskKind,
    pub repo_id: String,
    pub workspace: WsChoice,
    pub session: SessionChoice,
    /// Pinned model; `None` is "Default model".
    pub model: Option<String>,
    pub backend_id: Option<String>,
    /// Local `YYYY-MM-DD HH:MM[:SS]` (the `datetime-local` input's value).
    pub fire_at: String,
    pub cron: String,
    pub name: String,
    pub recurring: bool,
    pub prompt: String,
    pub scroll_to_top: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

/// What the cron field's live preview says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CronPreview {
    Empty,
    Valid(String),
    Invalid,
}

const LOCAL_FORMAT: &str = "%Y-%m-%d %H:%M";
const LOCAL_SECONDS: &str = "%Y-%m-%d %H:%M:%S";

pub fn format_local(dt: DateTime<Utc>) -> String {
    let fmt = if chrono::Timelike::second(&dt) == 0 {
        LOCAL_FORMAT
    } else {
        LOCAL_SECONDS
    };
    dt.with_timezone(&Local).format(fmt).to_string()
}

/// Parse a local `YYYY-MM-DD HH:MM[:SS]` (a `T` separator is accepted too).
pub fn parse_local(v: &str) -> Option<DateTime<Utc>> {
    let v = v.trim().replace('T', " ");
    let naive = NaiveDateTime::parse_from_str(&v, LOCAL_FORMAT)
        .or_else(|_| NaiveDateTime::parse_from_str(&v, LOCAL_SECONDS))
        .ok()?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|d| d.with_timezone(&Utc))
}

impl Form {
    /// A new task, seeded from the open workspace (or the first one).
    pub fn create(
        repo_id: String,
        workspace: Option<String>,
        session: Option<String>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            edit_id: None,
            kind: ScheduledTaskKind::Wakeup,
            repo_id,
            workspace: workspace.map_or(WsChoice::NewEachRun, WsChoice::Existing),
            session: session.map_or(SessionChoice::NewEachRun, SessionChoice::Existing),
            model: None,
            backend_id: None,
            fire_at: (now + chrono::Duration::hours(1))
                .with_timezone(&Local)
                .format(LOCAL_FORMAT)
                .to_string(),
            cron: String::new(),
            name: String::new(),
            recurring: true,
            prompt: String::new(),
            scroll_to_top: true,
            submitting: false,
            error: None,
        }
    }

    /// Edit an existing (never-run) task.
    pub fn edit(v: &TaskView, now: DateTime<Utc>) -> Self {
        let t = &v.task;
        let workspace = match (&t.workspace_id, t.create_new_workspace) {
            (Some(ws), false) => WsChoice::Existing(ws.clone()),
            _ => WsChoice::NewEachRun,
        };
        let session = match (
            &t.chat_session_id,
            t.create_new_workspace || t.create_new_session,
        ) {
            (Some(cs), false) => SessionChoice::Existing(cs.clone()),
            _ => SessionChoice::NewEachRun,
        };
        let fire_at = t
            .fire_at
            .as_deref()
            .and_then(|v| DateTime::parse_from_rfc3339(v).ok())
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or(now + chrono::Duration::hours(1));
        Self {
            edit_id: Some(t.id.clone()),
            kind: t.kind,
            repo_id: t.repository_id.clone(),
            workspace,
            session,
            model: t.model.clone(),
            backend_id: t.backend_id.clone(),
            fire_at: format_local(fire_at),
            cron: t.cron_expr.clone().unwrap_or_default(),
            name: t.name.clone().unwrap_or_default(),
            recurring: t.kind != ScheduledTaskKind::Cron || t.recurring,
            prompt: t.prompt.clone(),
            scroll_to_top: true,
            submitting: false,
            error: None,
        }
    }

    pub fn uses_new_workspace(&self) -> bool {
        self.workspace == WsChoice::NewEachRun
    }

    pub fn uses_new_session(&self) -> bool {
        self.uses_new_workspace() || self.session == SessionChoice::NewEachRun
    }

    /// The submit button's enabled state (`canSubmit`).
    pub fn can_submit(&self) -> bool {
        if self.submitting {
            return false;
        }
        match (&self.workspace, &self.session) {
            (WsChoice::NewEachRun, _) => !self.repo_id.is_empty(),
            (WsChoice::Existing(ws), SessionChoice::Existing(cs)) => {
                !ws.is_empty() && !cs.is_empty()
            }
            (WsChoice::Existing(ws), SessionChoice::NewEachRun) => !ws.is_empty(),
        }
    }

    pub fn cron_preview(&self) -> CronPreview {
        let expr = self.cron.trim();
        if expr.is_empty() {
            CronPreview::Empty
        } else if parse_cron_expression(expr).is_some() {
            CronPreview::Valid(cron_to_human(expr))
        } else {
            CronPreview::Invalid
        }
    }

    /// Check the form and build what the backend saves. The error is a
    /// `scheduler` locale key.
    pub fn validate(&self) -> Result<Submit, &'static str> {
        let target = match (&self.workspace, &self.session) {
            (WsChoice::NewEachRun, _) if self.repo_id.is_empty() => return Err("error_pick_repo"),
            (WsChoice::NewEachRun, _) => {
                ScheduleTarget::NewWorkspaceInRepository(self.repo_id.clone())
            }
            (WsChoice::Existing(ws), _) if ws.is_empty() => return Err("error_pick_workspace"),
            (WsChoice::Existing(ws), SessionChoice::NewEachRun) => {
                ScheduleTarget::NewSessionInWorkspace(ws.clone())
            }
            (WsChoice::Existing(_), SessionChoice::Existing(cs)) if cs.is_empty() => {
                return Err("error_pick_session");
            }
            (WsChoice::Existing(_), SessionChoice::Existing(cs)) => {
                ScheduleTarget::Session(cs.clone())
            }
        };
        let prompt = self.prompt.trim();
        if prompt.is_empty() {
            return Err("error_empty_prompt");
        }
        let mut submit = Submit {
            target,
            kind: self.kind,
            name: None,
            prompt: prompt.to_string(),
            fire_at: None,
            cron_expr: None,
            recurring: false,
            backend_id: self.backend_id.clone(),
            model: self.model.clone(),
        };
        match self.kind {
            ScheduledTaskKind::Wakeup => {
                submit.fire_at = Some(parse_local(&self.fire_at).ok_or("error_bad_time")?);
            }
            ScheduledTaskKind::Cron => {
                let expr = self.cron.trim();
                if parse_cron_expression(expr).is_none() {
                    return Err("error_bad_cron");
                }
                submit.cron_expr = Some(expr.to_string());
                let name = self.name.trim();
                submit.name = (!name.is_empty()).then(|| name.to_string());
                submit.recurring = self.recurring;
            }
        }
        Ok(submit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2027, 1, 11, 12, 0, 0).unwrap()
    }

    #[test]
    fn preserves_seconds_when_editing_a_chat_wakeup() {
        let at = now() + chrono::Duration::seconds(27);
        let local = format_local(at);
        assert_eq!(parse_local(&local), Some(at));
        assert_eq!(parse_local(&local.replace(' ', "T")), Some(at));
        assert_eq!(parse_local("2027-01-11 12:00:73"), None);
    }

    #[test]
    fn validates_each_target_and_schedule() {
        let mut f = Form::create("r1".into(), Some("w1".into()), Some("s1".into()), now());
        assert_eq!(f.kind, ScheduledTaskKind::Wakeup);
        assert_eq!(
            parse_local(&f.fire_at),
            Some(now() + chrono::Duration::hours(1))
        );
        assert_eq!(f.validate(), Err("error_empty_prompt"));
        f.prompt = "  hi  ".into();
        let s = f.validate().unwrap();
        assert_eq!(s.target, ScheduleTarget::Session("s1".into()));
        assert_eq!(s.prompt, "hi");
        assert!(s.fire_at.is_some() && s.cron_expr.is_none() && !s.recurring);

        f.session = SessionChoice::NewEachRun;
        assert_eq!(
            f.validate().unwrap().target,
            ScheduleTarget::NewSessionInWorkspace("w1".into())
        );
        f.workspace = WsChoice::NewEachRun;
        assert!(f.uses_new_session());
        assert_eq!(
            f.validate().unwrap().target,
            ScheduleTarget::NewWorkspaceInRepository("r1".into())
        );
        f.repo_id.clear();
        assert!(!f.can_submit());
        assert_eq!(f.validate(), Err("error_pick_repo"));
        f.repo_id = "r1".into();

        f.fire_at = "tomorrow".into();
        assert_eq!(f.validate(), Err("error_bad_time"));
        f.fire_at = "2027-01-12T08:30".into();
        let at = f.validate().unwrap().fire_at.unwrap().with_timezone(&Local);
        assert_eq!((at.hour(), at.minute()), (8, 30));

        f.kind = ScheduledTaskKind::Cron;
        assert_eq!(f.cron_preview(), CronPreview::Empty);
        f.cron = "61 * * * *".into();
        assert_eq!(f.cron_preview(), CronPreview::Invalid);
        assert_eq!(f.validate(), Err("error_bad_cron"));
        f.cron = " 0 9 * * * ".into();
        assert_eq!(
            f.cron_preview(),
            CronPreview::Valid("Every day at 9:00".into())
        );
        f.name = "  morning ".into();
        let s = f.validate().unwrap();
        assert_eq!(s.cron_expr.as_deref(), Some("0 9 * * *"));
        assert_eq!(s.name.as_deref(), Some("morning"));
        assert!(s.recurring && s.fire_at.is_none());
    }

    #[test]
    fn edit_restores_the_task() {
        let task = claudette::scheduling::ScheduledTask {
            id: "t".into(),
            chat_session_id: None,
            workspace_id: Some("w1".into()),
            repository_id: "r1".into(),
            create_new_session: true,
            create_new_workspace: false,
            kind: ScheduledTaskKind::Cron,
            name: Some("n".into()),
            prompt: "p".into(),
            reason: None,
            fire_at: None,
            cron_expr: Some("*/5 * * * *".into()),
            recurring: false,
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
            last_fired_at: None,
            next_fire_at: None,
            failure_count: 0,
            last_failed_at: None,
            last_error: None,
            disabled_reason: None,
            backend_id: Some("anthropic".into()),
            model: Some("opus".into()),
        };
        let v = TaskView {
            task,
            human_schedule: None,
            last_run: None,
            has_runs: false,
        };
        let f = Form::edit(&v, now());
        assert_eq!(f.edit_id.as_deref(), Some("t"));
        assert_eq!(f.workspace, WsChoice::Existing("w1".into()));
        assert_eq!(f.session, SessionChoice::NewEachRun);
        assert!(!f.recurring);
        assert_eq!(f.model.as_deref(), Some("opus"));
        let s = f.validate().unwrap();
        assert_eq!(s.target, ScheduleTarget::NewSessionInWorkspace("w1".into()));
        assert_eq!(s.backend_id.as_deref(), Some("anthropic"));
    }
}
