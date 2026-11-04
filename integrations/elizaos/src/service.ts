import { Service, logger, type IAgentRuntime } from "@elizaos/core";
import { UnbrowseNode } from "unbrowse";

/** A setting from the character (secrets, settings) or the runtime; absent when empty, so the client reads the environment. */
function setting(runtime: IAgentRuntime, key: string): string | undefined {
  const v = runtime.getSetting(key);
  return typeof v === "string" && v.trim() ? v.trim() : undefined;
}

/**
 * The Unbrowse node, held for the agent. Settings come from the character or the runtime, then the environment:
 * `UNBROWSE_NODE` (default http://127.0.0.1:7788) and `UNBROWSE_AGENT_TOKEN`. The client keeps one browsing session,
 * so each UNBROWSE_BROWSE step acts on the page the last one opened.
 */
export class UnbrowseService extends Service {
  static serviceType = "unbrowse";
  capabilityDescription = "Calls websites through the Unbrowse node on this machine: the site's own API, learned once by the node's browser.";

  readonly node: UnbrowseNode;
  /** The agent has a token, so the node will take its calls. */
  readonly ready: boolean;

  constructor(runtime?: IAgentRuntime) {
    super(runtime);
    const token = runtime ? setting(runtime, "UNBROWSE_AGENT_TOKEN") : undefined;
    const baseUrl = runtime ? setting(runtime, "UNBROWSE_NODE") : undefined;
    this.node = new UnbrowseNode({ token, baseUrl });
    this.ready = !!(token ?? process.env.UNBROWSE_AGENT_TOKEN);
  }

  static async start(runtime: IAgentRuntime): Promise<UnbrowseService> {
    const service = new UnbrowseService(runtime);
    if (!service.ready) {
      logger.warn("Unbrowse: no agent token. Set UNBROWSE_AGENT_TOKEN (`unbrowse agent token` prints it); its actions stay off until then.");
    }
    return service;
  }

  async stop(): Promise<void> {
    // The client holds no connection: nothing to close.
  }
}

/** The service, when the plugin is loaded and has a token. */
export function unbrowse(runtime: IAgentRuntime): UnbrowseService | null {
  const s = runtime.getService<UnbrowseService>(UnbrowseService.serviceType);
  return s?.ready ? s : null;
}
