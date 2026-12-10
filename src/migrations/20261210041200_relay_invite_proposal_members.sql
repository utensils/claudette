-- The members a team had when this machine created a link invite to it
-- (issue #1268): a JSON array of account ids. Only someone who joined after
-- the invite was created can be the person who used the link, so the host
-- is never offered, and core refuses, a grant for an existing member. NULL
-- for proposals written before this column existed and for targeted
-- invites, which name their person; a link proposal without it cannot be
-- confirmed for anyone.
ALTER TABLE relay_invite_proposals ADD COLUMN prior_members_json TEXT;
