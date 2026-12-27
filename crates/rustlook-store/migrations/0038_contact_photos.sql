-- Pictures of the contacts, apart from them so that listing contacts does not read them.
CREATE TABLE contact_photos (
    contact_id INTEGER PRIMARY KEY REFERENCES contacts(id) ON DELETE CASCADE,
    data       BLOB NOT NULL
);
-- 0: the pictures of this address book have not been asked for to its server yet.
ALTER TABLE address_books ADD COLUMN photos_read INTEGER NOT NULL DEFAULT 0;
