-- Noticias (RSS/Atom): canales suscritos y sus entradas.
CREATE TABLE feeds (
    id             INTEGER PRIMARY KEY,
    url            TEXT NOT NULL UNIQUE,
    title          TEXT NOT NULL DEFAULT '',
    -- Nombre puesto por el usuario (gana al del canal).
    custom_title   TEXT,
    site_url       TEXT,
    description    TEXT NOT NULL DEFAULT '',
    folder         TEXT,
    -- NULL = los minutos generales de [feeds] en config.toml.
    update_minutes INTEGER,
    paused         INTEGER NOT NULL DEFAULT 0,
    etag           TEXT,
    last_modified  TEXT,
    last_checked   TEXT,
    last_error     TEXT,
    created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);

-- Las entradas borradas o caducadas se quedan como «lápida» (deleted = 1, sin
-- contenido) mientras el canal las siga publicando, para no traerlas otra vez.
CREATE TABLE feed_items (
    id         INTEGER PRIMARY KEY,
    feed_id    INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
    guid       TEXT NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    link       TEXT,
    author     TEXT,
    published  TEXT,
    fetched_at TEXT NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    is_read    INTEGER NOT NULL DEFAULT 0,
    is_starred INTEGER NOT NULL DEFAULT 0,
    deleted    INTEGER NOT NULL DEFAULT 0,
    UNIQUE (feed_id, guid)
);
CREATE INDEX feed_items_by_date ON feed_items (feed_id, deleted, COALESCE(published, fetched_at));
