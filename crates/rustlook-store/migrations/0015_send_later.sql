-- SPDX-License-Identifier: GPL-3.0-or-later
-- Send later and follow-up reminders.

-- Messages waiting for their time. `message` is the OutgoingMessage as JSON
-- (attachments included), encrypted with the rest of the database.
CREATE TABLE scheduled_messages (
    id             INTEGER PRIMARY KEY,
    account_id     INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    send_at        TEXT NOT NULL,
    message        TEXT NOT NULL,
    follow_up_days INTEGER,
    status         TEXT NOT NULL DEFAULT 'pending'
                   CHECK (status IN ('pending','sending','failed')),
    attempts       INTEGER NOT NULL DEFAULT 0,
    last_error     TEXT,
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);
CREATE INDEX scheduled_messages_due ON scheduled_messages(status, send_at);

-- Sent messages awaiting a reply.
CREATE TABLE follow_ups (
    id         INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    subject    TEXT NOT NULL DEFAULT '',
    recipients TEXT NOT NULL DEFAULT '[]',
    sent_at    TEXT NOT NULL,
    due_at     TEXT NOT NULL,
    notified   INTEGER NOT NULL DEFAULT 0,
    replied_at TEXT,
    dismissed  INTEGER NOT NULL DEFAULT 0,
    UNIQUE (account_id, message_id)
);
CREATE INDEX follow_ups_due ON follow_ups(due_at);
CREATE INDEX IF NOT EXISTS messages_in_reply_to ON messages(in_reply_to);
