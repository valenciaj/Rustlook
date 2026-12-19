-- SPDX-License-Identifier: GPL-3.0-or-later
-- Etiquetas de colores (palabras clave IMAP) y carpetas virtuales.

-- Palabras clave IMAP de cada mensaje, tal cual vienen del servidor.
CREATE TABLE message_keywords (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    keyword    TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (message_id, keyword)
);
CREATE INDEX message_keywords_keyword ON message_keywords(keyword);

-- Etiquetas: nombre y color para una palabra clave.
CREATE TABLE labels (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE COLLATE NOCASE,
    color    TEXT NOT NULL,
    keyword  TEXT NOT NULL UNIQUE COLLATE NOCASE,
    position INTEGER NOT NULL DEFAULT 0
);
INSERT INTO labels (name, color, keyword, position) VALUES
    ('Importante', '#e01b24', '$label1', 1),
    ('Trabajo',    '#ff7800', '$label2', 2),
    ('Personal',   '#2ec27e', '$label3', 3),
    ('Por hacer',  '#3584e4', '$label4', 4),
    ('Más tarde',  '#9141ac', '$label5', 5);

-- Carpetas virtuales: búsquedas guardadas.
CREATE TABLE saved_searches (
    id               INTEGER PRIMARY KEY,
    name             TEXT NOT NULL,
    query            TEXT NOT NULL DEFAULT '',
    account_id       INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    label_id         INTEGER REFERENCES labels(id) ON DELETE SET NULL,
    unread_only      INTEGER NOT NULL DEFAULT 0,
    flagged_only     INTEGER NOT NULL DEFAULT 0,
    attachments_only INTEGER NOT NULL DEFAULT 0,
    newer_than_days  INTEGER,
    include_trash    INTEGER NOT NULL DEFAULT 0,
    position         INTEGER NOT NULL DEFAULT 0
);
