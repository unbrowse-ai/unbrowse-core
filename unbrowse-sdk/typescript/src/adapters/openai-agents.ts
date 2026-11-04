/**
 * Unbrowse as OpenAI Agents SDK tools: `new Agent({ name, instructions, tools: unbrowseTools() })`. Each answers the
 * node's JSON as text, as the MCP server would (`buildTools` in core.ts says how). The tools aren't strict: a route's
 * `inputs` is an open map, which strict mode can't describe.
 */
import { tool, type FunctionTool } from "@openai/agents";
import type { UnbrowseNode, UnbrowseNodeOptions } from "../client.js";
import { asText, buildTools, type UnbrowseToolsOptions } from "./core.js";

export { DEFAULT_TOOLS, TOOLS, type ToolName, type UnbrowseToolsOptions } from "./core.js";

/** The Unbrowse tools as OpenAI Agents function tools. */
export function unbrowseTools(node?: UnbrowseNode | UnbrowseNodeOptions, opts: UnbrowseToolsOptions = {}): FunctionTool[] {
  return buildTools(
    node,
    opts,
    (spec, run) =>
      tool({
        name: spec.name,
        description: spec.description,
        parameters: { ...spec.inputSchema, additionalProperties: true as const },
        strict: false,
        execute: async (input: unknown) => asText(await run(input)),
      }) as unknown as FunctionTool,
  );
}
