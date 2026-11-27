import { DEFAULT_NODE_URL, ExtensionNodeClient, type NodeConfig } from "./lib/node";

const STORAGE_KEY = "unbrowse_node_config";
const MENU_LEARN = "unbrowse-learn-page";
const MENU_SHARE_SESSION = "unbrowse-share-session";

export async function loadConfig(): Promise<NodeConfig> {
  const stored = await chrome.storage.local.get(STORAGE_KEY);
  const cfg = (stored[STORAGE_KEY] ?? {}) as Partial<NodeConfig>;
  return {
    nodeUrl: cfg.nodeUrl || DEFAULT_NODE_URL,
    agentToken: cfg.agentToken || "",
    ownerToken: cfg.ownerToken || "",
  };
}

function hostFromUrl(rawUrl?: string): string | null {
  if (!rawUrl) return null;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return parsed.hostname.toLowerCase();
  } catch {
    return null;
  }
}

async function updateBadgeForTab(tabId: number, rawUrl?: string): Promise<void> {
  const host = hostFromUrl(rawUrl);
  if (!host) {
    await chrome.action.setBadgeText({ tabId, text: "" }).catch(() => {});
    return;
  }
  const cfg = await loadConfig();
  if (!cfg.agentToken) {
    await chrome.action.setBadgeText({ tabId, text: "" }).catch(() => {});
    return;
  }
  try {
    const client = new ExtensionNodeClient(cfg);
    const routes = await client.searchRoutes(host);
    const matching = routes.filter((r) => r.site.toLowerCase().includes(host) || host.includes(r.site.toLowerCase()));
    const text = matching.length > 0 ? String(Math.min(matching.length, 99)) : "";
    await chrome.action.setBadgeText({ tabId, text }).catch(() => {});
    await chrome.action.setBadgeBackgroundColor({ tabId, color: "#10b981" }).catch(() => {});
  } catch {
    await chrome.action.setBadgeText({ tabId, text: "" }).catch(() => {});
  }
}

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({
      id: MENU_LEARN,
      title: "Unbrowse: Learn route from this page",
      contexts: ["page", "link"],
    });
    chrome.contextMenus.create({
      id: MENU_SHARE_SESSION,
      title: "Unbrowse: Share this site's session with local node",
      contexts: ["page"],
    });
  });
});

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  const pageUrl = info.linkUrl || info.pageUrl || tab?.url;
  const host = hostFromUrl(pageUrl);
  if (!pageUrl || !host) return;
  const cfg = await loadConfig();
  const client = new ExtensionNodeClient(cfg);

  try {
    if (info.menuItemId === MENU_LEARN) {
      await client.doGoal(`Read ${host}`, pageUrl);
      if (tab?.id) await updateBadgeForTab(tab.id, pageUrl);
    } else if (info.menuItemId === MENU_SHARE_SESSION) {
      await client.importSession(host);
    }
  } catch (err) {
    console.warn("[unbrowse] context action failed:", err);
  }
});

chrome.tabs.onActivated.addListener(async ({ tabId }) => {
  const tab = await chrome.tabs.get(tabId).catch(() => null);
  if (tab) await updateBadgeForTab(tabId, tab.url);
});

chrome.tabs.onUpdated.addListener(async (tabId, changeInfo, tab) => {
  if (changeInfo.status === "complete" && tab.url) {
    await updateBadgeForTab(tabId, tab.url);
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  (async () => {
    const cfg = await loadConfig();
    const client = new ExtensionNodeClient(cfg);

    if (msg?.type === "SAVE_CONFIG") {
      await chrome.storage.local.set({ [STORAGE_KEY]: msg.config });
      sendResponse({ ok: true });
      return;
    }
    if (msg?.type === "GET_CONFIG") {
      sendResponse({ ok: true, config: cfg });
      return;
    }
    if (msg?.type === "GET_TAB_STATE") {
      const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
      const url = tab?.url || "";
      const host = hostFromUrl(url);
      const health = await client.health().catch(() => ({ ok: false, detail: {} }));

      let routes = [];
      let whoami = null;
      let sessions = [];
      let browserCookieCount = 0;

      if (health.ok && cfg.agentToken) {
        whoami = await client.whoami().catch(() => null);
        if (host) {
          routes = await client.searchRoutes(host).catch(() => []);
        }
      }
      if (health.ok && cfg.ownerToken) {
        sessions = await client.sessions().catch(() => []);
      }
      if (host && chrome.cookies?.getAll) {
        const cookies = await chrome.cookies.getAll({ url }).catch(() => []);
        browserCookieCount = cookies.length;
      }

      sendResponse({
        ok: true,
        url,
        host,
        health,
        whoami,
        routes,
        sessions,
        browserCookieCount,
      });
      return;
    }
    if (msg?.type === "LEARN_PAGE") {
      const host = hostFromUrl(msg.url) || "this site";
      const goal = typeof msg.goal === "string" && msg.goal.trim() ? msg.goal.trim() : `Read ${host}`;
      const result = await client.doGoal(goal, msg.url);
      sendResponse({ ok: true, result });
      return;
    }
    if (msg?.type === "CALL_ROUTE") {
      const result = await client.callRoute(msg.id, msg.inputs || {});
      sendResponse({ ok: true, result });
      return;
    }
    if (msg?.type === "SHARE_SESSION") {
      const result = await client.importSession(msg.host);
      sendResponse({ ok: true, result });
      return;
    }
    if (msg?.type === "FORGET_SESSION") {
      await client.forgetSession(msg.host);
      sendResponse({ ok: true });
      return;
    }
    sendResponse({ ok: false, error: "Unknown message type" });
  })().catch((err: unknown) => {
    const message = err instanceof Error ? err.message : String(err);
    sendResponse({ ok: false, error: message });
  });
  return true;
});

export {};
