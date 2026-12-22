-- Junk mail filter: learned words and what was learned from each message.
CREATE TABLE spam_tokens (
    token TEXT PRIMARY KEY,
    spam  INTEGER NOT NULL DEFAULT 0,
    ham   INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE spam_totals (
    id   INTEGER PRIMARY KEY CHECK (id = 1),
    spam INTEGER NOT NULL DEFAULT 0,
    ham  INTEGER NOT NULL DEFAULT 0
);
INSERT INTO spam_totals (id) VALUES (1);

-- Message key (Message-ID or fingerprint): that way marking it twice does not count
-- double and changing your mind undoes what was learned, even if the message moves.
CREATE TABLE spam_trained (
    message_key TEXT PRIMARY KEY,
    is_spam     INTEGER NOT NULL,
    tokens      TEXT NOT NULL
) WITHOUT ROWID;
