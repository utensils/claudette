-- Relay path counters (issue #1130, relay phase 4): which path each
-- relayed session ran on, for how long, and how many bytes it carried.
-- Kept on this machine only, for the Settings > Relay "Connections"
-- panel and `claudette relay stats`. Nothing here is ever sent anywhere.
--
-- One `relay_path_sessions` row per logical session and side (`host`:
-- this machine served it; `guest`: this machine connected to another).
-- `session_id` is a random id this machine made for the row, not the
-- logical session id (that one is logged next to the peer address and
-- stored next to the device in `chat_attributions`, so it could join a
-- row to who connected). A session that resumes after a dropped
-- transport keeps its counters and adds to the same row. A row is
-- written only once a transport attached.
-- No device, account, name, fingerprint or address is stored: counts and
-- durations only.
--
-- Path kinds: `pipe` (through the relay), `direct` (direct WSS after an
-- upgrade) and `iroh` (reserved; not built yet, always zero). `side`,
-- `last_path` and `path` have no CHECK: the Rust side
-- (`relay::path_stats`) validates them, as `chat_attributions` does.
--
-- Rows are written when a session changes path or ends, and once a
-- minute while it is live. Retention: rows untouched for 90 days are
-- deleted, and at most 5,000 sessions are kept (oldest first), pruned on
-- every write.
CREATE TABLE IF NOT EXISTS relay_path_sessions (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id         TEXT    NOT NULL,
    side               TEXT    NOT NULL,
    started_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL,
    ended_at_ms        INTEGER,
    last_path          TEXT    NOT NULL,
    upgrade_offers     INTEGER NOT NULL DEFAULT 0,
    upgrade_attempts   INTEGER NOT NULL DEFAULT 0,
    upgrade_successes  INTEGER NOT NULL DEFAULT 0,
    upgrade_failures   INTEGER NOT NULL DEFAULT 0,
    fallbacks          INTEGER NOT NULL DEFAULT 0,
    UNIQUE (side, session_id)
);

CREATE INDEX IF NOT EXISTS idx_relay_path_sessions_updated
    ON relay_path_sessions (updated_at_ms);

-- Time and bytes per path of one session. Bytes are what crossed this
-- machine's socket for the session: Noise ciphertext on the pipe, the
-- WebSocket message payloads on a direct connection.
CREATE TABLE IF NOT EXISTS relay_path_usage (
    session_row  INTEGER NOT NULL REFERENCES relay_path_sessions(id) ON DELETE CASCADE,
    path         TEXT    NOT NULL,
    duration_ms  INTEGER NOT NULL DEFAULT 0,
    bytes_in     INTEGER NOT NULL DEFAULT 0,
    bytes_out    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_row, path)
);
