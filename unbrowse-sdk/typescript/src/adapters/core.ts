// `unbrowse/tools`: what every framework adapter shares, which tools to give and running one against the node. Each
// adapter (ai-sdk.ts, langchain.ts, mastra.ts, openai-agents.ts) only wraps these in its framework's tool type; the
// tools themselves (TOOLS) are generated into tools.ts.
import { UnbrowseNode, type UnbrowseNodeOptions } from "../client.js";
import { BrowserMissingError, UnbrowseError, browserFacts, errorFor, type ErrorCode } from "../errors.js";
import { inputStrings } from "../args.js";
import type { AgentPrimitives, PrimitiveArgs } from "../generated.js";
import { TOOLS, type ToolName, type ToolSpec } from "./tools.js";

export { TOOLS, type ToolName, type ToolSpec, type InputSchema } from "./tools.js";

/**
 * The tools an adapter gives when `include` is left out. The rest come only when `include` names them: `browse`
 * (driving the node's browser by hand), `judge` (saying a route's answer was right or wrong, which `do`'s description
 * asks of a model that has it), `report`, `verify_candidates` and `verify`.
 */
export const DEFAULT_TOOLS: readonly ToolName[] = ["do", "search", "call", "logins", "whoami"];

export type UnbrowseToolsOptions = {
  /**
   * Which tools to give, by name with or without `unbrowse_`: `["do", "search"]`. Defaults to `DEFAULT_TOOLS`. Add
   * `"browse"` for pages that need clicks or typing: `[...DEFAULT_TOOLS, "browse"]`.
   */
  include?: readonly (ToolName | `unbrowse_${ToolName}`)[];
};

/**
 * A failed tool call, as the MCP server answers one (`{ error }`), with the client's `code` for it: an `ErrorCode`, or
 * `error` for a failure that wasn't the node's (a framework's, a bug's).
 */
export type ToolError = { error: string; code: ErrorCode | "error" | (string & {}); hint?: string };

/** The client the tools use: the one given, one made from the options given, or `new Unbrowse()` (env). */
export function nodeOf(node?: UnbrowseNode | UnbrowseNodeOptions): UnbrowseNode {
  return node instanceof UnbrowseNode ? node : new UnbrowseNode(node ?? {});
}

/** The tools `include` asks for, in the order it names them; an unknown name throws, naming the ones there are. */
export function selectTools(opts: UnbrowseToolsOptions = {}): ToolSpec[] {
  const names = opts.include ?? DEFAULT_TOOLS;
  return names.map((n) => {
    const short = n.startsWith("unbrowse_") ? n.slice("unbrowse_".length) : n;
    // Own keys only: a name a caller passes is never read as one of Object's (`constructor`).
    const spec = Object.hasOwn(TOOLS, short) ? TOOLS[short as ToolName] : undefined;
    if (!spec) throw errorFor(`no Unbrowse tool ${n}: there are ${Object.keys(TOOLS).join(", ")}`, 0, "bad_request");
    return spec;
  });
}

/** @deprecated The same as `selectTools`, under its earlier name (legacy.ts). */
export const chosen = selectTools;

/** @internal What runs one tool against the node: its input in, the answer the model reads out. */
export type RunTool = (input: unknown) => Promise<unknown>;

/**
 * @internal What every adapter's `unbrowseTools(node?, opts?)` is made of. Each tool is the node's MCP tool of the same
 * name, with its description and input schema, and answers what the MCP server would: the node's JSON, or `{ error,
 * code }` when a call fails, so the model reads what went wrong. `node` defaults to `new Unbrowse()`, which reads
 * `UNBROWSE_NODE` and `UNBROWSE_AGENT_TOKEN`.
 *
 * One framework tool per tool `include` asks for, in its order: `make` wraps each spec, with the call that runs it
 * against `node` (the client given, one made from the options given, or `new Unbrowse()`).
 */
export function buildTools<T>(node: UnbrowseNode | UnbrowseNodeOptions | undefined, opts: UnbrowseToolsOptions, make: (spec: ToolSpec, run: RunTool) => T): T[] {
  const client = nodeOf(node);
  return selectTools(opts).map((spec) => make(spec, (input) => runTool(client, spec, input)));
}

