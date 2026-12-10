-- Teams this account has been seen in on a relay (issue #1268). A redeem
-- that fails quarantines and leaves only teams that look new; a team listed
-- here never looks new, so a relay that hides one of the user's teams for a
-- while cannot get it quarantined. A row is removed only when the user
-- leaves the team or it is quarantined.
CREATE TABLE IF NOT EXISTS relay_known_teams (
    relay_origin TEXT NOT NULL,
    team_id      TEXT NOT NULL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, team_id)
);
