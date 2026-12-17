-- Reglas que se aplican al correo nuevo de la bandeja de entrada.
CREATE TABLE rules (
    id               INTEGER PRIMARY KEY,
    name             TEXT NOT NULL,
    account_id       INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    field            TEXT NOT NULL CHECK (field IN ('from','to','subject')),
    contains         TEXT NOT NULL,
    action           TEXT NOT NULL CHECK (action IN ('move','mark_read','flag','delete')),
    target_folder_id INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    enabled          INTEGER NOT NULL DEFAULT 1
);
