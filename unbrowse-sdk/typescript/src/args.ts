// What goes to the node: this package's camel-case arguments as the agent API takes them. The other way, the node's
// answers read into camel case, is convert.ts.

import type { PrimitiveArgs } from "./generated.js";
import type { PageAsk } from "./types.js";

/** A route's inputs as the node takes them: every value a string. */
export function inputStrings(inputs: Record<string, string | number | boolean>): Record<string, string> {
  return Object.fromEntries(Object.entries(inputs).map(([k, v]) => [k, String(v)]));
}

/** An optional text left empty isn't sent: the node reads a missing one as empty, and some as "not given". */
export function omitEmpty<S extends string>(v: S | undefined): S | undefined {
  return v ? v : undefined;
}

/** Fields asked for, sent only when there are some: an empty list would ask for none. */
export function fieldsArg(fields: string[] | undefined): string[] | undefined {
  return fields?.length ? fields : undefined;
}

/** One page `doPages` asks for, as the node takes it: its inputs as strings. */
export function pageArg(p: PageAsk): { url: string; goal?: string; inputs?: Record<string, string> } {
  return typeof p === "string" ? { url: p } : { url: p.url, goal: omitEmpty(p.goal), inputs: p.inputs && inputStrings(p.inputs) };
}

type ReportTool = NonNullable<PrimitiveArgs<"unbrowse_report">["tool"]>;
const REPORT_TOOLS = new Set<string>(["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"] satisfies ReportTool[]);

/**
 * The tool a report names, as the node takes it: `do` and `unbrowse_do` are both `unbrowse_do`. A name this client
 * doesn't know is sent as given, for the node to take or refuse, so the answer is any string.
 */
export function reportTool(tool: string | undefined): string | undefined {
  if (!tool) return undefined;
  const full = tool.startsWith("unbrowse_") ? tool : `unbrowse_${tool}`;
  return REPORT_TOOLS.has(full) ? full : tool;
}
