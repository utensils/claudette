-- The sender's identity root (its root device id, base64, as in
-- relay_pins.root_device_id) when a received version was opened (#1304).
-- A received document's trust is the sender pin's trust only while the pin
-- still has this root: a document opened under an identity that has since
-- changed never reads as verified because a new key was verified. Empty
-- for versions stored before this column, which then read as first use.
ALTER TABLE relay_received_versions ADD COLUMN sender_root_device_id TEXT NOT NULL DEFAULT '';
