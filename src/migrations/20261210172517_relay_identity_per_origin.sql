-- Device identity and relay settings per relay origin (issue #1176, D68).
--
-- Before this, an install had one device key for every relay (keychain
-- account `relay-device-identity:<instance>`), so two relay operators could
-- link the user's devices by it. Now each relay origin gets its own key,
-- under a keychain account derived from the instance and the origin.
--
-- relay_identity_schemes: which keychain account an origin's key is filed
-- under. `legacy` is the old instance-wide account; an origin without a row
-- uses its own per-origin account. Only this migration writes `legacy`: the
-- relays that already know the old key keep it, so nothing re-enrols and old
-- tokens and pairings keep working. Those are every origin this install is
-- enrolled with (an own pin) and, on an install enrolled nowhere, the
-- configured relay (`relay_url`, stored canonical by the app), which may
-- have seen the key in a sign-in or an enrolment that had not finished. An
-- install enrolled on one relay whose URL points at another does not hand
-- the old key to that other relay. The keychain item itself is not touched.
-- The keychain account name is resolved in Rust (`relay::identities`),
-- never stored, so a copied data directory never shares a key.
CREATE TABLE IF NOT EXISTS relay_identity_schemes (
    relay_origin TEXT NOT NULL PRIMARY KEY,
    scheme       TEXT NOT NULL CHECK (scheme IN ('legacy', 'origin')),
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);

INSERT OR IGNORE INTO relay_identity_schemes (relay_origin, scheme)
SELECT DISTINCT relay_origin, 'legacy' FROM relay_pins WHERE is_own = 1;

-- `rtrim(trim(value), '/')` here and in the parking insert below: one
-- spelling of the configured relay for both. Anything else non-canonical is
-- re-keyed in Rust on first use (`relay::identities::canonicalize_schemes`).
INSERT OR IGNORE INTO relay_identity_schemes (relay_origin, scheme)
SELECT rtrim(trim(value), '/'), 'legacy' FROM app_settings
 WHERE key = 'relay_url' AND rtrim(trim(value), '/') <> ''
   AND NOT EXISTS (SELECT 1 FROM relay_pins WHERE is_own = 1);

-- relay_origin_settings: the per-relay settings (`relay_direct_connections`,
-- `relay_ask_before_join`) of relays other than the configured one. The
-- configured relay's values stay in `app_settings` under the same keys, so
-- every reader and the remote write protection of the `relay_` prefix are
-- unchanged; switching relays parks the old relay's values here and restores
-- the new one's. The values in `app_settings` stay where they are: they are
-- the configured relay's. Before this, they applied to every relay, so each
-- other relay this install is enrolled with gets a parked copy and keeps
-- them when the user switches to it.
CREATE TABLE IF NOT EXISTS relay_origin_settings (
    relay_origin TEXT NOT NULL,
    key          TEXT NOT NULL,
    value        TEXT NOT NULL,
    updated_at   TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (relay_origin, key)
);

INSERT OR IGNORE INTO relay_origin_settings (relay_origin, key, value)
SELECT s.relay_origin, a.key, a.value
  FROM relay_identity_schemes s
  JOIN app_settings a
    ON a.key IN ('relay_direct_connections', 'relay_ask_before_join')
 WHERE s.scheme = 'legacy'
   AND s.relay_origin <> COALESCE(
         (SELECT rtrim(trim(value), '/') FROM app_settings WHERE key = 'relay_url'), '');
