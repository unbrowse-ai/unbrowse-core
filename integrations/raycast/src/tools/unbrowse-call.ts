import { Action, type Tool } from "@raycast/api";
import { createNodeClient } from "../lib/client";

type Input = {
  /** The Unbrowse route ID returned by unbrowse-search. */
  routeId: string;
  /** Optional JSON object string of input values for the route, e.g. '{"query":"swift"}'. */
  inputsJson?: string;
};

function parseInputsJson(raw?: string): Record<string, unknown> {
  const trimmed = raw?.trim();
  if (!trimmed) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    throw new Error("inputsJson must be valid JSON representing an object.");
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error('inputsJson must be a JSON object (for example \'{"query":"swift"}\').');
  }
  return parsed as Record<string, unknown>;
}

export const confirmation: Tool.Confirmation<Input> = async (input) => {
  const { client } = createNodeClient();
  const displayInputs = input.inputsJson?.trim() || "{}";
  try {
    const [listed, inspected] = await Promise.all([
      client.searchRoutes("").catch(() => []),
      client.inspectRoute(input.routeId),
    ]);
    const listMatch = listed.find((r) => r.id === input.routeId);
    const alsoSends =
      inspected.raw.also_sends ?? (inspected.raw.route as Record<string, unknown> | undefined)?.also_sends;
    const hasSideEffects =
      Boolean(listMatch?.write) || inspected.write || (Array.isArray(alsoSends) && alsoSends.length > 0);
    if (!hasSideEffects) {
      return undefined;
    }
    const site = inspected.site || listMatch?.site || "";
    const what = inspected.what || listMatch?.what || input.routeId;
    return {
      style: Action.Style.Destructive,
      message: `Run write route "${what}" on ${site || input.routeId}?`,
      info: [
        { name: "Route ID", value: input.routeId },
        ...(site ? [{ name: "Site", value: site }] : []),
        { name: "Inputs", value: displayInputs },
      ],
    };
  } catch {
    // Fail safe when route metadata cannot be verified locally before execution.
    return {
      style: Action.Style.Regular,
      message: `Run Unbrowse route "${input.routeId}"?`,
      info: [
        { name: "Route ID", value: input.routeId },
        { name: "Inputs", value: displayInputs },
      ],
    };
  }
};

/**
 * Replay a specific Unbrowse route by ID (`POST /v1/routes/{id}/call`).
 */
export default async function unbrowseCall(input: Input) {
  const inputs = parseInputsJson(input.inputsJson);
  const { client } = createNodeClient();
  return client.callRoute(input.routeId, inputs);
}
