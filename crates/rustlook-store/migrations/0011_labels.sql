-- SPDX-License-Identifier: GPL-3.0-or-later
-- Coloured labels (IMAP keywords) and virtual folders.

-- IMAP keywords of each message, exactly as they come from the server.
CREATE TABLE message_keywords (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    keyword    TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (message_id, keyword)
);
CREATE INDEX message_keywords_keyword ON message_keywords(keyword);

-- Labels: name and colour for a keyword. `Store::migrate` translates the names.
CREATE TABLE labels (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE COLLATE NOCASE,
    color    TEXT NOT NULL,
    keyword  TEXT NOT NULL UNIQUE COLLATE NOCASE,
    position INTEGER NOT NULL DEFAULT 0
);
INSERT INTO labels (name, color, keyword, position) VALUES
    ('Important', '#e01b24', '$label1', 1),
    ('Work',      '#ff7800', '$label2', 2),
    ('Personal',  '#2ec27e', '$label3', 3),
    ('To-do',     '#3584e4', '$label4', 4),
    ('Later',     '#9141ac', '$label5', 5);

-- Virtual folders: saved searches.
CREATE TABLE saved_searches (
    id               INTEGER PRIMARY KEY,
    name             TEXT NOT NULL,
    query            TEXT NOT NULL DEFAULT '',
    account_id       INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    label_id         INTEGER REFERENCES labels(id) ON DELETE SET NULL,
    unread_only      INTEGER NOT NULL DEFAULT 0,
    flagged_only     INTEGER NOT NULL DEFAULT 0,
    attachments_only INTEGER NOT NULL DEFAULT 0,
    newer_than_days  INTEGER,
    include_trash    INTEGER NOT NULL DEFAULT 0,
    position         INTEGER NOT NULL DEFAULT 0
);
