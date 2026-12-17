-- Tipo de autenticación por cuenta: 'password' u 'oauth:<proveedor>'.
ALTER TABLE accounts ADD COLUMN auth TEXT NOT NULL DEFAULT 'password';
