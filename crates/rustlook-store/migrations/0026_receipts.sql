-- Read receipts (MDN, RFC 8098).

-- Receipts that arrive are messages too, but they do not count as a reply.
ALTER TABLE messages ADD COLUMN is_receipt INTEGER NOT NULL DEFAULT 0;

-- Receipts received. `original_id` is the Message-ID of the message they are about.
CREATE TABLE receipts (
    account_id  INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    original_id TEXT NOT NULL,
    email       TEXT NOT NULL COLLATE NOCASE,
    name        TEXT,
    kind        TEXT NOT NULL,
    at          TEXT NOT NULL,
    PRIMARY KEY (account_id, original_id, email)
);

-- What was decided about the receipts asked for, by Message-ID: it must hold when the message
-- is moved or downloaded again.
CREATE TABLE receipt_answers (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    answer     TEXT NOT NULL,
    PRIMARY KEY (account_id, message_id)
);
