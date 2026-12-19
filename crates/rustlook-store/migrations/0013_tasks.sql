-- Tareas (VTODO). Viven en un calendario, como en CalDAV, y se sincronizan igual que
-- los eventos (href/etag/dirty; los borrados van a dav_deleted con kind 'calendar').
CREATE TABLE tasks (
    id           INTEGER PRIMARY KEY,
    calendar_id  INTEGER NOT NULL REFERENCES calendars(id) ON DELETE CASCADE,
    uid          TEXT NOT NULL,
    summary      TEXT NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    -- Fecha límite en UTC (RFC 3339); con all_day solo cuenta el día.
    due_at       TEXT,
    all_day      INTEGER NOT NULL DEFAULT 0,
    priority     INTEGER NOT NULL DEFAULT 0 CHECK (priority BETWEEN 0 AND 9),
    status       TEXT NOT NULL DEFAULT 'needs_action'
                 CHECK (status IN ('needs_action', 'in_process', 'completed', 'cancelled')),
    percent      INTEGER NOT NULL DEFAULT 0 CHECK (percent BETWEEN 0 AND 100),
    completed_at TEXT,
    href         TEXT,
    etag         TEXT,
    dirty        INTEGER NOT NULL DEFAULT 0,
    UNIQUE (calendar_id, uid)
);
CREATE INDEX tasks_due ON tasks (status, due_at);

-- Qué guarda cada calendario. Los remotos lo dicen al descubrirlos
-- (supported-calendar-component-set); Google y Microsoft solo eventos.
ALTER TABLE calendars ADD COLUMN has_events INTEGER NOT NULL DEFAULT 1;
ALTER TABLE calendars ADD COLUMN has_tasks INTEGER NOT NULL DEFAULT 1;
UPDATE calendars SET has_tasks = 0 WHERE dav_account_id IN
    (SELECT id FROM dav_accounts WHERE mail_account_id IS NOT NULL);
