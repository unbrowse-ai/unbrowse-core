import React, { useEffect, useState } from "react";
import { DEFAULT_NODE_URL, type NodeConfig, type RouteItem, type SessionInfo } from "./lib/node";

type TabKey = "routes" | "sessions" | "settings";

interface TabState {
  url: string;
  host: string | null;
  health: { ok: boolean };
  whoami: Record<string, unknown> | null;
  routes: RouteItem[];
  sessions: SessionInfo[];
  browserCookieCount: number;
}

function sendMsg<T = Record<string, unknown>>(payload: Record<string, unknown>): Promise<T> {
  return new Promise((resolve) => {
    chrome.runtime.sendMessage(payload, (resp) => resolve(resp as T));
  });
}

function Popup() {
  const [tab, setTab] = useState<TabKey>("routes");
  const [state, setState] = useState<TabState | null>(null);
  const [config, setConfig] = useState<NodeConfig>({
    nodeUrl: DEFAULT_NODE_URL,
    agentToken: "",
    ownerToken: "",
  });
  const [goal, setGoal] = useState("");
  const [busy, setBusy] = useState(false);
  const [statusMsg, setStatusMsg] = useState("");
  const [output, setOutput] = useState("");

  async function refresh() {
    const cfgResp = await sendMsg<{ ok: boolean; config?: NodeConfig }>({ type: "GET_CONFIG" });
    if (cfgResp?.config) setConfig(cfgResp.config);
    const tabResp = await sendMsg<{ ok: boolean } & TabState>({ type: "GET_TAB_STATE" });
    if (tabResp?.ok) setState(tabResp);
  }

  useEffect(() => {
    refresh();
  }, []);

  async function handleLearnPage() {
    if (!state?.url || busy) return;
    setBusy(true);
    setStatusMsg("Learning route from current page…");
    setOutput("");
    const resp = await sendMsg<{ ok: boolean; result?: Record<string, unknown>; error?: string }>({
      type: "LEARN_PAGE",
      url: state.url,
      goal: goal.trim() || undefined,
    });
    setBusy(false);
    if (resp?.ok) {
      const res = resp.result ?? {};
      const errMsg = typeof res.error === "string" && res.error ? res.error : null;
      const savedId = typeof res.route_id === "string" && res.route_id ? res.route_id : null;
      if (res.ok === false || errMsg) {
        setStatusMsg(errMsg || "Learn did not save a route.");
      } else if (savedId) {
        setStatusMsg(`Learned route ${savedId}.`);
      } else {
        setStatusMsg("Finished goal (check output below).");
      }
      setOutput(JSON.stringify(res, null, 2).slice(0, 2000));
      await refresh();
    } else {
      setStatusMsg(resp?.error || "Failed to learn page.");
    }
  }

  async function handleCallRoute(id: string) {
    if (busy) return;
    setBusy(true);
    setStatusMsg(`Calling route ${id}…`);
    setOutput("");
    const resp = await sendMsg<{ ok: boolean; result?: unknown; error?: string }>({
      type: "CALL_ROUTE",
      id,
      inputs: {},
    });
    setBusy(false);
    if (resp?.ok) {
      setStatusMsg(`Route ${id} answered.`);
      setOutput(JSON.stringify(resp.result, null, 2).slice(0, 2000));
    } else {
      setStatusMsg(resp?.error || "Route call failed.");
    }
  }

  async function handleShareSession() {
    if (!state?.host || busy) return;
    setBusy(true);
    setStatusMsg(`Sharing ${state.host} session with local node…`);
    const resp = await sendMsg<{ ok: boolean; result?: { cookies: number }; error?: string }>({
      type: "SHARE_SESSION",
      host: state.host,
    });
    setBusy(false);
    if (resp?.ok) {
      setStatusMsg(`Imported ${resp.result?.cookies ?? 0} cookies for ${state.host}.`);
      await refresh();
    } else {
      setStatusMsg(resp?.error || "Session share failed (check Owner Token in Settings).");
    }
  }

  async function handleForgetSession(host: string) {
    if (busy) return;
    setBusy(true);
    const resp = await sendMsg<{ ok: boolean; error?: string }>({ type: "FORGET_SESSION", host });
    setBusy(false);
    if (resp?.ok) {
      setStatusMsg(`Removed stored session for ${host}.`);
      await refresh();
    } else {
      setStatusMsg(resp?.error || "Failed to forget session.");
    }
  }

  async function handleSaveConfig(e: React.FormEvent) {
    e.preventDefault();
    await sendMsg({ type: "SAVE_CONFIG", config });
    setStatusMsg("Saved locally (never synced to cloud).");
    await refresh();
  }

  const currentSession = state?.sessions.find(
    (s) => state.host && (s.host === state.host || state.host.endsWith(`.${s.host}`))
  );

  return (
    <div style={styles.root}>
      <div style={styles.header}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <span style={{ ...styles.dot, background: state?.health.ok ? "#10b981" : "#ef4444" }} />
          <strong style={{ fontSize: 14 }}>Unbrowse</strong>
        </div>
        <span style={styles.hostBadge}>{state?.host || "No site"}</span>
      </div>

      <div style={styles.tabs}>
        {(["routes", "sessions", "settings"] as TabKey[]).map((key) => (
          <button
            key={key}
            onClick={() => setTab(key)}
            style={{ ...styles.tabBtn, ...(tab === key ? styles.tabBtnActive : {}) }}
          >
            {key[0].toUpperCase() + key.slice(1)}
          </button>
        ))}
      </div>

      {!state?.health.ok && (
        <div style={styles.notice}>
          Local node unreachable at <code>{config.nodeUrl}</code>. Open <b>Unbrowse.app</b> or run{" "}
          <code>unbrowse start</code>.
        </div>
      )}

      {tab === "routes" && (
        <div style={styles.section}>
          <div style={{ display: "flex", gap: 6 }}>
            <input
              value={goal}
              onChange={(e) => setGoal(e.target.value)}
              placeholder="Optional goal (e.g. list items)"
              style={styles.input}
            />
            <button onClick={handleLearnPage} disabled={busy || !state?.host} style={styles.primaryBtn}>
              Learn
            </button>
          </div>

          <div style={styles.list}>
            {state?.routes.length ? (
              state.routes.slice(0, 8).map((r) => (
                <div key={r.id} style={styles.card}>
                  <div style={{ flex: 1, minWidth: 0 }}>
                    <div style={styles.cardTitle}>{r.what}</div>
                    <div style={styles.cardMeta}>
                      {r.remote ? "NETWORK" : r.method} · {r.site}
                      {r.write ? " · write" : ""}
                    </div>
                  </div>
                  <button
                    onClick={() => handleCallRoute(r.id)}
                    disabled={busy || r.write}
                    title={r.write ? "Write routes require explicit CLI/agent confirmation" : "Replay route"}
                    style={styles.smallBtn}
                  >
                    {r.write ? "Write" : "Run"}
                  </button>
                </div>
              ))
            ) : (
              <div style={styles.muted}>
                {config.agentToken
                  ? "No routes learned for this site yet. Click Learn to map this page."
                  : "Add your Agent Token in Settings to view and run routes."}
              </div>
            )}
          </div>
        </div>
      )}

      {tab === "sessions" && (
        <div style={styles.section}>
          <div style={styles.card}>
            <div style={{ flex: 1 }}>
              <div style={styles.cardTitle}>{state?.host || "Current tab"}</div>
              <div style={styles.cardMeta}>
                This browser: {state?.browserCookieCount ?? 0} cookies · Node:{" "}
                {currentSession ? `${currentSession.cookies} cookies` : "no session"}
              </div>
            </div>
            <button
              onClick={handleShareSession}
              disabled={busy || !state?.host || !config.ownerToken}
              style={styles.primaryBtn}
            >
              Import
            </button>
          </div>
          {typeof navigator !== "undefined" &&
            (/Firefox\//i.test(navigator.userAgent) ||
              (/Safari\//i.test(navigator.userAgent) && !/Chrome|Chromium|Edg\//i.test(navigator.userAgent))) && (
              <div style={styles.notice}>
                Note: <code>import_session</code> checks installed Chromium browsers first, then Firefox and Safari. If
                you are signed into <b>{state?.host || "this site"}</b> in Chrome/Chromium with another account, the
                node will import that Chromium session instead of this browser&apos;s tab.
              </div>
            )}
          <div style={styles.muted}>
            Calls <code>POST /owner/import_session</code> on your local node to import this site&apos;s cookies from
            your local browser stores (Chromium first, then Firefox and Safari). Cookies stay on your machine.
          </div>

          {state?.sessions.length ? (
            <div style={styles.list}>
              {state.sessions.slice(0, 6).map((s) => (
                <div key={s.host} style={styles.card}>
                  <div style={{ flex: 1 }}>
                    <div style={styles.cardTitle}>{s.host}</div>
                    <div style={styles.cardMeta}>{s.cookies} cookies kept locally</div>
                  </div>
                  <button onClick={() => handleForgetSession(s.host)} disabled={busy} style={styles.smallBtn}>
                    Forget
                  </button>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      )}

      {tab === "settings" && (
        <form onSubmit={handleSaveConfig} style={styles.section}>
          <label style={styles.label}>
            Local Node URL
            <input
              value={config.nodeUrl}
              onChange={(e) => setConfig({ ...config, nodeUrl: e.target.value })}
              style={styles.input}
            />
          </label>
          <label style={styles.label}>
            Agent Token (<code>unbrowse agent token</code>)
            <input
              type="password"
              value={config.agentToken}
              onChange={(e) => setConfig({ ...config, agentToken: e.target.value })}
              placeholder="Paste agent token for /v1/* signed requests"
              style={styles.input}
            />
          </label>
          <label style={styles.label}>
            Owner Token (optional, <code>~/.unbrowse/owner.token</code> for session sharing)
            <input
              type="password"
              value={config.ownerToken || ""}
              onChange={(e) => setConfig({ ...config, ownerToken: e.target.value })}
              placeholder="Paste owner token for /owner/import_session"
              style={styles.input}
            />
          </label>
          <button type="submit" style={styles.primaryBtn}>
            Save Settings
          </button>
          <div style={styles.muted}>
            Tokens stay in local browser storage and are used only to sign HMAC-SHA256 headers (
            <code>unbrowse/request/v2</code>) to <code>127.0.0.1</code>; raw tokens never cross the wire.
          </div>
        </form>
      )}

      {statusMsg && <div style={styles.status}>{statusMsg}</div>}
      {output && <pre style={styles.pre}>{output}</pre>}
    </div>
  );
}

const styles: Record<string, React.CSSProperties> = {
  root: {
    width: 360,
    padding: 12,
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
    background: "#0f1115",
    color: "#f3f4f6",
    fontSize: 12,
  },
  header: {
    display: "flex",
    justifyContent: "space-between",
    alignItems: "center",
    marginBottom: 10,
  },
  dot: { width: 8, height: 8, borderRadius: 999, display: "inline-block" },
  hostBadge: {
    fontSize: 11,
    color: "#9ca3af",
    background: "#1c2028",
    padding: "2px 8px",
    borderRadius: 999,
  },
  tabs: { display: "flex", gap: 6, marginBottom: 10 },
  tabBtn: {
    flex: 1,
    padding: "6px 8px",
    borderRadius: 8,
    border: "1px solid #262b36",
    background: "#161920",
    color: "#9ca3af",
    cursor: "pointer",
    fontSize: 12,
  },
  tabBtnActive: { background: "#232836", color: "#fff", borderColor: "#3b82f6" },
  notice: {
    padding: 8,
    borderRadius: 8,
    background: "#2a1a1a",
    color: "#fca5a5",
    marginBottom: 8,
    fontSize: 11,
  },
  section: { display: "flex", flexDirection: "column", gap: 8 },
  list: { display: "flex", flexDirection: "column", gap: 6, maxHeight: 220, overflowY: "auto" },
  card: {
    display: "flex",
    alignItems: "center",
    gap: 8,
    padding: 8,
    borderRadius: 8,
    background: "#161920",
    border: "1px solid #262b36",
  },
  cardTitle: {
    fontWeight: 600,
    fontSize: 12,
    overflow: "hidden",
    textOverflow: "ellipsis",
    whiteSpace: "nowrap",
  },
  cardMeta: { fontSize: 10, color: "#9ca3af", marginTop: 2 },
  input: {
    width: "100%",
    boxSizing: "border-box",
    padding: "6px 8px",
    borderRadius: 6,
    border: "1px solid #2e3442",
    background: "#161920",
    color: "#fff",
    fontSize: 12,
    marginTop: 4,
  },
  label: { display: "flex", flexDirection: "column", fontSize: 11, color: "#cbd5e1" },
  primaryBtn: {
    padding: "6px 12px",
    borderRadius: 6,
    border: "none",
    background: "#2563eb",
    color: "#fff",
    fontWeight: 600,
    cursor: "pointer",
    fontSize: 12,
  },
  smallBtn: {
    padding: "4px 8px",
    borderRadius: 6,
    border: "1px solid #374151",
    background: "#1f2430",
    color: "#e5e7eb",
    cursor: "pointer",
    fontSize: 11,
  },
  muted: { color: "#9ca3af", fontSize: 11, lineHeight: 1.4 },
  status: {
    marginTop: 8,
    padding: "6px 8px",
    borderRadius: 6,
    background: "#16202e",
    color: "#93c5fd",
    fontSize: 11,
  },
  pre: {
    marginTop: 6,
    padding: 8,
    borderRadius: 6,
    background: "#090b0f",
    color: "#d1d5db",
    fontSize: 10,
    maxHeight: 140,
    overflow: "auto",
    whiteSpace: "pre-wrap",
    wordBreak: "break-word",
  },
};

export default Popup;
