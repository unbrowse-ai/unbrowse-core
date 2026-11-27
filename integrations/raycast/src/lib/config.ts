import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

export const DEFAULT_NODE_URL = "http://127.0.0.1:7788";

export interface RawPreferences {
  nodeUrl?: string;
  unbrowseDir?: string;
  agentToken?: string;
  ownerToken?: string;
}

export interface ResolvedNodeConfig {
  nodeUrl: string;
  unbrowseDir: string;
  agentToken: string;
  ownerToken: string;
  agentTokenSource: "preference" | "env" | "bridge-grant" | "agent-0" | "missing";
  ownerTokenSource: "preference" | "env" | "owner-file" | "missing";
}

function readTrimmed(path: string): string | null {
  try {
    const raw = readFileSync(path, "utf8").trim();
    return raw.length > 0 ? raw : null;
  } catch {
    return null;
  }
}

export function expandHome(input: string, home: string = homedir()): string {
  const trimmed = input.trim();
  if (!trimmed || trimmed === "~") return home;
  if (trimmed.startsWith("~/")) return join(home, trimmed.slice(2));
  return trimmed;
}

/**
 * Resolves the local Unbrowse node URL and tokens with zero-setup disk discovery:
 *  1. Explicit Raycast preference override
 *  2. Environment variable (`UNBROWSE_NODE`, `UNBROWSE_AGENT_TOKEN`, `UNBROWSE_OWNER_TOKEN`)
 *  3. Local data directory (`~/.unbrowse`, or `UNBROWSE_HOME`):
 *     - Agent token: `bridges/first` -> `bridges/agent-<id>.token`, falling back to `bridges/agent-0.token`
 *     - Owner token: `owner.token`
 */
export function resolveNodeConfig(
  prefs: RawPreferences = {},
  env: Record<string, string | undefined> = process.env,
  home: string = homedir(),
): ResolvedNodeConfig {
  const dirInput = prefs.unbrowseDir?.trim() || env.UNBROWSE_HOME?.trim() || env.UNBROWSE_DIR?.trim() || "~/.unbrowse";
  const unbrowseDir = expandHome(dirInput, home);

  const nodeUrl = (prefs.nodeUrl?.trim() || env.UNBROWSE_NODE?.trim() || DEFAULT_NODE_URL).replace(/\/+$/, "");

  let agentToken = "";
  let agentTokenSource: ResolvedNodeConfig["agentTokenSource"] = "missing";
  const prefAgent = prefs.agentToken?.trim();
  const envAgent = env.UNBROWSE_AGENT_TOKEN?.trim();

  if (prefAgent) {
    agentToken = prefAgent;
    agentTokenSource = "preference";
  } else if (envAgent) {
    agentToken = envAgent;
    agentTokenSource = "env";
  } else {
    const bridgesDir = join(unbrowseDir, "bridges");
    const firstBridge = readTrimmed(join(bridgesDir, "first"));
    // Guard against path traversal in bridges/first
    const safeBridge = firstBridge && /^[A-Za-z0-9._-]+$/.test(firstBridge) ? firstBridge : null;
    const bridgeToken = safeBridge ? readTrimmed(join(bridgesDir, `agent-${safeBridge}.token`)) : null;
    if (bridgeToken) {
      agentToken = bridgeToken;
      agentTokenSource = "bridge-grant";
    } else {
      const fallbackToken = readTrimmed(join(bridgesDir, "agent-0.token"));
      if (fallbackToken) {
        agentToken = fallbackToken;
        agentTokenSource = "agent-0";
      }
    }
  }

  let ownerToken = "";
  let ownerTokenSource: ResolvedNodeConfig["ownerTokenSource"] = "missing";
  const prefOwner = prefs.ownerToken?.trim();
  const envOwner = env.UNBROWSE_OWNER_TOKEN?.trim();

  if (prefOwner) {
    ownerToken = prefOwner;
    ownerTokenSource = "preference";
  } else if (envOwner) {
    ownerToken = envOwner;
    ownerTokenSource = "env";
  } else {
    const fileOwner = readTrimmed(join(unbrowseDir, "owner.token"));
    if (fileOwner) {
      ownerToken = fileOwner;
      ownerTokenSource = "owner-file";
    }
  }

  return {
    nodeUrl,
    unbrowseDir,
    agentToken,
    ownerToken,
    agentTokenSource,
    ownerTokenSource,
  };
}
