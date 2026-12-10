-- Documents: an index of the decision blocks in each document (#1221).
--
-- One row per valid `cd-decision` block in a document's current version, in
-- document order. The store rewrites a document's rows in the same
-- transaction as every content write and restore. Only the block's own
-- fields are stored; the document's title, status, author and
-- `superseded_by` are joined in when the index is read, so metadata changes
-- and accepts never touch it. `rejected` holds a JSON array of strings.
CREATE TABLE IF NOT EXISTS document_decisions (
    document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    position INTEGER NOT NULL,
    decided TEXT NOT NULL,
    because TEXT NOT NULL,
    rejected TEXT NOT NULL DEFAULT '[]',
    revisit_if TEXT,
    supersedes TEXT,
    PRIMARY KEY (document_id, position)
);

-- The version the document's decision rows were built from. NULL for
-- documents written before the index existed; the store indexes any
-- document whose value differs from `current_version` (lazily, before the
-- index is read), which also heals rows left stale by an older build.
ALTER TABLE documents ADD COLUMN decisions_version INTEGER;
