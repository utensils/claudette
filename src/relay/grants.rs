//! Host person grants (issue #1126; `relay/PROTOCOL.md` §8.2 step 4,
//! §11.5).
//!
//! The host user grants a person (another relay account) one role on this
//! machine, over the whole machine or over chosen workspaces and
//! repositories. Whole machine is its own explicit choice, never what an
//! empty list means: a grant that names nothing is refused.
//!
//! - Grants are keyed by (relay origin, account id), so a later
//!   multi-relay phase binds them per relay without a migration.
//! - A grant can be given only to an account this device has pinned, and
//!   only with the account fingerprint the host user saw and compared out
//!   of band (D66: there is no TOFU prompt, so granting a role is what
//!   confers trust). A fingerprint that does not match the pinned account
//!   is refused, as #1153 binds an approval to the device compared. The
//!   grant records that fingerprint. A grant applies only while
//!   the account still has that identity: a re-pinned (recovered or
//!   substituted) account inherits nothing.
//! - Own-account devices never need a grant: they are Owners of the whole
//!   machine. Granting the own account is refused.
//! - Remote callers can never reach any of this (D30): the only callers are
//!   local-only commands (`LOCAL_ONLY_METHODS`) and the host itself.
//! - Every change applies to live sessions at once (D24) when the caller
//!   passes the running host's session registry: writing and applying are
//!   one call ([`PersonGrants::grant`], [`PersonGrants::set_role`],
//!   [`PersonGrants::revoke`]).
//! - Invites carry a proposed role and scope ([`PersonGrants::propose_for_invite`]).
//!   Accepting one creates no grant: the host confirms first
//!   ([`PersonGrants::confirm_invite`]).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::encoding::{RelayOrigin, now_ms};
use super::pins::PinStore;
use super::session::access::{GuestAccess, JoinApprovals, JoinRequest, apply_to_sessions};
use super::session::registry::SessionRegistry;
use crate::db::{Database, GrantTargetKind, InviteProposalRow, PersonGrantRow};
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;

/// `app_settings` key: `"true"` makes every connect of another account
/// wait for the host user's approval. Remote callers cannot write it (the
/// `relay_` prefix is protected, D30).
pub const SETTING_ASK_BEFORE_JOIN: &str = "relay_ask_before_join";

/// The longest an invite proposal is kept (the relay's link invites live
/// at most 7 days, §12.3).
/// The highest role a grant of chosen workspaces or repositories may
/// carry (D67). Agents and terminals are not confined to a workspace yet:
/// a Collaborator's agent reads and writes the whole disk, an Approver can
/// approve a shell command and an Operator opens a terminal. Those roles
/// need an explicit whole-machine grant until agent confinement exists.
pub const MAX_SCOPED_ROLE: Role = Role::Viewer;

/// Refuse `role` over `scope` above [`MAX_SCOPED_ROLE`] (D67).
fn check_scoped_role(role: Role, scope: &GrantScope) -> Result<(), GrantError> {
    if matches!(scope, GrantScope::Targets { .. }) && role > MAX_SCOPED_ROLE {
        return Err(GrantError::ScopedRoleTooHigh(role));
    }
    Ok(())
}

pub const MAX_PROPOSAL_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// One thing a grant covers.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum GrantTarget {
    Workspace(String),
    Repository(String),
}

/// What a grant covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GrantScope {
    /// Everything on this machine: an explicit choice.
    WholeMachine,
    /// Only these (at least one).
    Targets { targets: Vec<GrantTarget> },
}

impl GrantScope {
    /// The scope a session holding this grant sees.
    pub fn to_scope(&self) -> Scope {
        match self {
            GrantScope::WholeMachine => Scope::Machine,
            GrantScope::Targets { targets } => {
                let mut workspaces = BTreeSet::new();
                let mut repositories = BTreeSet::new();
                for t in targets {
                    match t {
                        GrantTarget::Workspace(id) => workspaces.insert(id.clone()),
                        GrantTarget::Repository(id) => repositories.insert(id.clone()),
                    };
                }
                Scope::Granted {
                    workspaces,
                    repositories,
                }
            }
        }
    }

