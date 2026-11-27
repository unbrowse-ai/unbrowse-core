import { REPLY_HEADER, signedHeaders, verifyReply } from "./signed.ts";

export interface NodeConfig {
  nodeUrl: string;
  agentToken: string;
  ownerToken?: string;
}

export interface RouteInputField {
  name: string;
  description?: string;
  default?: string;
  secret?: boolean;
  required?: boolean;
}

export interface RouteItem {
  id: string;
  site: string;
  what: string;
  method: string;
  path: string;
  remote: boolean;
  write: boolean;
  inputs: RouteInputField[];
}

export interface SessionInfo {
  host: string;
  cookies: number;
  updated_at?: string;
}

export class RaycastNodeError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.name = "RaycastNodeError";
    this.status = status;
  }
}

export const DEFAULT_NODE_URL = "http://127.0.0.1:7788";

export function encodeQueryValue(value: string): string {
  // Encode literal '+' as '%2B' so form-style decoders never turn 'C++' into 'C  '.
  return encodeURIComponent(value).replace(/\+/g, "%2B");
}

export function normalizeRouteItem(item: Record<string, unknown>): RouteItem | null {
  const id = String(item.id ?? item.route_id ?? "").trim();
  if (!id) return null;
  const listed = (item.listed_as && typeof item.listed_as === "object" ? item.listed_as : undefined) as
    Record<string, unknown> | undefined;
  const remote = Boolean(item.remote ?? listed);
  const site = String(item.site ?? item.domain ?? listed?.site ?? "").trim();
  const what = String(item.what ?? item.description ?? listed?.what ?? id).trim();
  const method =
    typeof item.method === "string" && item.method.trim()
      ? item.method.trim().toUpperCase()
      : remote
        ? "NETWORK"
        : "GET";
  const path = typeof item.path === "string" ? item.path : "";
  const write = Boolean(item.write);
  const rawInputs = Array.isArray(item.inputs) ? item.inputs : [];
  const inputs: RouteInputField[] = [];
  for (const entry of rawInputs) {
    if (entry && typeof entry === "object") {
      const rec = entry as Record<string, unknown>;
      const name = typeof rec.name === "string" ? rec.name.trim() : "";
      if (!name) continue;
      inputs.push({
        name,
        description: typeof rec.description === "string" ? rec.description : undefined,
        default: rec.default !== undefined && rec.default !== null ? String(rec.default) : undefined,
        secret: Boolean(rec.secret),
        required: Boolean(rec.required),
      });
    }
  }
  return { id, site, what, method, path, remote, write, inputs };
}

