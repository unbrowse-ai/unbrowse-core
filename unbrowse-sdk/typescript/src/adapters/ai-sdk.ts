/**
 * Unbrowse as Vercel AI SDK tools: `generateText({ model, tools: unbrowseTools(), prompt })`. Each answers the node's
 * JSON, as the MCP server would (`buildTools` in core.ts says how).
 */
import { jsonSchema, tool, type Tool } from "ai";
import type { UnbrowseNode, UnbrowseNodeOptions } from "../client.js";
import { buildToolSet, type UnbrowseToolsOptions } from "./core.js";

export { DEFAULT_TOOLS, TOOLS, type ToolName, type UnbrowseToolsOptions } from "./core.js";

/** The Unbrowse tools as an AI SDK tool set, keyed by tool name (`unbrowse_do`, ...). */
export function unbrowseTools(node?: UnbrowseNode | UnbrowseNodeOptions, opts: UnbrowseToolsOptions = {}): Record<string, Tool> {
  return buildToolSet(node, opts, (spec, run) =>
    tool({
      description: spec.description,
      inputSchema: jsonSchema<Record<string, unknown>>(spec.inputSchema as Parameters<typeof jsonSchema>[0]),
      execute: run,
    }),
  );
}