    fn rows(&self) -> (bool, Vec<(GrantTargetKind, String)>) {
        match self {
            GrantScope::WholeMachine => (true, Vec::new()),
            GrantScope::Targets { targets } => {
                let set: BTreeSet<&GrantTarget> = targets.iter().collect();
                (
                    false,
                    set.into_iter()
                        .map(|t| match t {
                            GrantTarget::Workspace(id) => (GrantTargetKind::Workspace, id.clone()),
                            GrantTarget::Repository(id) => {
                                (GrantTargetKind::Repository, id.clone())
                            }
                        })
                        .collect(),
                )
            }
        }
    }

    fn from_rows(whole_machine: bool, targets: &[(GrantTargetKind, String)]) -> Self {
        if whole_machine {
            return GrantScope::WholeMachine;
        }
        GrantScope::Targets {
            targets: targets
                .iter()
                .map(|(k, id)| match k {
                    GrantTargetKind::Workspace => GrantTarget::Workspace(id.clone()),
                    GrantTargetKind::Repository => GrantTarget::Repository(id.clone()),
                })
                .collect(),
        }
    }
}

/// A person's grant on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PersonGrant {
    pub relay_origin: String,
    pub account_id: String,
    /// The pinned identity the grant was given to.
    pub account_fingerprint: String,
    pub display_name: Option<String>,
    pub role: Role,
    pub scope: GrantScope,
    pub created_at: String,
    pub updated_at: String,
}

