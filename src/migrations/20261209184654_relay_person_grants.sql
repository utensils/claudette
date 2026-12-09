-- Host person grants for relayed sessions (issue #1126, relay/PROTOCOL.md
-- section 11.5).
--
-- A grant gives another relay account (a person) one role on this
-- machine, over the whole machine or over the listed workspaces and
-- repositories. Grants are keyed by (relay origin, account id) so a later
-- multi-relay phase can bind them per relay without a migration. Each
-- grant records the account fingerprint of the pinned identity it was
-- given to: a re-pinned or substituted account does not inherit it.
--
-- Remote callers can never write these tables: they are reached only
-- through local-only commands (D30).
CREATE TABLE IF NOT EXISTS relay_person_grants (
    relay_origin        TEXT    NOT NULL,
    account_id          TEXT    NOT NULL,
    account_fingerprint TEXT    NOT NULL,
    display_name        TEXT,
    role                TEXT    NOT NULL,
    whole_machine       INTEGER NOT NULL DEFAULT 0,
    created_at          TEXT    NOT NULL DEFAULT (datetime('now')),
    updated_at          TEXT    NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, account_id)
);

-- What a grant that is not whole-machine covers. `role` is reserved for a
-- later per-target role and is NULL today: the person's role applies.
CREATE TABLE IF NOT EXISTS relay_person_grant_targets (
    relay_origin TEXT NOT NULL,
    account_id   TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('workspace', 'repository')),
    target_id    TEXT NOT NULL,
    role         TEXT,
    PRIMARY KEY (relay_origin, account_id, kind, target_id),
    FOREIGN KEY (relay_origin, account_id)
        REFERENCES relay_person_grants (relay_origin, account_id) ON DELETE CASCADE
);

-- The role and scope an invite proposes. Accepting an invite creates no
-- grant: the host confirms first, and only then does the proposal become
-- a grant for the account that joined.
CREATE TABLE IF NOT EXISTS relay_invite_proposals (
    relay_origin  TEXT    NOT NULL,
    invite_id     TEXT    NOT NULL,
    role          TEXT    NOT NULL,
    whole_machine INTEGER NOT NULL DEFAULT 0,
    -- JSON array of {"kind": "workspace" | "repository", "id": "..."}.
    targets       TEXT    NOT NULL DEFAULT '[]',
    expires_at_ms INTEGER NOT NULL,
    created_at    TEXT    NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, invite_id)
);
