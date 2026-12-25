-- Extra sender addresses of each account, in the order the user gave them.
CREATE TABLE account_aliases (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    email      TEXT NOT NULL COLLATE NOCASE,
    name       TEXT,
    position   INTEGER NOT NULL,
    PRIMARY KEY (account_id, email)
);
