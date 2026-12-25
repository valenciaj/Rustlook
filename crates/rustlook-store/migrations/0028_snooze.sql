-- SPDX-License-Identifier: GPL-3.0-or-later
-- Snoozed messages: hidden from their folder until the chosen time.

-- While it has a value, the message is hidden; when the time comes it goes back to NULL.
ALTER TABLE messages ADD COLUMN snoozed_until TEXT;
-- When it came back: the message is listed as if it had arrived then.
ALTER TABLE messages ADD COLUMN returned_at TEXT;

CREATE INDEX messages_snoozed ON messages(snoozed_until) WHERE snoozed_until IS NOT NULL;
CREATE INDEX messages_folder_listed ON messages(folder_id, COALESCE(returned_at, date) DESC);
