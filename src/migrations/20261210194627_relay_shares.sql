-- Sharing documents through the relay mailbox (issue #1282,
-- relay/PROTOCOL.md section 21, D76 to D82, D86). New tables only: nothing
-- is added to `documents` or `document_versions` (D82).
--
-- `share_id` and `item_id` are kept here because the protocol needs them
-- (a share thread reuses its `share_id`; a withdraw names the `item_id`;
-- replays are refused by `item_id`). The app never logs them, never puts
-- them in an event or an error, and never returns them to the UI: the UI
-- gets the local `id` handles instead.

-- One share thread per document and audience on one relay and account
-- (section 21.1). `document_id` is local only and never leaves the machine
-- (D81). `target_kind` is who the thread is for: this account's other
-- desktops, one person (`target_id` = their account), or a team
-- (`target_id` = the team).
CREATE TABLE IF NOT EXISTS relay_shares (
    id           TEXT PRIMARY KEY,
    relay_origin TEXT NOT NULL,
    account_id   TEXT NOT NULL,
    share_id     TEXT NOT NULL,
    document_id  TEXT NOT NULL,
    target_kind  TEXT NOT NULL CHECK (target_kind IN ('own_devices', 'person', 'team')),
    target_id    TEXT NOT NULL DEFAULT '',
    created_at   TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (relay_origin, share_id),
    UNIQUE (relay_origin, account_id, document_id, target_kind, target_id)
);

-- One row per item posted for a share. A send of one version is one or more
-- items (split by `mailbox_max_recipients`), grouped by `send_id`, the local
-- handle the UI withdraws by. The row is written before the post, so a
-- crash after the relay stored the item still leaves a way to withdraw it.
CREATE TABLE IF NOT EXISTS relay_share_items (
    item_id      TEXT NOT NULL,
    relay_origin TEXT NOT NULL,
    share_ref    TEXT NOT NULL REFERENCES relay_shares(id) ON DELETE CASCADE,
    send_id      TEXT NOT NULL,
    doc_version  INTEGER NOT NULL,
    recipients   INTEGER NOT NULL,
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    state        TEXT NOT NULL DEFAULT 'posting'
                 CHECK (state IN ('posting', 'posted', 'failed', 'withdrawn')),
    PRIMARY KEY (relay_origin, item_id)
);

CREATE INDEX IF NOT EXISTS idx_relay_share_items_send
    ON relay_share_items (send_id);

-- Documents received from other devices and people (D82). `id` is the local
-- id the `claudette-doc` received namespace and the `document-received`
-- event use. One row per (relay, sender account, share thread). Kept until
-- the user deletes it, whatever the expiry (D81).
CREATE TABLE IF NOT EXISTS relay_received_documents (
    id                TEXT PRIMARY KEY,
    relay_origin      TEXT NOT NULL,
    sender_account_id TEXT NOT NULL,
    sender_name       TEXT,
    from_own_account  INTEGER NOT NULL DEFAULT 0,
    share_id          TEXT NOT NULL,
    latest_version    INTEGER NOT NULL,
    conflicting       INTEGER NOT NULL DEFAULT 0,
    received_at       TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at        TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (relay_origin, sender_account_id, share_id)
);

-- One row per received version. Its HTML is
-- `<data_dir>/received_documents/<received id>/<doc_version>.html`, checked
-- against `byte_size` and `sha256` on every read. `hosts` and `warnings`
-- are this device's own scan (JSON), never the sender's.
CREATE TABLE IF NOT EXISTS relay_received_versions (
    received_id      TEXT NOT NULL REFERENCES relay_received_documents(id) ON DELETE CASCADE,
    doc_version      INTEGER NOT NULL,
    title            TEXT NOT NULL,
    description      TEXT NOT NULL DEFAULT '',
    tags             TEXT NOT NULL DEFAULT '[]',
    sha256           TEXT NOT NULL,
    byte_size        INTEGER NOT NULL,
    hosts            TEXT NOT NULL DEFAULT '[]',
    warnings         TEXT NOT NULL DEFAULT '[]',
    sender_device_id TEXT NOT NULL,
    sent_at          INTEGER NOT NULL,
    expires_at       INTEGER NOT NULL,
    received_at      TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (received_id, doc_version)
);

-- Every mailbox item this device accepted or dropped (section 21.9,
-- "Replays and versions"), kept until `retain_until` (milliseconds since
-- the epoch). A repeat is acknowledged and ignored.
CREATE TABLE IF NOT EXISTS relay_mailbox_seen (
    relay_origin TEXT NOT NULL,
    item_id      TEXT NOT NULL,
    retain_until INTEGER NOT NULL,
    PRIMARY KEY (relay_origin, item_id)
);
