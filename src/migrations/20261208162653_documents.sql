-- Documents: HTML pages agents publish, kept as insert-only versions.
--
-- No foreign key points at repositories, workspaces, chat_sessions or
-- chat_messages: a document outlives what made it, so each row stores those
-- ids plus a snapshot of the repository and workspace names. The HTML itself
-- lives in files under <data_dir>/documents/<document-id>/<number>.html.
CREATE TABLE IF NOT EXISTS documents (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    current_version INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    -- rowid of this document's row in documents_fts.
    search_rowid INTEGER,
    harness TEXT,
    repository_id TEXT,
    repository_name TEXT,
    workspace_id TEXT,
    workspace_name TEXT,
    chat_session_id TEXT,
    chat_message_id TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_documents_updated ON documents(updated_at);
CREATE UNIQUE INDEX IF NOT EXISTS idx_documents_search_rowid ON documents(search_rowid);

CREATE TABLE IF NOT EXISTS document_versions (
    id TEXT PRIMARY KEY,
    document_id TEXT NOT NULL REFERENCES documents(id),
    number INTEGER NOT NULL,
    source TEXT NOT NULL,
    restored_from INTEGER,
    change_summary TEXT,
    harness TEXT,
    repository_id TEXT,
    repository_name TEXT,
    workspace_id TEXT,
    workspace_name TEXT,
    chat_session_id TEXT,
    chat_message_id TEXT,
    byte_size INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    word_count INTEGER NOT NULL DEFAULT 0,
    text_content TEXT NOT NULL DEFAULT '',
    hosts TEXT NOT NULL DEFAULT '[]',
    warnings TEXT NOT NULL DEFAULT '[]',
    created_at TEXT NOT NULL
);
-- Backs the base-version check: two writers can never both add number N.
CREATE UNIQUE INDEX IF NOT EXISTS idx_document_versions_number
    ON document_versions(document_id, number);
CREATE INDEX IF NOT EXISTS idx_document_versions_session
    ON document_versions(chat_session_id);
CREATE INDEX IF NOT EXISTS idx_document_versions_workspace
    ON document_versions(workspace_id);
CREATE INDEX IF NOT EXISTS idx_document_versions_repository
    ON document_versions(repository_id);

-- Versions are history: never rewritten, never removed. The insert guard
-- also stops `INSERT OR REPLACE`, whose implicit delete skips delete
-- triggers.
CREATE TRIGGER IF NOT EXISTS document_versions_no_replace
BEFORE INSERT ON document_versions
WHEN EXISTS (
    SELECT 1 FROM document_versions
    WHERE id = NEW.id OR (document_id = NEW.document_id AND number = NEW.number)
)
BEGIN
    SELECT RAISE(ABORT, 'document version already exists');
END;
CREATE TRIGGER IF NOT EXISTS document_versions_no_update
BEFORE UPDATE ON document_versions
BEGIN
    SELECT RAISE(ABORT, 'document versions are immutable');
END;
CREATE TRIGGER IF NOT EXISTS document_versions_no_delete
BEFORE DELETE ON document_versions
BEGIN
    SELECT RAISE(ABORT, 'document versions are immutable');
END;

CREATE TABLE IF NOT EXISTS document_tags (
    document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    tag TEXT NOT NULL COLLATE NOCASE,
    position INTEGER NOT NULL,
    PRIMARY KEY (document_id, tag)
);
CREATE INDEX IF NOT EXISTS idx_document_tags_tag ON document_tags(tag);

-- Search index, one row per document (rowid = documents.search_rowid):
-- title, description, tags and the visible text of the current version.
-- Kept in step by the store inside the same transaction as each write.
CREATE VIRTUAL TABLE IF NOT EXISTS documents_fts USING fts5(
    document_id UNINDEXED,
    title,
    description,
    tags,
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);
