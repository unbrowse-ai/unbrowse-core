import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { call, inApp, on, type ChainStatus, type Identity, type NodeInfo, type Pending, type Settings } from "./core";

// Live data from the core. A screen asks for a command's answer with useLive; it reloads when the core reports
// something changed (activity, the chain coming up, an approval waiting) and on a slow tick for the chain's clock.

export type Live<T> = { data: T | null; error: string | null; loading: boolean; reload: () => void };

const EVENTS = ["activity", "chain", "approval", "identity"] as const;

export function useLive<T>(cmd: string, args?: Record<string, unknown>, every?: number): Live<T> {
  const [state, setState] = useState<{ data: T | null; error: string | null; loading: boolean }>({ data: null, error: null, loading: true });
  const key = JSON.stringify(args ?? {});
  const argsRef = useRef(args);
  argsRef.current = args;
  const reload = useCallback(() => {
    if (!inApp) {
      setState({ data: null, error: "Open this in the Unbrowse app: the window talks to the node on this machine.", loading: false });
      return;
    }
    call<T>(cmd, argsRef.current)
      .then((data) => setState({ data, error: null, loading: false }))
      .catch((e) => setState((s) => ({ data: s.data, error: String(e), loading: false })));
  }, [cmd, key]);
  useEffect(() => {
    reload();
    if (!inApp) return;
    const offs = EVENTS.map((e) => on(e, reload));
    const t = every ? setInterval(reload, every) : undefined;
    return () => {
      offs.forEach((p) => p.then((off) => off()));
      if (t) clearInterval(t);
    };
  }, [reload, every]);
  return { ...state, reload };
}

/** Runs a core command for an action, with its pending state and its error, and refreshes nothing itself:
 *  the core emits "activity" when it changes something, and every live view reloads. */
export function useAction() {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(async <T,>(label: string, cmd: string, args?: Record<string, unknown>): Promise<T | undefined> => {
    setBusy(label);
    setError(null);
    try {
      return await call<T>(cmd, args);
    } catch (e) {
      setError(String(e));
      return undefined;
    } finally {
      setBusy(null);
    }
  }, []);
  return { busy, error, run, clear: () => setError(null) };
}

type NodeState = {
  live: boolean;
  info: NodeInfo;
  identity: Live<Identity>;
  settings: Live<Settings>;
  chain: Live<ChainStatus>;
  approvals: Live<Pending[]>;
  saveSettings: (s: Settings) => Promise<void>;
};

const Ctx = createContext<NodeState | null>(null);
const unknownInfo: NodeInfo = { name: "this node", version: "", api_port: 7788, dev: true };

export function NodeProvider({ children }: { children: ReactNode }) {
  const info = useLive<NodeInfo>("node_info");
  const identity = useLive<Identity>("identity");
  const settings = useLive<Settings>("settings");
  const chain = useLive<ChainStatus>("chain_status", undefined, 5000);
  const approvals = useLive<Pending[]>("approvals", undefined, 3000);
  const saveSettings = useCallback(
    async (s: Settings) => {
      await call("save_settings", { settings: s });
      settings.reload();
    },
    [settings.reload],
  );
  const value = useMemo(
    () => ({ live: inApp, info: info.data ?? unknownInfo, identity, settings, chain, approvals, saveSettings }),
    [info.data, identity, settings, chain, approvals, saveSettings],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useNode() {
  const v = useContext(Ctx);
  if (!v) throw new Error("useNode outside NodeProvider");
  return v;
}
