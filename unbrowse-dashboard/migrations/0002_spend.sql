-- What each run spent on each UTC day ([{ "day": "2026-11-28", "usd": 1.5 }]): a run's attempts can spend on different
-- days, and the seven-day total counts each day's spend, not the whole run on the day it ended. A row from before this
-- holds '[]' and counts on its finished_at.
ALTER TABLE runs ADD COLUMN spend TEXT NOT NULL DEFAULT '[]';
