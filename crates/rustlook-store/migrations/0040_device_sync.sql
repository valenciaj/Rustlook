-- SPDX-License-Identifier: GPL-3.0-or-later
-- Sync between the user's devices: what is known of each item and what was last sent and read.
CREATE TABLE sync_records (
    -- Group of kinds that travel in the same file ('mail', 'calendar'...).
    part     TEXT NOT NULL,
    kind     TEXT NOT NULL,
    -- The same on every device, unlike the ids.
    key      TEXT NOT NULL,
    -- `rustlook_core::device_sync::Record` as JSON.
    record   TEXT NOT NULL,
    -- The item here, as it was last read (JSON); to know what has changed since then. NULL: it
    -- is not here (deleted, or its account or folder is missing).
    shadow   TEXT,
    local_id INTEGER,
    PRIMARY KEY (kind, key)
);
CREATE INDEX sync_records_part ON sync_records (part);

-- Parts that this device already shares. `hash`: content last sent. `mark`: random text in the
-- last file sent, to tell it from that of another device with the same id (a copied disk).
CREATE TABLE sync_parts (
    part TEXT PRIMARY KEY,
    hash TEXT,
    mark TEXT
);

-- Files in the storage as they were last read. `device_name` and `saved_at` come from inside.
CREATE TABLE sync_files (
    name        TEXT PRIMARY KEY,
    version     TEXT NOT NULL,
    device      TEXT NOT NULL,
    device_name TEXT NOT NULL,
    saved_at    TEXT NOT NULL
);

CREATE TABLE sync_device (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    device    TEXT NOT NULL,
    last_sync TEXT
);
