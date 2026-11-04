-- Aggregate questions the events answer. Run one with
--   npm run wrangler -- d1 execute unbrowse-telemetry --remote --command "<query>"

-- Active installs a day (an install is active on a day it started or called a tool).
SELECT date(received_hour, 'unixepoch') AS day, COUNT(DISTINCT install_id) AS installs
FROM events GROUP BY day ORDER BY day DESC LIMIT 30;

-- Tool calls a day, by tool and outcome.
SELECT date(received_hour, 'unixepoch') AS day, tool, outcome, COUNT(*) AS calls
FROM events WHERE event = 'tool_call' GROUP BY day, tool, outcome ORDER BY day DESC, calls DESC;

-- What breaks: failed and refused calls in the last week, by tool and class.
SELECT tool, outcome, error_class, COUNT(*) AS calls
FROM events
WHERE event = 'tool_call' AND outcome != 'ok' AND received_hour >= strftime('%s', 'now', '-7 days')
GROUP BY tool, outcome, error_class ORDER BY calls DESC;

-- Typical and slow call times, by tool, in the last week (the median and the 95th percentile by rank).
WITH c AS (
  SELECT tool, duration_ms,
         ROW_NUMBER() OVER (PARTITION BY tool ORDER BY duration_ms) AS n,
         COUNT(*) OVER (PARTITION BY tool) AS total
  FROM events
  WHERE event = 'tool_call' AND duration_ms IS NOT NULL AND received_hour >= strftime('%s', 'now', '-7 days')
)
SELECT tool, total,
       MIN(CASE WHEN n >= total * 0.5 THEN duration_ms END) AS p50_ms,
       MIN(CASE WHEN n >= total * 0.95 THEN duration_ms END) AS p95_ms
FROM c GROUP BY tool, total ORDER BY total DESC;

-- Versions and systems in use in the last week, by install.
SELECT version, os, COUNT(DISTINCT install_id) AS installs
FROM events WHERE received_hour >= strftime('%s', 'now', '-7 days')
GROUP BY version, os ORDER BY installs DESC;
