// Model spend over a window of days, from the runs the dashboard keeps.

const DAY = 86400_000;

// What the runs spent in the `days` days up to `now` (ms). A run's spend is counted on the UTC day it was spent (its
// `spend`, from each result line's own time), a day counting when any of it falls in the window; a run with no `spend`
// (stored before the record carried it) counts its whole cost on the day it finished.
export function spendSince(runs, now = Date.now(), days = 7) {
  const from = now - days * DAY;
  let total = 0;
  for (const r of runs) {
    if (Array.isArray(r.spend) && r.spend.length) {
      for (const d of r.spend) if (Date.parse(d.day) + DAY > from && Date.parse(d.day) <= now) total += d.usd;
    } else if (typeof r.metrics?.cost_usd === "number" && Date.parse(r.finished_at) >= from) total += r.metrics.cost_usd;
  }
  return Math.round(total * 10000) / 10000;
}
