import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { forgetSession, getIdentity, getNodeInfo, getSessions, getSites, inApp, type Identity, type NodeInfo, type Session, type Site } from "./core";

// What the node really holds, read from the core: its identity, the sites its browser has walked and the live
// sessions in its jar. In a plain browser (vite dev, screenshots) there is no core, so the same shapes come from a
// demo snapshot and the shell says so.

const hour = 3600;
const t0 = Math.round(Date.now() / 1000);
const demo = {
  identity: { address: "0x7A1c2B9e4F0d3a8C6b5E1d2F9a0c4B7e3D8FE93f", created: false } satisfies Identity,
  info: { name: "deck-node", version: "0.1.0" } satisfies NodeInfo,
  sites: [
    ["www.carousell.sg", 0.4], ["ticketing.sistic.com.sg", 2.5], ["queue.sistic.com.sg", 2.6], ["www.skyscanner.net", 7.6],
    ["www.uniqlo.com", 26], ["www.booking.com", 30], ["www.lazada.sg", 49], ["www.reddit.com", 50], ["stackoverflow.com", 73],
    ["news.ycombinator.com", 74], ["www.bbc.com", 98], ["github.com", 122], ["en.wikipedia.org", 168],
  ].map(([host, h]) => ({ host: host as string, walked: t0 - Math.round((h as number) * hour) })) satisfies Site[],
  sessions: [{ host: "www.carousell.sg", cookies: 31, updated: t0 - Math.round(0.4 * hour) }] satisfies Session[],
};

type Load<T> = { data: T | null; error: string | null };

type NodeState = {
  live: boolean;
  identity: Load<Identity>;
  info: NodeInfo;
  sites: Load<Site[]>;
  sessions: Load<Session[]>;
  refresh: () => void;
  forget: (host: string) => Promise<void>;
  /** The node's own switches. Kept in the window for now; the core has no service runner to take them yet. */
  paused: boolean;
  setPaused: (p: boolean) => void;
};

const Ctx = createContext<NodeState | null>(null);

async function settle<T>(p: () => Promise<T>, fallback: T): Promise<Load<T>> {
  if (!inApp) return { data: fallback, error: null };
  try {
    return { data: await p(), error: null };
  } catch (e) {
    return { data: null, error: String(e) };
  }
}

export function NodeProvider({ children }: { children: ReactNode }) {
  const empty = { data: null, error: null };
  const [identity, setIdentity] = useState<Load<Identity>>(empty);
  const [info, setInfo] = useState<NodeInfo>(demo.info);
  const [sites, setSites] = useState<Load<Site[]>>(empty);
  const [sessions, setSessions] = useState<Load<Session[]>>(empty);
  const [paused, setPaused] = useState(false);

  const refresh = useCallback(() => {
    settle(getIdentity, demo.identity).then(setIdentity);
    settle(getNodeInfo, demo.info).then((r) => r.data && setInfo(r.data));
    settle(getSites, demo.sites).then(setSites);
    settle(getSessions, demo.sessions).then(setSessions);
  }, []);

  useEffect(refresh, [refresh]);

  const forget = useCallback(async (host: string) => {
    if (inApp) await forgetSession(host);
    else demo.sessions = demo.sessions.filter((s) => s.host !== host);
    setSessions(await settle(getSessions, demo.sessions));
  }, []);

  const value = useMemo(
    () => ({ live: inApp, identity, info, sites, sessions, refresh, forget, paused, setPaused }),
    [identity, info, sites, sessions, refresh, forget, paused],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useNode() {
  const v = useContext(Ctx);
  if (!v) throw new Error("useNode outside NodeProvider");
  return v;
}
