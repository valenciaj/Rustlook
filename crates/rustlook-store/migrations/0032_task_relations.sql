-- Subtasks, dependencies and labels of the tasks. `depends_on` (UIDs) and `labels`: one per line.
ALTER TABLE tasks ADD COLUMN parent_uid TEXT;
ALTER TABLE tasks ADD COLUMN depends_on TEXT NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN labels TEXT NOT NULL DEFAULT '';

-- Those already synced did not store them: the next sync reads their calendars again.
UPDATE calendars SET reminders_read = 0 WHERE has_tasks AND dav_account_id IS NOT NULL;
