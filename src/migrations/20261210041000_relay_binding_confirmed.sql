-- Whether the fingerprint an invite link bound to an account was confirmed
-- by a redeem whose checks passed (issue #1256). A binding that is not
-- confirmed is tentative: it still decides first-use pins, but a later link
-- for the same account may replace it, so a made-up link cannot lock out
-- the genuine one. A confirmed binding is never replaced.
ALTER TABLE relay_contact_trust ADD COLUMN expected_confirmed INTEGER NOT NULL DEFAULT 0;

-- A pin confirmed through a link's fingerprint had its binding checked.
UPDATE relay_contact_trust
   SET expected_confirmed = 1
 WHERE expected_fingerprint IS NOT NULL AND verified_by = 'link';
