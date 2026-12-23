//! Read the repository choices and current workspace selection from the same
//! database used by the next turn. Never guess which login a workspace uses.
use claudette::db::Database;
use claudette::model::{ClaudeAccount, WorkspaceClaudeAccountChoice as Choice};

#[derive(Debug, Clone)]
pub struct Selection {
    pub enabled: Vec<ClaudeAccount>,
    pub default_id: Option<String>,
    pub choice: Choice,
    pub effective_id: Option<String>,
}

pub fn selection(
    db: &Database,
    workspace: &str,
    change: Option<&Choice>,
) -> Result<Selection, String> {
    let repo = db
        .workspace_repository_id(workspace)
        .map_err(err)?
        .ok_or_else(|| "Workspace no longer exists".to_owned())?;
    let assignment = db.get_repository_claude_accounts(&repo).map_err(err)?;
    if let Some(choice) = change {
        if let Choice::Account(id) = choice
            && !assignment.account_ids.contains(id)
        {
            return Err("Account is no longer enabled for this repository".into());
        }
        db.set_workspace_claude_account(workspace, choice)
            .map_err(err)?;
    }
    let mut choice = db.get_workspace_claude_account(workspace).map_err(err)?;
    if let Choice::Account(id) = &choice
        && !assignment.account_ids.contains(id)
    {
        choice = Choice::Inherit;
    }
    let enabled = if assignment.account_ids.is_empty() {
        Vec::new()
    } else {
        db.list_claude_accounts()
            .map_err(err)?
            .into_iter()
            .filter(|a| assignment.account_ids.contains(&a.id))
            .collect()
    };
    let effective_id = claudette::claude_accounts::resolve_workspace_account(db, workspace)
        .map_err(err)?
        .map(|a| a.id);
    Ok(Selection {
        enabled,
        default_id: assignment.default_account_id,
        choice,
        effective_id,
    })
}

fn err(e: rusqlite::Error) -> String {
    e.to_string()
}

/// An assignment may have changed since the composer was drawn. Don't
/// open a login flow against a different profile from the one shown.
pub fn verify_login(db: &Database, workspace: &str, expected: Option<&str>) -> Result<(), String> {
    if selection(db, workspace, None)?.effective_id.as_deref() == expected {
        Ok(())
    } else {
        Err(crate::i18n::t("chat", "claude_account_lookup_failed").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::model::RepositoryClaudeAccounts;
    #[test]
    fn workspace_switch_is_scoped_and_login_rechecks_the_effective_account() {
        let temp = tempfile::tempdir().unwrap();
        let db = Database::open(&temp.path().join("claudette.db")).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        db.insert_claude_account("a", "Orion").unwrap();
        db.insert_claude_account("b", "Sirius").unwrap();
        assert!(verify_login(&db, "missing", None).is_err());
        assert!(selection(&db, "w", None).unwrap().enabled.is_empty());
        let choose = |c: &Choice| selection(&db, "w", Some(c));
        let set = |ids: &[&str]| {
            db.set_repository_claude_accounts(
                "r",
                &RepositoryClaudeAccounts {
                    account_ids: ids.iter().map(|id| id.to_string()).collect(),
                    default_account_id: Some("a".into()),
                },
            )
            .unwrap()
        };
        set(&["b", "a"]);
        let menu = selection(&db, "w", None).unwrap();
        assert_eq!(
            menu.enabled
                .iter()
                .map(|a| a.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(menu.choice, Choice::Inherit);
        assert_eq!(menu.effective_id, Some("a".into()));
        assert!(verify_login(&db, "w", None).is_err());
        assert_eq!(choose(&Choice::SystemLogin).unwrap().effective_id, None);
        assert!(verify_login(&db, "w", None).is_ok());
        assert_eq!(
            choose(&Choice::Account("b".into())).unwrap().effective_id,
            Some("b".into())
        );
        assert!(verify_login(&db, "w", Some("b")).is_ok());
        set(&["a"]);
        assert!(verify_login(&db, "w", Some("b")).is_err());
        assert!(choose(&Choice::Account("b".into())).is_err());
        let fallback = selection(&db, "w", None).unwrap();
        assert_eq!(fallback.choice, Choice::Inherit);
        assert_eq!(fallback.effective_id, Some("a".into()));
        assert_eq!(
            choose(&Choice::Inherit).unwrap().effective_id,
            Some("a".into())
        );
        assert_eq!(
            db.get_workspace_claude_account("w").unwrap(),
            Choice::Inherit
        );
    }
}
