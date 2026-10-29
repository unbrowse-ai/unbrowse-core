-- The telemetry worker's D1 database. One row per event: its own fields, and the hour it arrived. No IP address,
-- header, country or exact time is kept.
--
--   npx wrangler d1 execute unbrowse-telemetry --remote --file schema.sql

CREATE TABLE IF NOT EXISTS events (
  id INTEGER PRIMARY KEY,
  received_hour INTEGER NOT NULL,  -- Unix seconds, the start of the hour
  event TEXT NOT NULL,
  version TEXT NOT NULL,
  os TEXT NOT NULL,
  install_id TEXT NOT NULL,
  tool TEXT,
  outcome TEXT NOT NULL,
  duration_ms INTEGER,
  error_class TEXT
);

CREATE INDEX IF NOT EXISTS events_by_hour ON events (received_hour, event);
CREATE INDEX IF NOT EXISTS events_by_install ON events (install_id, received_hour);
