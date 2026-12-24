-- S3 storage. `remote_key` is the path in the bucket of an uploaded attachment; its `data` is
-- NULL if no local copy is kept.
ALTER TABLE attachments ADD COLUMN remote_key TEXT;
CREATE INDEX attachments_remote ON attachments(remote_key) WHERE remote_key IS NOT NULL;

-- Objects to delete from the bucket because their attachment is gone.
CREATE TABLE remote_trash (
    key TEXT PRIMARY KEY
);
CREATE TRIGGER attachments_remote_trash AFTER DELETE ON attachments
WHEN old.remote_key IS NOT NULL
BEGIN
    INSERT OR IGNORE INTO remote_trash (key) VALUES (old.remote_key);
END;

-- Files uploaded to share them with a link.
CREATE TABLE shared_files (
    id         INTEGER PRIMARY KEY,
    key        TEXT NOT NULL UNIQUE,
    filename   TEXT NOT NULL,
    size       INTEGER NOT NULL,
    url        TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT
);
