-- Respuesta automática por cuenta y registro para no repetir al mismo remitente.
CREATE TABLE autoreplies (
    account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    enabled    INTEGER NOT NULL DEFAULT 0,
    subject    TEXT NOT NULL DEFAULT '',
    body       TEXT NOT NULL DEFAULT '',
    until      TEXT
);

CREATE TABLE autoreply_log (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    email      TEXT NOT NULL,
    sent_at    TEXT NOT NULL,
    PRIMARY KEY (account_id, email)
);
