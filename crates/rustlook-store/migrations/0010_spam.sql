-- Filtro de correo no deseado: palabras aprendidas y qué se aprendió de cada mensaje.
CREATE TABLE spam_tokens (
    token TEXT PRIMARY KEY,
    spam  INTEGER NOT NULL DEFAULT 0,
    ham   INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

CREATE TABLE spam_totals (
    id   INTEGER PRIMARY KEY CHECK (id = 1),
    spam INTEGER NOT NULL DEFAULT 0,
    ham  INTEGER NOT NULL DEFAULT 0
);
INSERT INTO spam_totals (id) VALUES (1);

-- Clave del mensaje (Message-ID o huella): así marcarlo dos veces no cuenta doble
-- y cambiar de opinión deshace lo aprendido, aunque el mensaje cambie de carpeta.
CREATE TABLE spam_trained (
    message_key TEXT PRIMARY KEY,
    is_spam     INTEGER NOT NULL,
    tokens      TEXT NOT NULL
) WITHOUT ROWID;
