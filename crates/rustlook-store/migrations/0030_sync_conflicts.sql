-- Merging what changed here with what changed on the server.
-- `base`: the item as it was on the server before the first change made here (JSON); it says
-- which fields each side has changed. `changed_at`: time of the last change made here.
ALTER TABLE events ADD COLUMN base TEXT;
ALTER TABLE events ADD COLUMN changed_at TEXT;
ALTER TABLE tasks ADD COLUMN base TEXT;
ALTER TABLE tasks ADD COLUMN changed_at TEXT;
ALTER TABLE contacts ADD COLUMN base TEXT;
ALTER TABLE contacts ADD COLUMN changed_at TEXT;
-- What the deleted item was like on the server, to know whether it has really changed there.
ALTER TABLE dav_deleted ADD COLUMN base TEXT;

-- Both sides changed the same: one version is in use and the other one waits here.
CREATE TABLE sync_conflicts (
    id         INTEGER PRIMARY KEY,
    kind       TEXT NOT NULL CHECK (kind IN ('event', 'task', 'contact')),
    item_id    INTEGER NOT NULL,
    -- Fields that clash (JSON list) and the version not in use (JSON).
    fields     TEXT NOT NULL,
    other      TEXT NOT NULL,
    -- The version in use is the one from this computer.
    kept_local INTEGER NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX sync_conflicts_item ON sync_conflicts (kind, item_id);
CREATE TRIGGER events_conflicts AFTER DELETE ON events BEGIN
    DELETE FROM sync_conflicts WHERE kind = 'event' AND item_id = OLD.id;
END;
CREATE TRIGGER tasks_conflicts AFTER DELETE ON tasks BEGIN
    DELETE FROM sync_conflicts WHERE kind = 'task' AND item_id = OLD.id;
END;
CREATE TRIGGER contacts_conflicts AFTER DELETE ON contacts BEGIN
    DELETE FROM sync_conflicts WHERE kind = 'contact' AND item_id = OLD.id;
END;

-- Flags changed here. The first four columns are the flags before the change. `sent`: the server
-- already has them; the row stays until the next sync, so that one under way does not undo them.
CREATE TABLE pending_flags (
    message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    seen       INTEGER NOT NULL,
    flagged    INTEGER NOT NULL,
    answered   INTEGER NOT NULL,
    draft      INTEGER NOT NULL,
    sent       INTEGER NOT NULL DEFAULT 0
);
