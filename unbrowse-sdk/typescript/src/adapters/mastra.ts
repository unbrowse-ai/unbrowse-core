/**
 * Unbrowse as Mastra tools: `new Agent({ name, instructions, model, tools: unbrowseTools() })`. Each answers the
 * node's JSON object, as the MCP server would (`buildTools` in core.ts says how).
 */
import { createTool } from "@mastra/core/tools";
import type { UnbrowseNode, UnbrowseNodeOptions } from "../client.js";
import { buildToolSet, type UnbrowseToolsOptions } from "./core.js";

export { DEFAULT_TOOLS, TOOLS, type ToolName, type UnbrowseToolsOptions } from "./core.js";

/** A Mastra tool as `createTool` makes one. */
export type MastraTool = ReturnType<typeof createTool>;

/** The Unbrowse tools as Mastra tools, keyed by tool name (`unbrowse_do`, ...), as an agent's `tools` takes them. */
export function unbrowseTools(node?: UnbrowseNode | UnbrowseNodeOptions, opts: UnbrowseToolsOptions = {}): Record<string, MastraTool> {
  return buildToolSet(
    node,
    opts,
    (spec, run) =>
      createTool({
        id: spec.name,
        description: spec.description,
        inputSchema: spec.inputSchema as Parameters<typeof createTool>[0]["inputSchema"],
        // A Mastra tool answers an object: the node's JSON is one, and so is a failure's `{ error, code }`.
        execute: async (input: unknown) => (await run(input)) as Record<string, unknown>,
      }) as MastraTool,
  );
}
