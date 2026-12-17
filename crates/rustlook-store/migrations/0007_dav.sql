-- Cuentas CalDAV/CardDAV y estado de sincronización.
CREATE TABLE dav_accounts (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    url       TEXT NOT NULL,
    username  TEXT NOT NULL,
    last_sync TEXT
);

ALTER TABLE calendars ADD COLUMN dav_account_id INTEGER
    REFERENCES dav_accounts(id) ON DELETE CASCADE;
ALTER TABLE address_books ADD COLUMN dav_account_id INTEGER
    REFERENCES dav_accounts(id) ON DELETE CASCADE;

-- href: URL del recurso en el servidor; dirty: cambiado aquí y sin subir.
ALTER TABLE events ADD COLUMN href TEXT;
ALTER TABLE events ADD COLUMN dirty INTEGER NOT NULL DEFAULT 0;
ALTER TABLE contacts ADD COLUMN href TEXT;
ALTER TABLE contacts ADD COLUMN dirty INTEGER NOT NULL DEFAULT 0;

-- Borrados aquí que hay que borrar también en el servidor.
CREATE TABLE dav_deleted (
    id            INTEGER PRIMARY KEY,
    kind          TEXT NOT NULL CHECK (kind IN ('calendar', 'addressbook')),
    collection_id INTEGER NOT NULL,
    href          TEXT NOT NULL,
    etag          TEXT
);
