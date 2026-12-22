-- A factory is creating a workspace in this repository right now (its lead's,
-- or a worker's). The workspace and its chat exist before the factory's own
-- rows name them, so until then remote access treats every workspace of the
-- repository created since the hold as the factory's. A row is deleted when
-- the creation ends; one left by a crash stops counting after a day.
CREATE TABLE IF NOT EXISTS factory_workspace_holds (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    repository_id TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_factory_workspace_holds_repository
    ON factory_workspace_holds(repository_id);
