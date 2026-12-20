-- Reglas: acción nueva «poner etiqueta». SQLite no deja cambiar un CHECK, así
-- que se rehace la tabla conservando los datos.
CREATE TABLE rules_new (
    id               INTEGER PRIMARY KEY,
    name             TEXT NOT NULL,
    account_id       INTEGER REFERENCES accounts(id) ON DELETE CASCADE,
    field            TEXT NOT NULL CHECK (field IN ('from','to','subject')),
    contains         TEXT NOT NULL,
    action           TEXT NOT NULL CHECK (action IN ('move','mark_read','flag','delete','label')),
    target_folder_id INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    label_id         INTEGER REFERENCES labels(id) ON DELETE CASCADE,
    enabled          INTEGER NOT NULL DEFAULT 1
);
INSERT INTO rules_new (id, name, account_id, field, contains, action, target_folder_id, enabled)
    SELECT id, name, account_id, field, contains, action, target_folder_id, enabled FROM rules;
DROP TABLE rules;
ALTER TABLE rules_new RENAME TO rules;
