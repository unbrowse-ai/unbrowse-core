// A stand-in for D1 on Node's own SQLite, loaded with ../schema.sql, so the worker's SQL runs as written. Only the
// calls the worker makes (src/types.js Database and Statement): prepare, bind, first, run and batch, which like D1's
// runs its statements as one transaction.

import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";

/** `fails`: every call throws, as D1 down. `failOn(sql)`: the calls whose SQL it says yes to throw, as one write lost.
 *  `rows(sql, ...values)` reads the database back for a test. */
export function d1({ fails = false, failOn = () => false } = {}) {
  const db = new DatabaseSync(":memory:");
  db.exec(readFileSync(new URL("../schema.sql", import.meta.url), "utf8"));
  const statement = (sql, values = []) => ({
    sql,
    values,
    bind: (...v) => statement(sql, v),
    async first() {
      if (fails || failOn(sql)) throw new Error("D1 is down");
      return db.prepare(sql).get(...values) ?? null;
    },
    async run() {
      if (fails || failOn(sql)) throw new Error("D1 is down");
      db.prepare(sql).run(...values);
      return { success: true };
    },
  });
  return {
    prepare: (sql) => statement(sql),
    async batch(statements) {
      db.exec("BEGIN");
      try {
        const out = [];
        for (const s of statements) out.push(await s.run());
        db.exec("COMMIT");
        return out;
      } catch (e) {
        db.exec("ROLLBACK");
        throw e;
      }
    },
    rows: (sql, ...values) => db.prepare(sql).all(...values),
  };
}
