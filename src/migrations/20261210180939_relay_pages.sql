-- Public pages and private links this device published (issue #1283,
-- relay/PROTOCOL.md section 22). One row per page, keyed by the relay's
-- origin and the account that owns it, so another relay or another sign-in
-- never acts on these rows.
--
-- `page_id` is a capability (D83): the app never logs it, puts it in an
-- event or an error, or returns it to the UI except inside a public page's
-- URL. `id` is a local random handle the UI uses instead. No private-link
-- key is stored anywhere: a link is shown once (D83, D85).
--
-- `state` is `pending` from just before a publish is sent until the relay's
-- answer is known; a pending row whose answer never came may be live, and
-- the app offers to unpublish it. `issued_at` is the signed time of the
-- last operation (milliseconds), so a pending row the relay does not list
-- is dropped only once that operation could no longer be accepted.
--
-- `document_id` and `document_version` are local only and never leave the
-- machine (D81). There is no foreign key, so a page outlives its document
-- and can still be unpublished.
CREATE TABLE IF NOT EXISTS relay_pages (
    id               TEXT PRIMARY KEY,
    relay_origin     TEXT NOT NULL,
    account_id       TEXT NOT NULL,
    page_id          TEXT NOT NULL,
    mode             TEXT NOT NULL CHECK (mode IN ('public', 'private_link')),
    document_id      TEXT NOT NULL,
    document_version INTEGER NOT NULL,
    revision         INTEGER NOT NULL,
    expires_at       INTEGER NOT NULL,
    issued_at        INTEGER NOT NULL DEFAULT 0,
    state            TEXT NOT NULL DEFAULT 'live'
                     CHECK (state IN ('live', 'taken_down', 'pending')),
    created_at       TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at       TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (relay_origin, page_id)
);

CREATE INDEX IF NOT EXISTS idx_relay_pages_account
    ON relay_pages (relay_origin, account_id);
