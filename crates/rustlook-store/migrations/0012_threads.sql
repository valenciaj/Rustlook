-- SPDX-License-Identifier: GPL-3.0-or-later
-- Hilos de conversación: cabecera References y un índice de Message-ID citados.

-- References tal cual (Message-ID con <> separados por espacios).
ALTER TABLE messages ADD COLUMN refs TEXT NOT NULL DEFAULT '';

-- Cada Message-ID que un mensaje cita (In-Reply-To y References), para encontrar
-- las respuestas a un mensaje sin recorrer toda la tabla.
CREATE TABLE message_refs (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    ref        TEXT NOT NULL,
    PRIMARY KEY (message_id, ref)
) WITHOUT ROWID;
CREATE INDEX message_refs_ref ON message_refs(ref);

-- Los mensajes ya guardados solo tienen In-Reply-To; References llegará al volver a descargarlos.
INSERT OR IGNORE INTO message_refs (message_id, ref)
    SELECT id, in_reply_to FROM messages WHERE in_reply_to IS NOT NULL AND in_reply_to <> '';
