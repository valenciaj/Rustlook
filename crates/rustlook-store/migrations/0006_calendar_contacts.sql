-- Calendars, events, address books and contacts (Phase 4).
CREATE TABLE calendars (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    color      TEXT,
    account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    remote_id  TEXT
);

-- Times in UTC as RFC 3339 text (YYYY-MM-DDTHH:MM:SSZ): they sort as text.
CREATE TABLE events (
    id          INTEGER PRIMARY KEY,
    calendar_id INTEGER NOT NULL REFERENCES calendars(id) ON DELETE CASCADE,
    uid         TEXT NOT NULL,
    summary     TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    location    TEXT NOT NULL DEFAULT '',
    start_at    TEXT NOT NULL,
    end_at      TEXT NOT NULL,
    all_day     INTEGER NOT NULL DEFAULT 0,
    rrule       TEXT,
    etag        TEXT,
    UNIQUE (calendar_id, uid)
);
CREATE INDEX events_range ON events (calendar_id, start_at, end_at);

CREATE TABLE address_books (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    account_id INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    remote_id  TEXT
);

-- emails and phones: one value per line.
CREATE TABLE contacts (
    id              INTEGER PRIMARY KEY,
    address_book_id INTEGER NOT NULL REFERENCES address_books(id) ON DELETE CASCADE,
    uid             TEXT NOT NULL,
    full_name       TEXT NOT NULL,
    emails          TEXT NOT NULL DEFAULT '',
    phones          TEXT NOT NULL DEFAULT '',
    organization    TEXT NOT NULL DEFAULT '',
    notes           TEXT NOT NULL DEFAULT '',
    etag            TEXT,
    UNIQUE (address_book_id, uid)
);

-- Local calendar and address book to start with. `Store::migrate` translates the names.
INSERT INTO calendars (name, color) VALUES ('Personal', '#3584e4');
INSERT INTO address_books (name) VALUES ('Contacts');
