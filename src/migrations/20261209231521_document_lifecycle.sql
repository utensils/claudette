-- Documents: lifecycle status and metadata (#1215).
--
-- Every column has a default or is nullable, so documents written by the
-- previous release read as `draft` with empty metadata. `reviewers` and
-- `links` hold JSON arrays. Only the store writes `status`,
-- `proposed_status`, `superseded_by`, `accepted_at` and `accepted_version`;
-- agents and the CLI cannot set `accepted` or `superseded` (D5).
ALTER TABLE documents ADD COLUMN status TEXT NOT NULL DEFAULT 'draft';
ALTER TABLE documents ADD COLUMN proposed_status TEXT;
ALTER TABLE documents ADD COLUMN author TEXT;
-- API name `for`.
ALTER TABLE documents ADD COLUMN audience TEXT;
ALTER TABLE documents ADD COLUMN reviewers TEXT NOT NULL DEFAULT '[]';
ALTER TABLE documents ADD COLUMN links TEXT NOT NULL DEFAULT '[]';
ALTER TABLE documents ADD COLUMN supersedes TEXT;
ALTER TABLE documents ADD COLUMN superseded_by TEXT;
ALTER TABLE documents ADD COLUMN accepted_at TEXT;
ALTER TABLE documents ADD COLUMN accepted_version INTEGER;