/** @internal The same tools keyed by name (`unbrowse_do`, ...), for a framework that takes a tool set. */
export function buildToolSet<T>(node: UnbrowseNode | UnbrowseNodeOptions | undefined, opts: UnbrowseToolsOptions, make: (spec: ToolSpec, run: RunTool) => T): Record<string, T> {
  return Object.fromEntries(buildTools(node, opts, (spec, run) => [spec.name, make(spec, run)] as const));
}

// A node without a browser can still call the routes it has and other contributors' routes; only walking a page it
// hasn't learned needs one. A node that has the browser add-on names the case itself (`code: "browser_missing"` in its
// answer, which this client raises as BrowserMissingError) and says how to get the browser (`install`); an older node
// says it only in its words, which the pattern catches.
const NO_BROWSER = /has no browser|downloading its browser/i;
const WORKS_WITHOUT_BROWSER = "unbrowse_do still calls the routes the node has, and routes other contributors list for the site";

function browserHint(e: UnbrowseError): string {
  // The class reads the node's answer; another copy's error, or an older node's words, are read the same way here.
  const facts = e instanceof BrowserMissingError ? { browser: e.browser, install: e.install } : browserFacts(e.body);
  if (facts.browser === "installing") return `The node is fetching its browser now: try again in a minute. Meanwhile ${WORKS_WITHOUT_BROWSER}.`;
  if (typeof facts.install === "string") return `This node has no browser, so it can't walk a page it hasn't learned. ${WORKS_WITHOUT_BROWSER}; the owner gets the browser with \`${facts.install}\` on the node's machine.`;
  return `This node has no browser, so it can't walk a page it hasn't learned. ${WORKS_WITHOUT_BROWSER}; ask the owner to install Chrome, or to download Chrome for Testing in the Unbrowse app's Settings, for the rest.`;
}

/** A thrown error as the tool's answer, so the model reads what went wrong instead of the run crashing. */
export function toolError(e: unknown): ToolError {
  if (e instanceof UnbrowseError) {
    // The class, or the code alone for an error made by another copy of this package (which isn't this one's class).
    const missing = e instanceof BrowserMissingError || e.code === "browser_missing" || NO_BROWSER.test(e.message);
    return { error: e.message, code: missing ? "browser_missing" : e.code, ...(missing && { hint: browserHint(e) }) };
  }
  return { error: e instanceof Error ? e.message : String(e), code: "error" };
}

/** A string-valued map (a route's inputs): the node takes strings, and a model may send a number or a boolean. */
const isStringMap = (s: Record<string, unknown> | undefined) =>
  s?.type === "object" && (s.additionalProperties as { type?: string } | undefined)?.type === "string";

/** The model's arguments as the node takes them: nulls (non-strict mode's "left out") dropped, input maps as strings. */
function argsOf(spec: ToolSpec, input: unknown): Record<string, unknown> {
  const args: Record<string, unknown> = {};
  for (const [k, v] of Object.entries((input ?? {}) as Record<string, unknown>)) {
    if (v === null || v === undefined) continue;
    const stringMap = isStringMap(spec.inputSchema.properties[k]) && typeof v === "object";
    args[k] = stringMap ? inputStrings(v as Record<string, string | number | boolean>) : v;
  }
  return args;
}

/**
 * Runs one tool against the node and answers what the MCP server would: the node's own JSON, in its snake case, or
 * `{ error, code }` when the call fails. It never throws for a failed call.
 */
export async function runTool(node: UnbrowseNode, spec: ToolSpec, input: unknown): Promise<unknown> {
  try {
    const args = argsOf(spec, input);
    // As the MCP server answers a call missing an argument it needs.
    const missing = spec.inputSchema.required.find((k) => args[k] === undefined || args[k] === "");
    if (missing) return { error: `${spec.name} needs ${missing}`, code: "bad_request" } satisfies ToolError;
    // Every page this client opens is in its own session, as the MCP server keeps each client's: a session the model
    // names is one of this client's.
    if ("session" in spec.inputSchema.properties) args.session = node.sessionFor(typeof args.session === "string" ? args.session : undefined);
    // The arguments are the model's, checked against the tool's schema above: the node checks them again.
    const tool = spec.name as keyof AgentPrimitives;
    return await node.primitive(tool, args as PrimitiveArgs<typeof tool>);
  } catch (e) {
    return toolError(e);
  }
}

/** The answer as text, for frameworks whose tools answer a string. */
export function asText(v: unknown): string {
  return typeof v === "string" ? v : JSON.stringify(v ?? null);
}
