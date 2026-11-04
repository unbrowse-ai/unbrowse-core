// The types the modules share, and nothing else: the Worker's bindings, the part of D1 the worker calls, and the one
// shape every reader answers in.

/** The part of a D1 statement the worker calls. `first` answers the first row, or null when there is none.
 *  @typedef {{ bind(...values: unknown[]): Statement, first(): Promise<Record<string, unknown> | null>, run(): Promise<unknown> }} Statement */
/** The part of a D1 database the worker calls.
 *  @typedef {{ prepare(sql: string): Statement, batch(statements: Statement[]): Promise<unknown[]> }} Database */

/** The Worker's bindings (wrangler.jsonc) and secret. D1 is always bound; reports also need the repository they are
 *  filed in and the token that files them, and answer 503 until both are set.
 *  @typedef {{ TELEMETRY_DB: Database, REPORTS_REPO?: string, GITHUB_TOKEN?: string }} Env */

/** What every `readX` answers: `{ error }` when it refuses, or `{ value }`, ready to use. `E` is the refusal: a reason,
 *  or the answer that refuses a request.
 *  @template T @template [E=string]
 *  @typedef {{ error: E, value?: undefined } | { error?: undefined, value: T }} Read */

export {};
