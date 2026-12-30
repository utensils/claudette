-- Teams the user asked to leave on a relay without this device hearing that
-- the relay did it (issues #1374, #1473). The row is written before the
-- leave is sent, so quitting or switching the relay off before the answer
-- does not lose it: the first team list read after the next start settles
-- it. A rejoin deletes the row.
CREATE TABLE IF NOT EXISTS relay_unconfirmed_leaves (
    relay_origin TEXT NOT NULL,
    team_id      TEXT NOT NULL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, team_id)
);
