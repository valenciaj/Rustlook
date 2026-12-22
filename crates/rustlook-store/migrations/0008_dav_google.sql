-- Calendar and contacts of a mail account with OAuth (Google): it signs in with its
-- token instead of a password.
ALTER TABLE dav_accounts ADD COLUMN mail_account_id INTEGER
    REFERENCES accounts(id) ON DELETE CASCADE;
