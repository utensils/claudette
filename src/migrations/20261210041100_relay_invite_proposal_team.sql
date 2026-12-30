-- The team and target account of an invite proposal (issue #1128), so the
-- host can match a teammate who joined to the role and scope the invite
-- proposed and confirm it, after a restart too. NULL for proposals written
-- before this column existed and for link invites' target.
ALTER TABLE relay_invite_proposals ADD COLUMN team_id TEXT;
ALTER TABLE relay_invite_proposals ADD COLUMN target_account_id TEXT;
