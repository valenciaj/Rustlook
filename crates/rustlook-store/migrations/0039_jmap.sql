-- SPDX-License-Identifier: GPL-3.0-or-later
-- Accounts that use JMAP (RFC 8620) in place of IMAP and SMTP.

-- NULL: the account uses IMAP and SMTP.
ALTER TABLE accounts ADD COLUMN jmap_url TEXT;
ALTER TABLE accounts ADD COLUMN jmap_username TEXT;
ALTER TABLE accounts ADD COLUMN jmap_login TEXT;

-- JMAP identifies messages with a text, not with a number: this is the UID given to each one. They
-- are kept after the message is deleted, so that a number is never used twice.
CREATE TABLE jmap_emails (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    uid        INTEGER NOT NULL,
    email_id   TEXT NOT NULL,
    PRIMARY KEY (account_id, uid),
    UNIQUE (account_id, email_id)
) WITHOUT ROWID;

-- States of the mail, numbered to keep them in `folders.modseq`.
CREATE TABLE jmap_states (
    number     INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    state      TEXT NOT NULL,
    UNIQUE (account_id, state)
);
