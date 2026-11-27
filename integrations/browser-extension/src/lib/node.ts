import { REPLY_HEADER, signedHeaders, verifyReply } from "./signed.ts";

export interface NodeConfig {
  nodeUrl: string;
  agentToken: string;
  ownerToken?: string;
}

export interface RouteItem {
  id: string;
  site: string;
  what: string;
  method?: string;
  path?: string;
  remote?: boolean;
  write?: boolean;
  inputs?: Array<{ name: string; default?: string; secret?: boolean }>;
}

export interface SessionInfo {
  host: string;
  cookies: number;
  updated_at?: string;
}

export class ExtensionNodeError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

export const DEFAULT_NODE_URL = "http://127.0.0.1:7788";

export class ExtensionNodeClient {
  private readonly config: NodeConfig;
  private readonly fetchImpl: typeof fetch;

  constructor(config: NodeConfig, fetchImpl: typeof fetch = globalThis.fetch.bind(globalThis)) {
    this.config = {
      nodeUrl: (config.nodeUrl || DEFAULT_NODE_URL).replace(/\/+$/, ""),
      agentToken: (config.agentToken || "").trim(),
      ownerToken: config.ownerToken?.trim(),
    };
    this.fetchImpl = fetchImpl;
  }

  async health(): Promise<{ ok: boolean; detail: Record<string, unknown> }> {
    const res = await this.fetchImpl(`${this.config.nodeUrl}/v1/health`, {
      method: "GET",
      redirect: "manual",
    });
    if (!res.ok) return { ok: false, detail: { status: res.status } };
    const detail = (await res.json().catch(() => ({}))) as Record<string, unknown>;
    return { ok: true, detail };
  }

  async signedRequest<T = Record<string, unknown>>(params: {
    method: "GET" | "POST";
    path: string;
    token: string;
    body?: Record<string, unknown>;
  }): Promise<T> {
    if (!params.token) {
      throw new ExtensionNodeError(401, "Missing token. Open Unbrowse extension Settings to paste your token.");
    }
    const url = `${this.config.nodeUrl}${params.path}`;
    const bodyText = params.body ? JSON.stringify(params.body) : "";
    const { headers, nonce } = await signedHeaders({
      token: params.token,
      method: params.method,
      url,
      body: bodyText,
    });

    const reqHeaders: Record<string, string> = {
      ...headers,
      accept: "application/json",
    };
    if (params.method === "POST") {
      reqHeaders["content-type"] = "application/json";
    }

    const res = await this.fetchImpl(url, {
      method: params.method,
      headers: reqHeaders,
      body: params.method === "POST" ? bodyText : undefined,
      redirect: "manual",
    });

    if (res.status >= 300 && res.status < 400) {
      throw new ExtensionNodeError(res.status, "Refused HTTP redirect from local Unbrowse node.");
    }

    const respText = await res.text();
    const valid = await verifyReply({
      token: params.token,
      status: res.status,
      replySignature: res.headers.get(REPLY_HEADER),
      body: respText,
      nonce,
    });
    if (!valid) {
      throw new ExtensionNodeError(res.status, "Invalid x-unbrowse-reply signature from node.");
    }

    let parsed: Record<string, unknown> = {};
    try {
      parsed = respText ? (JSON.parse(respText) as Record<string, unknown>) : {};
    } catch {
      parsed = { raw: respText };
    }

    if (!res.ok) {
      const msg = typeof parsed.error === "string" ? parsed.error : `HTTP ${res.status}`;
      throw new ExtensionNodeError(res.status, msg);
    }
    return parsed as T;
  }

  async whoami(): Promise<Record<string, unknown>> {
    return this.signedRequest({
      method: "GET",
      path: "/v1/whoami",
      token: this.config.agentToken,
    });
  }

