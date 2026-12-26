-- Notices before each event.
-- `reminder`: NULL uses the default setting, 'none' never notifies, and a number is the minutes
-- before the start (negative: after it).
ALTER TABLE events ADD COLUMN reminder TEXT;

-- Notices already shown, so that each one appears only once even if Rustlook is restarted.
CREATE TABLE event_reminders_shown (
    event_id  INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    start_at  TEXT NOT NULL,
    remind_at TEXT NOT NULL,
    PRIMARY KEY (event_id, start_at, remind_at)
) WITHOUT ROWID;

-- Calendars synced before this version did not store the events' own notices: the next sync
-- reads all their events again.
ALTER TABLE calendars ADD COLUMN reminders_read INTEGER NOT NULL DEFAULT 0;
