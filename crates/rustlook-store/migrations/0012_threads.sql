-- SPDX-License-Identifier: GPL-3.0-or-later
-- Conversation threads: References header and an index of cited Message-IDs.

-- References as is (Message-IDs with <> separated by spaces).
ALTER TABLE messages ADD COLUMN refs TEXT NOT NULL DEFAULT '';

-- Every Message-ID a message cites (In-Reply-To and References), to find the
-- replies to a message without scanning the whole table.
CREATE TABLE message_refs (
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    ref        TEXT NOT NULL,
    PRIMARY KEY (message_id, ref)
) WITHOUT ROWID;
CREATE INDEX message_refs_ref ON message_refs(ref);

-- Messages already stored only have In-Reply-To; References will arrive when downloaded again.
INSERT OR IGNORE INTO message_refs (message_id, ref)
    SELECT id, in_reply_to FROM messages WHERE in_reply_to IS NOT NULL AND in_reply_to <> '';
