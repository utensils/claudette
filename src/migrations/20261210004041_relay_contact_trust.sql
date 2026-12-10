-- What a device learned about other accounts on a relay, beyond their pins
-- (relay/PROTOCOL.md section 12.3, issue #1125, decision D71).
--
-- relay_contact_trust: per (relay origin, account), the account fingerprint
-- an invite link named for it (a later first-use pin must match it), a
-- refusal after one of its invites failed the checks (never pinned on first
-- use while set), and how its pin was confirmed ('link', 'compared' or
-- 'first_use'). Public data only: fingerprints and reasons, no secrets.
CREATE TABLE IF NOT EXISTS relay_contact_trust (
    relay_origin         TEXT NOT NULL,
    account_id           TEXT NOT NULL,
    expected_fingerprint TEXT,
    refused_reason       TEXT,
    verified_by          TEXT,
    updated_at           TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, account_id)
);

-- Teams that appeared while a link redeem failed or could not be resolved.
-- Nobody in them is pinned on first use, and the client leaves them.
CREATE TABLE IF NOT EXISTS relay_team_quarantine (
    relay_origin TEXT NOT NULL,
    team_id      TEXT NOT NULL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, team_id)
);
