-- Whether the author was acting as this machine's owner when the row was
-- written: an Owner of the whole machine making its own request
-- (`CallerContext::is_owner_acting`). The other columns name the author,
-- not the role it had then, and a role can change later (#1377).
--
-- 0 for rows from before this column: nothing says what role they had, so
-- they are never taken as the owner's word.
ALTER TABLE chat_attributions ADD COLUMN owner_acting INTEGER NOT NULL DEFAULT 0;
