import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { call, on, said, type ArgsOf, type ChainStatus, type Command, type Identity, type NodeInfo, type ResultOf, type Settings } from "./core";
import { runningSet } from "./lib/running";
import { settingsPatcher } from "./lib/settings";
import { latestOnly, nodeUp } from "./lib/live";

// Live data from the node. A screen asks for a command's answer with useLive; it reloads when the node reports
// something changed (activity, the chain coming up, the key handed over, an update), when the line to it comes back
// (open: what it said while the line was down is gone), and on a slow tick for the chain's clock.

export type Live<T> = { data: T | null; error: string | null; loading: boolean; reload: () => void };

const EVENTS = ["activity", "chain", "identity", "browser", "update", "open"] as const;

export function useLive<C extends Command>(cmd: C, args?: ArgsOf<C>, every?: number): Live<ResultOf<C>> {
  type T = ResultOf<C>;
  const [state, setState] = useState<{ data: T | null; error: string | null; loading: boolean }>({ data: null, error: null, loading: true });
  const key = JSON.stringify(args ?? {});
  const argsRef = useRef(args);
  argsRef.current = args;
  const order = useRef(latestOnly());
  const reload = useCallback(() => {
    const ticket = order.current.ask();
    call(cmd, argsRef.current)
      .then((data) => order.current.isLatest(ticket) && setState({ data, error: null, loading: false }))
      .catch((e) => order.current.isLatest(ticket) && setState((s) => ({ data: s.data, error: said(e), loading: false })));
  }, [cmd, key]);
  useEffect(() => {
    reload();
    const offs = EVENTS.map((e) => on(e, reload));
    const t = every ? setInterval(reload, every) : undefined;
    return () => {
      offs.forEach((off) => off());
      if (t) clearInterval(t);
    };
  }, [reload, every]);
  // The same object until the answer changes: NodeProvider's value, and any memo over a live view, hold between draws.
  return useMemo(() => ({ ...state, reload }), [state, reload]);
}

/** Runs a node command for an action, with its pending state and its error, and refreshes nothing itself. Every live
 *  view reloads on the node's "activity" event, which the node sends after many writes but not all of them: a caller
 *  reloads the views its own write changed. An action already running sends
 *  nothing. The answer is undefined when nothing was done (it was already running, or it failed: `error` says why);
 *  a command that answers null did run, so a caller checks `!== undefined`, never truthiness. */
export function useAction() {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const running = useRef(runningSet());
  const run = useCallback(async <C extends Command>(label: string, cmd: C, args?: ArgsOf<C>): Promise<ResultOf<C> | undefined> => {
    if (!running.current.start(label)) return undefined;
    setBusy(label);
    setError(null);
    try {
      return await call(cmd, args);
    } catch (e) {
      setError(said(e));
      return undefined;
    } finally {
      setBusy(running.current.finish(label));
    }
  }, []);
  return { busy, error, run, clear: () => setError(null) };
}

type NodeState = {
  /** The node answers. Until it first does, assumed so: the window doesn't flash a warning while it asks. */
  live: boolean;
  info: NodeInfo;
  identity: Live<Identity>;
  settings: Live<Settings>;
  chain: Live<ChainStatus>;
  /** Changes these settings, on what the node says now. */
  saveSettings: (patch: Partial<Settings>) => Promise<void>;
  /** Records that the owner was shown the node's current terms, and whether they keep it off the network. */
  acceptTerms: (keepOff: boolean) => Promise<void>;
};

const Ctx = createContext<NodeState | null>(null);
const unknownInfo: NodeInfo = { name: "this node", version: "", api_port: 7788, dev: false, terms_version: "" };

export function NodeProvider({ children }: { children: ReactNode }) {
  const info = useLive("node_info");
  const identity = useLive("identity");
  const settings = useLive("settings");
  const chain = useLive("chain_status", undefined, 5000);
  const saveSettings = useMemo(
    () =>
      settingsPatcher(
        () => call("settings"),
        async (s: Settings) => {
          await call("save_settings", { settings: s });
          settings.reload();
        },
      ),
    [settings.reload],
  );
  const acceptTerms = useCallback(
    async (keepOff: boolean) => {
      await call("accept_terms", { keep_off: keepOff });
      settings.reload();
    },
    [settings.reload],
  );
  const value = useMemo(
    () => ({ live: nodeUp(info, chain), info: info.data ?? unknownInfo, identity, settings, chain, saveSettings, acceptTerms }),
    [info, identity, settings, chain, saveSettings, acceptTerms],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

/** Saves settings changes from a screen, keeping why the last one failed for the screen to show by its controls. */
export function useSaveSettings() {
  const { saveSettings } = useNode();
  const [error, setError] = useState<string | null>(null);
  const save = useCallback(
    async (patch: Partial<Settings>) => {
      setError(null);
      try {
        await saveSettings(patch);
      } catch (e) {
        setError(said(e));
      }
    },
    [saveSettings],
  );
  return { save, error };
}

export function useNode() {
  const v = useContext(Ctx);
  if (!v) throw new Error("useNode outside NodeProvider");
  return v;
}
