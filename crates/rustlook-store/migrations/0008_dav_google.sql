-- Calendario y contactos de una cuenta de correo con OAuth (Google): se entra con su
-- token en vez de con contraseña.
ALTER TABLE dav_accounts ADD COLUMN mail_account_id INTEGER
    REFERENCES accounts(id) ON DELETE CASCADE;
