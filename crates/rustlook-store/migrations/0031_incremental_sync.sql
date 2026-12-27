-- SPDX-License-Identifier: GPL-3.0-or-later
-- What was last seen on the server, to ask only for what has changed since then.

-- Mail: HIGHESTMODSEQ of the folder (CONDSTORE, RFC 7162). NULL: compare every message.
ALTER TABLE folders ADD COLUMN modseq INTEGER;

-- A change made here may not have reached the server: that folder is compared in full next time.
-- The sync writes `modseq` last, after its own changes.
CREATE TRIGGER messages_flags_modseq AFTER UPDATE OF seen, flagged, answered, draft ON messages
BEGIN
    UPDATE folders SET modseq = NULL WHERE id = NEW.folder_id AND modseq IS NOT NULL;
END;
CREATE TRIGGER messages_delete_modseq AFTER DELETE ON messages
BEGIN
    UPDATE folders SET modseq = NULL WHERE id = OLD.folder_id AND modseq IS NOT NULL;
END;
CREATE TRIGGER keywords_insert_modseq AFTER INSERT ON message_keywords
BEGIN
    UPDATE folders SET modseq = NULL WHERE modseq IS NOT NULL
        AND id = (SELECT folder_id FROM messages WHERE id = NEW.message_id);
END;
CREATE TRIGGER keywords_delete_modseq AFTER DELETE ON message_keywords
BEGIN
    UPDATE folders SET modseq = NULL WHERE modseq IS NOT NULL
        AND id = (SELECT folder_id FROM messages WHERE id = OLD.message_id);
END;

-- Calendars and address books: version of the collection (CTag) and where to continue from
-- (sync-token, RFC 6578).
ALTER TABLE calendars ADD COLUMN sync_version TEXT;
ALTER TABLE calendars ADD COLUMN sync_token TEXT;
ALTER TABLE address_books ADD COLUMN sync_version TEXT;
ALTER TABLE address_books ADD COLUMN sync_token TEXT;