export class RaycastNodeClient {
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
    try {
      const res = await this.fetchImpl(`${this.config.nodeUrl}/v1/health`, {
        method: "GET",
        redirect: "manual",
      });
      if (!res.ok) return { ok: false, detail: { status: res.status } };
      const detail = (await res.json().catch(() => ({}))) as Record<string, unknown>;
      return { ok: true, detail };
    } catch (error) {
      return {
        ok: false,
        detail: { error: error instanceof Error ? error.message : String(error) },
      };
    }
  }

  async signedRequest<T = Record<string, unknown>>(params: {
    method: "GET" | "POST";
    path: string;
    token: string;
    body?: Record<string, unknown>;
    tokenHint?: string;
  }): Promise<T> {
    if (!params.token) {
      throw new RaycastNodeError(
        401,
        params.tokenHint ||
          "Missing Unbrowse token. Start the local node (`unbrowse start`) or set your token in Raycast extension preferences.",
      );
    }
    const url = `${this.config.nodeUrl}${params.path}`;
    const bodyText = params.body !== undefined ? JSON.stringify(params.body) : "";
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
      throw new RaycastNodeError(res.status, "Refused HTTP redirect from local Unbrowse node.");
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
      throw new RaycastNodeError(res.status, "Invalid x-unbrowse-reply signature from node.");
    }

    let parsed: Record<string, unknown> = {};
    try {
      parsed = respText ? (JSON.parse(respText) as Record<string, unknown>) : {};
    } catch {
      parsed = { raw: respText };
    }

    if (!res.ok) {
      const msg = typeof parsed.error === "string" ? parsed.error : `HTTP ${res.status}`;
      throw new RaycastNodeError(res.status, msg);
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

  async searchRoutes(query = ""): Promise<RouteItem[]> {
    const trimmed = query.trim();
    const qs = trimmed ? `?q=${encodeQueryValue(trimmed)}` : "";
    const raw = await this.signedRequest<{ routes?: Array<Record<string, unknown>> }>({
      method: "GET",
      path: `/v1/routes${qs}`,
      token: this.config.agentToken,
    });
    const list = Array.isArray(raw.routes) ? raw.routes : [];
    return list.map((item) => normalizeRouteItem(item)).filter((r): r is RouteItem => r !== null);
  }

  async inspectRoute(id: string): Promise<RouteItem & { raw: Record<string, unknown> }> {
    const raw = await this.signedRequest<Record<string, unknown>>({
      method: "GET",
      path: `/v1/routes/${encodeURIComponent(id)}/inspect`,
      token: this.config.agentToken,
    });
    const container = (raw.route && typeof raw.route === "object" ? raw.route : raw) as Record<string, unknown>;
    const normalized = normalizeRouteItem({ id, ...container }) ?? {
      id,
      site: "",
      what: id,
      method: "GET",
      path: "",
      remote: false,
      write: Boolean(container.write),
      inputs: [],
    };
    return { ...normalized, raw };
  }

  async routeIsWrite(id: string): Promise<boolean> {
    // The node exposes `"write": r.write` on `/v1/routes` listings (`api.rs`), while `/inspect` carries `also_sends`.
    try {
      const listed = await this.searchRoutes("");
      const match = listed.find((r) => r.id === id);
      if (match?.write) return true;
    } catch {
      // Continue to inspect check.
    }
    try {
      const route = await this.inspectRoute(id);
      if (route.write) return true;
      const alsoSends = route.raw.also_sends ?? (route.raw.route as Record<string, unknown> | undefined)?.also_sends;
      if (Array.isArray(alsoSends) && alsoSends.length > 0) return true;
      return false;
    } catch {
      return false;
    }
  }

  async doGoal(
    goal: string,
    url?: string,
    opts?: { maxCollectMs?: number; initialBackoffMs?: number },
  ): Promise<Record<string, unknown>> {
    const body: Record<string, unknown> = { goal };
    if (url && url.trim()) body.url = url.trim();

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
    const body: Record<string, unknown> = { url: url.trim() };
    if (goal && goal.trim()) body.goal = goal.trim();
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
    const raw = await this.signedRequest<SessionInfo[] | { sessions?: SessionInfo[] }>({
      method: "POST",
      path: "/owner/sessions",
      token: this.config.ownerToken || "",
      body: {},
      tokenHint: "Missing owner token (~/.unbrowse/owner.token). Set Owner Token in preferences to manage sessions.",
    });
    if (Array.isArray(raw)) return raw;
    return Array.isArray(raw.sessions) ? raw.sessions : [];
  }

  async importSession(host: string): Promise<{ cookies: number }> {
    return this.signedRequest<{ cookies: number }>({
      method: "POST",
      path: "/owner/import_session",
      token: this.config.ownerToken || "",
      body: { host: host.trim() },
      tokenHint: "Missing owner token (~/.unbrowse/owner.token). Set Owner Token in preferences to import sessions.",
    });
  }

  async forgetSession(host: string): Promise<Record<string, unknown>> {
    return this.signedRequest({
      method: "POST",
      path: "/owner/forget_session",
      token: this.config.ownerToken || "",
      body: { host: host.trim() },
      tokenHint: "Missing owner token (~/.unbrowse/owner.token). Set Owner Token in preferences to forget sessions.",
    });
  }
}

export function indicatesResponseFailure(res: Record<string, unknown>): boolean {
  if (res.ok === false) return true;
  if (res.error !== undefined && res.error !== null && res.error !== "") return true;
  const result = res.result;
  if (result && typeof result === "object") {
    const r = result as Record<string, unknown>;
    if (r.ok === false) return true;
    if (r.error !== undefined && r.error !== null && r.error !== "") return true;
  }
  return false;
}

export function formatResultMarkdown(title: string, payload: Record<string, unknown>): string {
  const lines: string[] = [`# ${title}`];

  if (payload.possible_commit) {
    lines.push(
      "",
      "> **Warning:** This call may have already committed a write on the site (`possible_commit: true`). Check before retrying.",
    );
  }
  if (payload.also_sends) {
    lines.push("", `> **Side effects (\`also_sends\`):** \`${JSON.stringify(payload.also_sends)}\``);
  }
  if (typeof payload.error === "string" && payload.error) {
    lines.push("", `> **Error:** ${payload.error}`);
  }

  const summaryBits: string[] = [];
  if (typeof payload.how === "string") summaryBits.push(`**How:** ${payload.how}`);
  if (typeof payload.outcome === "string") summaryBits.push(`**Outcome:** ${payload.outcome}`);
  if (typeof payload.route_id === "string") summaryBits.push(`**Route:** \`${payload.route_id}\``);
  if (summaryBits.length > 0) {
    lines.push("", summaryBits.join(" · "));
  }

  const inner =
    payload.result && typeof payload.result === "object" ? (payload.result as Record<string, unknown>) : payload;
  const data = inner.data !== undefined ? inner.data : payload.data;

  if (typeof data === "string") {
    lines.push("", data);
  } else if (data !== undefined) {
    lines.push("", "```json", JSON.stringify(data, null, 2), "```");
  } else {
    lines.push("", "```json", JSON.stringify(payload, null, 2), "```");
  }

  return lines.join("\n");
}
