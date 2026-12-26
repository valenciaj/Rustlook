-- Contact groups. They only live on this computer: they are not synced.
CREATE TABLE contact_groups (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL
);

-- Without contact_id, an address that is not in the address book.
CREATE TABLE contact_group_members (
    group_id   INTEGER NOT NULL REFERENCES contact_groups(id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    contact_id INTEGER REFERENCES contacts(id) ON DELETE CASCADE,
    name       TEXT,
    email      TEXT NOT NULL,
    PRIMARY KEY (group_id, position)
);
CREATE INDEX contact_group_members_contact ON contact_group_members (contact_id);
