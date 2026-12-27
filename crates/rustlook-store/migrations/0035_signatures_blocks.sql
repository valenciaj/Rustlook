-- Several signatures for each account, with formatting. The one it had becomes its default.
CREATE TABLE signatures (
    id         INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    body       TEXT NOT NULL,
    html       TEXT,
    -- Images of the HTML, as a JSON list.
    images     TEXT NOT NULL DEFAULT '[]',
    is_default INTEGER NOT NULL DEFAULT 0,
    position   INTEGER NOT NULL,
    UNIQUE (account_id, name)
);
INSERT INTO signatures (account_id, name, body, is_default, position)
    SELECT id, 'Main', signature, 1, 0 FROM accounts WHERE signature IS NOT NULL;
ALTER TABLE accounts DROP COLUMN signature;

-- Pieces of text to insert in any message.
CREATE TABLE text_blocks (
    id     INTEGER PRIMARY KEY,
    name   TEXT NOT NULL UNIQUE,
    body   TEXT NOT NULL,
    html   TEXT,
    images TEXT NOT NULL DEFAULT '[]'
);

ALTER TABLE templates ADD COLUMN html TEXT;
ALTER TABLE templates ADD COLUMN images TEXT NOT NULL DEFAULT '[]';
