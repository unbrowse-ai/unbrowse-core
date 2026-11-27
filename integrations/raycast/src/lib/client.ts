import { getPreferenceValues } from "@raycast/api";
import { resolveNodeConfig, type RawPreferences, type ResolvedNodeConfig } from "./config";
import { RaycastNodeClient } from "./node";

export function getResolvedConfig(): ResolvedNodeConfig {
  const prefs = getPreferenceValues<RawPreferences>();
  return resolveNodeConfig(prefs);
}

export function createNodeClient(): { client: RaycastNodeClient; config: ResolvedNodeConfig } {
  const config = getResolvedConfig();
  return {
    config,
    client: new RaycastNodeClient({
      nodeUrl: config.nodeUrl,
      agentToken: config.agentToken,
      ownerToken: config.ownerToken,
    }),
  };
}