impl PersonGrant {
    fn from_row(row: PersonGrantRow) -> Option<Self> {
        Some(Self {
            role: row.role.parse().ok()?,
            scope: GrantScope::from_rows(row.whole_machine, &row.targets),
            relay_origin: row.relay_origin,
            account_id: row.account_id,
            account_fingerprint: row.account_fingerprint,
            display_name: row.display_name,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

/// The role and scope an invite proposes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InviteProposal {
    pub invite_id: String,
    pub role: Role,
    pub scope: GrantScope,
    pub expires_at_ms: u64,
    /// The invite's team (#1128), so the host can match a teammate who
    /// joined it. `None` for a proposal recorded without one.
    pub team_id: Option<String>,
    /// The account a targeted invite was for; `None` for a link invite.
    pub target_account_id: Option<String>,
    /// For a team link invite, the accounts the team had when the invite
    /// was created (#1268): none of them can be the person who used the
    /// link. `None` for a targeted invite or one recorded without it.
    pub prior_member_ids: Option<Vec<String>>,
}

/// Why a grant operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum GrantError {
    /// The account is not pinned on this device.
    NotPinned,
    /// The own account needs no grant.
    OwnAccount,
    /// Neither targets nor the whole machine.
    EmptyScope,
    /// A target that does not exist here.
    UnknownTarget(String),
    /// The fingerprint the host user saw is not the pinned account's.
    FingerprintMismatch,
    NoGrant,
    NoProposal(String),
    ProposalExpired,
    /// A grant of chosen workspaces or repositories above
    /// [`MAX_SCOPED_ROLE`] (D67).
    ScopedRoleTooHigh(Role),
    /// A targeted invite's proposal confirmed for someone else (#1268).
    WrongPerson,
    /// A team invite's proposal confirmed for an account the team does not
    /// list now (#1268).
    NotInTeam,
    /// A team link invite's proposal confirmed for an account that was
    /// already in the team when the invite was created, or a link proposal
    /// that does not record who was (#1268).
    ExistingMember,
    Db(String),
}

impl std::fmt::Display for GrantError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPinned => f.write_str(
                "this account is not pinned on this device; compare its fingerprint first",
            ),
            Self::OwnAccount => f.write_str("your own devices already have full access"),
            Self::EmptyScope => f.write_str(
                "a grant must name at least one workspace or repository, or the whole machine",
            ),
            Self::UnknownTarget(id) => write!(f, "{id} does not exist on this machine"),
            Self::FingerprintMismatch => f.write_str(
                "the fingerprint you compared is not this account's; nothing was granted",
            ),
            Self::NoGrant => f.write_str("this person has no access to this machine"),
            Self::NoProposal(id) => write!(f, "no pending invite {id}"),
            Self::ProposalExpired => f.write_str("the invite expired"),
            Self::ScopedRoleTooHigh(role) => write!(
                f,
                "{role} needs the whole machine: an agent or terminal started in a workspace \
                 can reach outside it, so a grant of chosen workspaces or repositories is \
                 Viewer only for now"
            ),
            Self::WrongPerson => {
                f.write_str("this invite was for someone else; nothing was granted")
            }
            Self::NotInTeam => {
                f.write_str("this account is not in the invite's team; nothing was granted")
            }
            Self::ExistingMember => f.write_str(
                "this account was already in the team when the invite was created, so it \
                 did not join through it; nothing was granted",
            ),
            Self::Db(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for GrantError {}

fn db_err(e: impl std::fmt::Display) -> GrantError {
    GrantError::Db(e.to_string())
}

/// Told which factories a change of access paused.
type FactoriesPaused = Arc<dyn Fn(&[String]) + Send + Sync>;

/// The grants of one relay origin, in the database at `db_path`.
#[derive(Clone)]
pub struct PersonGrants {
    db_path: PathBuf,
    origin: RelayOrigin,
    factories_paused: Option<FactoriesPaused>,
}

impl std::fmt::Debug for PersonGrants {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonGrants")
            .field("db_path", &self.db_path)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl PersonGrants {
    pub fn new(db_path: PathBuf, origin: RelayOrigin) -> Self {
        Self {
            db_path,
            origin,
            factories_paused: None,
        }
    }

    /// Call `notify` with the ids of the factories a change made through
    /// this value paused, so the host's UI can refresh them. The pause
    /// itself never depends on it.
    pub fn on_factories_paused(
        mut self,
        notify: impl Fn(&[String]) + Send + Sync + 'static,
    ) -> Self {
        self.factories_paused = Some(Arc::new(notify));
        self
    }

    pub fn origin(&self) -> &RelayOrigin {
        &self.origin
    }

    fn open(&self) -> Result<Database, GrantError> {
        Database::open(&self.db_path).map_err(db_err)
    }

    /// Every grant, oldest first.
    pub fn list(&self) -> Result<Vec<PersonGrant>, GrantError> {
        Ok(self
            .open()?
            .relay_grant_list(self.origin.as_str())
            .map_err(db_err)?
            .into_iter()
            .filter_map(PersonGrant::from_row)
            .collect())
    }

    pub fn get(&self, account: Uuid) -> Result<Option<PersonGrant>, GrantError> {
        Ok(self
            .open()?
            .relay_grant_get(self.origin.as_str(), &account.to_string())
            .map_err(db_err)?
            .and_then(PersonGrant::from_row))
    }

    /// The account fingerprint (six groups of five digits) of `account`'s
    /// pinned identity, to show the host user before granting. Refuses
    /// the own account and accounts this device has not pinned.
    pub fn account_fingerprint(&self, account: Uuid) -> Result<String, GrantError> {
        Ok(self.pinned_fingerprint(account)?.0)
    }

    fn pinned_fingerprint(&self, account: Uuid) -> Result<(String, Option<String>), GrantError> {
        let store = PinStore::new(self.db_path.clone(), self.origin.clone());
        let pin = store
            .load(account)
            .map_err(db_err)?
            .ok_or(GrantError::NotPinned)?;
        if pin.is_own {
            return Err(GrantError::OwnAccount);
        }
        let name = self
            .open()?
            .relay_pin_load(self.origin.as_str(), &account.to_string())
            .map_err(db_err)?
            .and_then(|r| r.display_name);
        Ok((pin.log().account_fingerprint(), name))
    }

    fn check_targets(db: &Database, scope: &GrantScope) -> Result<(), GrantError> {
        let GrantScope::Targets { targets } = scope else {
            return Ok(());
        };
        if targets.is_empty() {
            return Err(GrantError::EmptyScope);
        }
        for t in targets {
            let exists = match t {
                GrantTarget::Workspace(id) => db.scope_workspace(id).map_err(db_err)?.is_some(),
                GrantTarget::Repository(id) => db.get_repository(id).map_err(db_err)?.is_some(),
            };
            if !exists {
                let id = match t {
                    GrantTarget::Workspace(id) | GrantTarget::Repository(id) => id,
                };
                return Err(GrantError::UnknownTarget(id.clone()));
            }
        }
        Ok(())
    }

    /// Grant `account` `role` over `scope`, replacing any grant it had,
    /// and apply it to its live sessions in `sessions` at once.
    /// `seen_fingerprint` is the account fingerprint the host user was
    /// shown and compared (spaces optional); it must match the pinned
    /// account's, or nothing is granted. A grant narrower than the whole
    /// machine pauses the factories the person started, as
    /// [`Self::revoke`] does.
    pub fn grant(
        &self,
        account: Uuid,
        seen_fingerprint: &str,
        role: Role,
        scope: GrantScope,
        display_name: Option<String>,
        sessions: Option<&SessionRegistry>,
    ) -> Result<PersonGrant, GrantError> {
        check_scoped_role(role, &scope)?;
        let (fingerprint, pinned_name) = self.pinned_fingerprint(account)?;
        crate::relay::device_log::check_fingerprint(seen_fingerprint, &fingerprint)
            .map_err(|_| GrantError::FingerprintMismatch)?;
        let db = self.open()?;
        Self::check_targets(&db, &scope)?;
        let (whole_machine, targets) = scope.rows();
        let paused = db
            .relay_grant_put(&PersonGrantRow {
                relay_origin: self.origin.as_str().to_string(),
                account_id: account.to_string(),
                account_fingerprint: fingerprint,
                display_name: display_name.or(pinned_name),
                role: role.as_str().to_string(),
                whole_machine,
                targets,
                created_at: String::new(),
                updated_at: String::new(),
            })
            .map_err(db_err)?;
        self.apply(sessions, account);
        self.report_paused(account, &paused);
        self.get(account)?.ok_or(GrantError::NoGrant)
    }

    /// Change `account`'s role, keeping its scope; live sessions follow at
    /// once (`role_changed`).
    pub fn set_role(
        &self,
        account: Uuid,
        role: Role,
        sessions: Option<&SessionRegistry>,
    ) -> Result<PersonGrant, GrantError> {
        let current = self.get(account)?.ok_or(GrantError::NoGrant)?;
        check_scoped_role(role, &current.scope)?;
        let changed = self
            .open()?
            .relay_grant_set_role(self.origin.as_str(), &account.to_string(), role.as_str())
            .map_err(db_err)?;
        if !changed {
            return Err(GrantError::NoGrant);
        }
        self.apply(sessions, account);
        self.get(account)?.ok_or(GrantError::NoGrant)
    }

    /// Remove `account`'s grant. Its live sessions end at once
    /// (`access_revoked`, no grace, no resume). Returns whether it had one.
    /// The factories the person created or last resumed pause in the same
    /// write (D102), before the sessions end and their runs are stopped,
    /// so no run is started in a stopped one's place.
    pub fn revoke(
        &self,
        account: Uuid,
        sessions: Option<&SessionRegistry>,
    ) -> Result<bool, GrantError> {
        let (removed, paused) = self
            .open()?
            .relay_grant_delete(self.origin.as_str(), &account.to_string())
            .map_err(db_err)?;
        self.apply(sessions, account);
        self.report_paused(account, &paused);
        Ok(removed)
    }

    fn report_paused(&self, account: Uuid, factories: &[String]) {
        if factories.is_empty() {
            return;
        }
        tracing::info!(target: "claudette::relay", %account, ?factories, "paused the factories a person started: they no longer have the whole machine");
        if let Some(notify) = &self.factories_paused {
            notify(factories);
        }
    }

    fn apply(&self, sessions: Option<&SessionRegistry>, account: Uuid) {
        if let Some(registry) = sessions {
            apply_to_sessions(registry, &GrantsAccess::new(self.clone(), None), account);
        }
    }

    /// The role and scope `account` holds, if its grant was given to the
    /// identity whose fingerprint is `account_fingerprint`. Fails closed:
    /// an unreadable database or a stored role this build does not know
    /// is no access.
    pub fn resolve(&self, account: Uuid, account_fingerprint: &str) -> Option<(Role, Scope)> {
        let grant = self.get(account).ok()??;
        if grant.account_fingerprint != account_fingerprint {
            tracing::warn!(target: "claudette::relay", %account, "a person grant was given to another identity of this account; refusing");
            return None;
        }
        let scope = grant.scope.to_scope();
        // D67, for rows written before the cap (or by hand): a scoped
        // grant never carries more than Viewer.
        let role = if scope.is_machine() {
            grant.role
        } else {
            grant.role.min(MAX_SCOPED_ROLE)
        };
        Some((role, scope))
    }

    /// Whether every connect of another account waits for approval.
    pub fn ask_before_join(&self) -> bool {
        self.open()
            .ok()
            .and_then(|db| db.get_app_setting(SETTING_ASK_BEFORE_JOIN).ok().flatten())
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1"))
    }

    pub fn set_ask_before_join(&self, on: bool) -> Result<(), GrantError> {
        self.open()?
            .set_app_setting(SETTING_ASK_BEFORE_JOIN, if on { "true" } else { "false" })
            .map_err(db_err)
    }

    /// Refuse `role` over `scope` before an invite carrying them is created
    /// at the relay: the D67 cap and the targets this machine has. Nothing
    /// is written.
    pub fn check_proposal(&self, role: Role, scope: &GrantScope) -> Result<(), GrantError> {
        check_scoped_role(role, scope)?;
        Self::check_targets(&self.open()?, scope)
    }

    /// Record the role and scope invite `invite_id` proposes, for the host
    /// to confirm once someone accepts it. Expires with the invite (at
    /// most [`MAX_PROPOSAL_TTL_MS`]).
    pub fn propose_for_invite(
        &self,
        invite_id: Uuid,
        role: Role,
        scope: GrantScope,
        expires_at_ms: u64,
    ) -> Result<InviteProposal, GrantError> {
        self.propose(invite_id, None, None, None, role, scope, expires_at_ms)
    }

    /// [`Self::propose_for_invite`] for a team invite, recording its team
    /// and target so the host can match the teammate who joined (#1128).
    /// A link invite (`target` `None`) also records `prior_members`, the
    /// accounts the team had when the invite was created (#1268): only
    /// someone who joined later can have used the link.
    #[allow(clippy::too_many_arguments)]
    pub fn propose_for_team_invite(
        &self,
        invite_id: Uuid,
        team_id: Uuid,
        target: Option<Uuid>,
        prior_members: &[Uuid],
        role: Role,
        scope: GrantScope,
        expires_at_ms: u64,
    ) -> Result<InviteProposal, GrantError> {
        let prior = target.is_none().then(|| prior_members.to_vec());
        self.propose(
            invite_id,
            Some(team_id),
            target,
            prior,
            role,
            scope,
            expires_at_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn propose(
        &self,
        invite_id: Uuid,
        team_id: Option<Uuid>,
        target: Option<Uuid>,
        prior_members: Option<Vec<Uuid>>,
        role: Role,
        scope: GrantScope,
        expires_at_ms: u64,
    ) -> Result<InviteProposal, GrantError> {
        check_scoped_role(role, &scope)?;
        let db = self.open()?;
        Self::check_targets(&db, &scope)?;
        // Writes prune; reads (the People list's poll) never write.
        let _ = db.relay_invite_proposal_prune(i64::try_from(now_ms()).unwrap_or(i64::MAX));
        let expires_at_ms = expires_at_ms.min(now_ms().saturating_add(MAX_PROPOSAL_TTL_MS));
        let (whole_machine, _) = scope.rows();
        let targets = match &scope {
            GrantScope::WholeMachine => Vec::new(),
            GrantScope::Targets { targets } => targets.clone(),
        };
        let row = InviteProposalRow {
            relay_origin: self.origin.as_str().to_string(),
            invite_id: invite_id.to_string(),
            role: role.as_str().to_string(),
            whole_machine,
            targets_json: serde_json::to_string(&targets).map_err(db_err)?,
            expires_at_ms: i64::try_from(expires_at_ms).unwrap_or(i64::MAX),
            team_id: team_id.map(|t| t.to_string()),
            target_account_id: target.map(|t| t.to_string()),
            prior_members_json: prior_members
                .map(|m| serde_json::to_string(&m.iter().map(Uuid::to_string).collect::<Vec<_>>()))
                .transpose()
                .map_err(db_err)?,
        };
        db.relay_invite_proposal_put(&row).map_err(db_err)?;
        proposal_from_row(row).ok_or_else(|| GrantError::NoProposal(invite_id.to_string()))
    }

    /// The proposal invite `invite_id` carries, if it has not expired.
    /// Reads only.
    pub fn invite_proposal(&self, invite_id: Uuid) -> Result<Option<InviteProposal>, GrantError> {
        let now = now_ms();
        Ok(self
            .open()?
            .relay_invite_proposal_get(self.origin.as_str(), &invite_id.to_string())
            .map_err(db_err)?
            .and_then(proposal_from_row)
            .filter(|p| p.expires_at_ms >= now))
    }

    /// Every proposal that has not expired, oldest first, for the host to
    /// confirm against the teammates who joined (#1128). Reads only: the
    /// People list polls this, and expired rows are pruned by writes.
    pub fn open_proposals(&self) -> Result<Vec<InviteProposal>, GrantError> {
        let now = now_ms();
        Ok(self
            .open()?
            .relay_invite_proposal_list(self.origin.as_str())
            .map_err(db_err)?
            .into_iter()
            .filter_map(proposal_from_row)
            .filter(|p| p.expires_at_ms >= now)
            .collect())
    }

    /// The host user confirmed that `account` (who accepted invite
    /// `invite_id`, and whose fingerprint they compared as
    /// `seen_fingerprint`) gets what the invite proposed: create the
    /// grant, apply it to live sessions, and use up the proposal.
    ///
    /// A team invite's proposal (#1268) is for its target only, or, for a
    /// link, only for an account `team_members` (the team as listed now)
    /// holds that was not in the team when the invite was created.
    /// `team_members` `None` (the team is not listed) refuses it.
    #[allow(clippy::too_many_arguments)]
    pub fn confirm_invite(
        &self,
        invite_id: Uuid,
        account: Uuid,
        seen_fingerprint: &str,
        display_name: Option<String>,
        sessions: Option<&SessionRegistry>,
        team_members: Option<&[Uuid]>,
    ) -> Result<PersonGrant, GrantError> {
        let row = self
            .open()?
            .relay_invite_proposal_get(self.origin.as_str(), &invite_id.to_string())
            .map_err(db_err)?
            .ok_or_else(|| GrantError::NoProposal(invite_id.to_string()))?;
        let proposal =
            proposal_from_row(row).ok_or_else(|| GrantError::NoProposal(invite_id.to_string()))?;
        if proposal.expires_at_ms < now_ms() {
            return Err(GrantError::ProposalExpired);
        }
        check_confirmation(&proposal, account, team_members)?;
        let grant = self.grant(
            account,
            seen_fingerprint,
            proposal.role,
            proposal.scope,
            display_name,
            sessions,
        )?;
        self.discard_invite(invite_id)?;
        Ok(grant)
    }

    /// Forget invite `invite_id`'s proposal (declined or withdrawn).
    pub fn discard_invite(&self, invite_id: Uuid) -> Result<bool, GrantError> {
        self.open()?
            .relay_invite_proposal_delete(self.origin.as_str(), &invite_id.to_string())
            .map_err(db_err)
    }
}

/// Whether `account` may be confirmed for `proposal` (#1268). A proposal
/// without a team (an invite outside teams, #1126) names nobody and is
/// left to the host's fingerprint comparison.
fn check_confirmation(
    proposal: &InviteProposal,
    account: Uuid,
    team_members: Option<&[Uuid]>,
) -> Result<(), GrantError> {
    if proposal.team_id.is_none() {
        return Ok(());
    }
    let account_text = account.to_string();
    if let Some(target) = &proposal.target_account_id {
        if *target != account_text {
            return Err(GrantError::WrongPerson);
        }
    } else {
        // A link: never someone who was already a member, and never anyone
        // when the proposal does not record who was.
        match &proposal.prior_member_ids {
            Some(prior) if !prior.contains(&account_text) => {}
            _ => return Err(GrantError::ExistingMember),
        }
    }
    if !team_members.is_some_and(|m| m.contains(&account)) {
        return Err(GrantError::NotInTeam);
    }
    Ok(())
}

/// A stored proposal, or `None` when its role is one this build does not
/// know or its targets do not parse (fail closed: nothing to confirm).
fn proposal_from_row(row: InviteProposalRow) -> Option<InviteProposal> {
    let role = row.role.parse::<Role>().ok()?;
    let scope = if row.whole_machine {
        GrantScope::WholeMachine
    } else {
        GrantScope::Targets {
            targets: serde_json::from_str(&row.targets_json).ok()?,
        }
    };
    Some(InviteProposal {
        invite_id: row.invite_id,
        role,
        scope,
        expires_at_ms: u64::try_from(row.expires_at_ms).unwrap_or(0),
        team_id: row.team_id,
        target_account_id: row.target_account_id,
        prior_member_ids: match row.prior_members_json {
            Some(json) => Some(serde_json::from_str(&json).ok()?),
            None => None,
        },
    })
}

/// [`GuestAccess`] over [`PersonGrants`], with the host user's approvals
/// when there is a UI to ask (`None`: a headless host refuses every
/// connect while "ask me before anyone joins" is on).
pub struct GrantsAccess {
    grants: PersonGrants,
    approvals: Option<Arc<JoinApprovals>>,
}

impl GrantsAccess {
    pub fn new(grants: PersonGrants, approvals: Option<Arc<JoinApprovals>>) -> Self {
        Self { grants, approvals }
    }
}

#[async_trait::async_trait]
impl GuestAccess for GrantsAccess {
    fn resolve(&self, account: Uuid, account_fingerprint: &str) -> Option<(Role, Scope)> {
        self.grants.resolve(account, account_fingerprint)
    }

    fn relay_origin(&self) -> Option<String> {
        Some(self.grants.origin.as_str().to_string())
    }

    fn ask_before_join(&self) -> bool {
        self.grants.ask_before_join()
    }

    async fn approve_join(&self, request: JoinRequest) -> bool {
        match &self.approvals {
            Some(a) => a.ask(request).await,
            None => {
                tracing::info!(target: "claudette::relay", "refused a connect: approval is required and nobody can approve on this host");
                false
            }
        }
    }

    fn workspace_in_scope(&self, scope: &Scope, workspace_id: &str) -> bool {
        let Ok(db) = Database::open(&self.grants.db_path) else {
            return false;
        };
        db.scope_workspace(workspace_id)
            .ok()
            .flatten()
            .is_some_and(|w| scope.allows_workspace_of(&w.id, &w.repository_id))
    }
}