  async searchRoutes(query: string): Promise<RouteItem[]> {
    const qs = query ? `?q=${encodeURIComponent(query)}` : "";
    const raw = await this.signedRequest<{ routes?: Array<Record<string, unknown>> }>({
      method: "GET",
      path: `/v1/routes${qs}`,
      token: this.config.agentToken,
    });
    const list = Array.isArray(raw.routes) ? raw.routes : [];
    return list
      .map((item) => {
        const id = String(item.id ?? item.route_id ?? "");
        if (!id) return null;
        const listed = item.listed_as as Record<string, unknown> | undefined;
        const remote = Boolean(item.remote ?? listed);
        const site = String(item.site ?? item.domain ?? listed?.site ?? "");
        const what = String(item.what ?? item.description ?? listed?.what ?? id);
        return {
          id,
          site,
          what,
          method: typeof item.method === "string" ? item.method : remote ? "NETWORK" : "GET",
          path: typeof item.path === "string" ? item.path : "",
          remote,
          write: Boolean(item.write),
          inputs: Array.isArray(item.inputs)
            ? (item.inputs as Array<{ name: string; default?: string; secret?: boolean }>)
            : [],
        } as RouteItem;
      })
      .filter((r): r is RouteItem => r !== null);
  }

  async doGoal(
    goal: string,
    url?: string,
    opts?: { maxCollectMs?: number; initialBackoffMs?: number }
  ): Promise<Record<string, unknown>> {
    const body: Record<string, unknown> = { goal };
    if (url) body.url = url;

    const maxWait = opts?.maxCollectMs ?? 300_000;
    const deadline = Date.now() + maxWait;
    let backoff = opts?.initialBackoffMs ?? 500;

    let started = Date.now();
    let res = await this.signedRequest<Record<string, unknown>>({
      method: "POST",
      path: "/v1/do",
      token: this.config.agentToken,
      body,
    });
    let elapsed = Date.now() - started;

    while (
      Date.now() < deadline &&
      (res.outcome === "still_working" || res.how === "working") &&
      typeof res.ask === "string" &&
      res.ask.length > 0
    ) {
      if (elapsed < 1000) {
        await new Promise((r) => setTimeout(r, Math.min(backoff, Math.max(0, deadline - Date.now()))));
        backoff = Math.min(backoff * 2, 2000);
      } else {
        backoff = opts?.initialBackoffMs ?? 500;
      }
      started = Date.now();
      res = await this.signedRequest<Record<string, unknown>>({
        method: "POST",
        path: "/v1/do",
        token: this.config.agentToken,
        body: { ask: res.ask },
      });
      elapsed = Date.now() - started;
    }
    return res;
  }

  async walkPage(url: string, goal?: string): Promise<Record<string, unknown>> {
    const body: Record<string, unknown> = { url };
    if (goal) body.goal = goal;
    return this.signedRequest({
      method: "POST",
      path: "/v1/walk",
      token: this.config.agentToken,
      body,
    });
  }

  async callRoute(id: string, inputs: Record<string, unknown> = {}): Promise<Record<string, unknown>> {
    return this.signedRequest({
      method: "POST",
      path: `/v1/routes/${encodeURIComponent(id)}/call`,
      token: this.config.agentToken,
      body: { inputs },
    });
  }

  async sessions(): Promise<SessionInfo[]> {
    const token = this.config.ownerToken || "";
    const raw = await this.signedRequest<SessionInfo[] | { sessions?: SessionInfo[] }>({
      method: "POST",
      path: "/owner/sessions",
      token,
      body: {},
    });
    if (Array.isArray(raw)) return raw;
    return Array.isArray(raw.sessions) ? raw.sessions : [];
  }

  async importSession(host: string): Promise<{ cookies: number }> {
    const token = this.config.ownerToken || "";
    return this.signedRequest<{ cookies: number }>({
      method: "POST",
      path: "/owner/import_session",
      token,
      body: { host },
    });
  }

  async forgetSession(host: string): Promise<Record<string, unknown>> {
    const token = this.config.ownerToken || "";
    return this.signedRequest({
      method: "POST",
      path: "/owner/forget_session",
      token,
      body: { host },
    });
  }
}
