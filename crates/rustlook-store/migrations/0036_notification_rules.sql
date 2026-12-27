-- Exceptions to the notification switches, by order: the first one that matches decides.
CREATE TABLE notification_rules (
    id          INTEGER PRIMARY KEY,
    position    INTEGER NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('mail','event','task','news')),
    action      TEXT NOT NULL CHECK (action IN ('notify','urgent','mute')),
    account_id  INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id   INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    sender      TEXT NOT NULL DEFAULT '',
    priority    TEXT CHECK (priority IN ('high','normal','low')),
    calendar_id INTEGER REFERENCES calendars(id) ON DELETE CASCADE,
    feed_id     INTEGER REFERENCES feeds(id) ON DELETE CASCADE,
    enabled     INTEGER NOT NULL DEFAULT 1
);
