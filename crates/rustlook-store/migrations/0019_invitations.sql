-- Meeting invitations (iTIP).

-- Meetings organized from here. `uid` is the one the guests know: the event's own one may change
-- when it syncs. `sent_when` and `sent_details` are what the guests were last told.
CREATE TABLE meetings (
    event_id     INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
    account_id   INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    uid          TEXT NOT NULL,
    sequence     INTEGER NOT NULL DEFAULT 0,
    sent_when    TEXT NOT NULL DEFAULT '',
    sent_details TEXT NOT NULL DEFAULT ''
);
CREATE INDEX meetings_uid ON meetings (account_id, uid);

CREATE TABLE meeting_guests (
    event_id   INTEGER NOT NULL REFERENCES meetings(event_id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    email      TEXT NOT NULL COLLATE NOCASE,
    name       TEXT,
    status     TEXT NOT NULL DEFAULT 'NEEDS-ACTION',
    -- When they wrote their answer (RFC 3339): an older one does not replace it.
    replied_at TEXT,
    PRIMARY KEY (event_id, email)
);

-- Invitations received, once answered or cancelled. `occurrence` is '' or, when it is about a
-- single day of a recurring meeting, that day.
CREATE TABLE invitations (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    uid        TEXT NOT NULL,
    occurrence TEXT NOT NULL DEFAULT '',
    organizer  TEXT NOT NULL DEFAULT '',
    -- Version of the invitation: revision and when it was written (RFC 3339).
    sequence   INTEGER NOT NULL DEFAULT 0,
    stamp      TEXT NOT NULL,
    response   TEXT,
    cancelled  INTEGER NOT NULL DEFAULT 0,
    event_id   INTEGER REFERENCES events(id) ON DELETE SET NULL,
    PRIMARY KEY (account_id, uid, occurrence)
);
CREATE INDEX invitations_event ON invitations (event_id);
