/**
 * Unbrowse as LangChain tools: `createAgent({ model, tools: unbrowseTools() })`, or `model.bindTools(unbrowseTools())`.
 * Each answers the node's JSON as text, as the MCP server would (`buildTools` in core.ts says how).
 */
import { DynamicStructuredTool } from "@langchain/core/tools";
import type { UnbrowseNode, UnbrowseNodeOptions } from "../client.js";
import { asText, buildTools, type UnbrowseToolsOptions } from "./core.js";

export { DEFAULT_TOOLS, TOOLS, type ToolName, type UnbrowseToolsOptions } from "./core.js";

/** The Unbrowse tools as LangChain `DynamicStructuredTool`s. */
export function unbrowseTools(node?: UnbrowseNode | UnbrowseNodeOptions, opts: UnbrowseToolsOptions = {}): DynamicStructuredTool[] {
  return buildTools(
    node,
    opts,
    (spec, run) => new DynamicStructuredTool({ name: spec.name, description: spec.description, schema: spec.inputSchema, func: async (input: unknown) => asText(await run(input)) }),
  );
}
