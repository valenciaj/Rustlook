-- SPDX-License-Identifier: GPL-3.0-or-later
-- More criteria for virtual folders: sender, recipient, dates (YYYY-MM-DD, both included) and
-- size in bytes.
ALTER TABLE saved_searches ADD COLUMN sender TEXT NOT NULL DEFAULT '';
ALTER TABLE saved_searches ADD COLUMN recipient TEXT NOT NULL DEFAULT '';
ALTER TABLE saved_searches ADD COLUMN date_from TEXT;
ALTER TABLE saved_searches ADD COLUMN date_to TEXT;
ALTER TABLE saved_searches ADD COLUMN min_size INTEGER;
ALTER TABLE saved_searches ADD COLUMN max_size INTEGER;
