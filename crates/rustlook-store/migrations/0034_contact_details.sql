-- Categories (one per line) and custom fields (JSON) of the contacts. NULL categories: the
-- server has not been asked for them yet, so they are not uploaded either.
ALTER TABLE contacts ADD COLUMN categories TEXT;
ALTER TABLE contacts ADD COLUMN custom TEXT NOT NULL DEFAULT '[]';
UPDATE contacts SET categories = '' WHERE href IS NULL;

-- Pairs that look alike and the user said are different people (a < b).
CREATE TABLE contacts_different (
    a INTEGER NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    b INTEGER NOT NULL REFERENCES contacts(id) ON DELETE CASCADE,
    PRIMARY KEY (a, b)
) WITHOUT ROWID;
CREATE INDEX contacts_different_b ON contacts_different (b);
