-- Relay device-log pins (relay/PROTOCOL.md section 6.6).
--
-- One pin per (relay origin, account): the pinned root device, the
-- verified head, and every verified entry, so a later log can be checked
-- for rollback, fork and identity change and only new entries need
-- validating. Pins hold public data only (device public keys and
-- signatures); no secret is ever stored here.
CREATE TABLE IF NOT EXISTS relay_pins (
    relay_origin   TEXT    NOT NULL,
    account_id     TEXT    NOT NULL,
    root_device_id TEXT    NOT NULL,
    head_seq       INTEGER NOT NULL,
    head_hash      TEXT    NOT NULL,
    is_own         INTEGER NOT NULL DEFAULT 0,
    display_name   TEXT,
    pinned_at      TEXT    NOT NULL DEFAULT (datetime('now')),
    updated_at     TEXT    NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, account_id)
);

CREATE TABLE IF NOT EXISTS relay_pin_entries (
    relay_origin TEXT    NOT NULL,
    account_id   TEXT    NOT NULL,
    seq          INTEGER NOT NULL,
    record       BLOB    NOT NULL,
    signature    BLOB    NOT NULL,
    PRIMARY KEY (relay_origin, account_id, seq),
    FOREIGN KEY (relay_origin, account_id)
        REFERENCES relay_pins (relay_origin, account_id) ON DELETE CASCADE
);
