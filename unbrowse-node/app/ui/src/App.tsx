import { useEffect, useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { Close, Icon, List } from "@/components/quartz/icon";
import { cn } from "@/lib/quartz/utils";
import { hasKey, on, type Hands } from "./core";
import { useLive, useNode } from "./node";
import { Mark, Uni } from "./parts/Uni";
import { Overview } from "./screens/Overview";
import { Browser } from "./screens/Browser";
import { Routes } from "./screens/Routes";
import { Money } from "./screens/Money";
import { payments, PAYMENTS_WORD } from "./lib/payments";
import { handsNotice } from "./lib/hands";
import { termsDue } from "./lib/terms";
import { Vault } from "./screens/Vault";
import { Access } from "./screens/Access";
import { ActivityLog } from "./screens/Activity";
import { Leaderboard } from "./screens/Leaderboard";
import { Settings } from "./screens/Settings";
import { Welcome } from "./screens/Welcome";

const areas = [
  { id: "node", label: "Node" },
  { id: "browser", label: "Browser" },
  { id: "routes", label: "My routes" },
  { id: "money", label: "Money" },
  { id: "vault", label: "Vault" },
  { id: "access", label: "Agent access" },
  { id: "activity", label: "Activity" },
  { id: "board", label: "Leaderboard" },
  { id: "settings", label: "Settings" },
] as const;

export type AreaId = (typeof areas)[number]["id"];

function useArea(): [AreaId | "welcome", (a: AreaId) => void] {
  const read = () => {
    // #wallet is the Money screen's name from before, kept for links to it.
    const id = window.location.hash.slice(1) === "wallet" ? "money" : window.location.hash.slice(1);
    if (id === "welcome") return "welcome" as const;
    return (areas.some((a) => a.id === id) ? id : "node") as AreaId;
  };
  const [area, setArea] = useState(read);
  useEffect(() => {
    const onChange = () => setArea(read());
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return [area, (a) => (window.location.hash = a)];
}

export function App() {
  const node = useNode();
  const [area, go] = useArea();
  const [menu, setMenu] = useState(false);
  // `created` stays true for as long as the node that made the key runs: leaving Welcome is remembered here.
  const [opened, setOpened] = useState(false);

  // A new identity starts on the welcome screen; so does #welcome, to look at it again, and a node whose owner hasn't
  // answered for its current terms (the node holds off the network until they do).
  const unaccepted = node.settings.data !== null && termsDue(node.settings.data.terms_accepted, node.info.terms_version);
  if (area === "welcome" || (node.identity.data?.created && !opened) || unaccepted) {
    return (
      <Welcome
        onDone={() => {
          setOpened(true);
          go("node");
        }}
      />
    );
  }

  const paused = node.settings.data?.paused ?? false;
  const pay = payments(node.chain.data);
  const mood = paused ? "sleepy" : !node.live || pay === "offline" ? "nervous" : "neutral";
  const state = !node.live ? "Not reachable" : paused ? "Paused" : pay === "offline" ? PAYMENTS_WORD.offline : "Online";

  const nav = (
    <nav aria-label="Areas" className="flex flex-col gap-0.5">
      {areas.map((a) => (
        <a
          key={a.id}
          href={`#${a.id}`}
          onClick={() => setMenu(false)}
          aria-current={a.id === area ? "page" : undefined}
          className={cn(
            "flex h-(--control) items-center justify-between rounded-md px-2 type-label text-text-2 outline-none hover:bg-hover hover:text-text-1 focus-visible:focus-ring",
            a.id === area && "bg-selected text-text-1",
          )}
        >
          {a.label}
        </a>
      ))}
    </nav>
  );

  // Test mode on the devnet, nothing while payments run on a live network, and why when they don't.
  const chainBadge = pay === "open" ? null : pay === "not_open" ? "Payments not open yet" : PAYMENTS_WORD[pay];

  return (
    <div className="app-frame flex min-h-dvh">
      <aside className="sticky top-0 hidden h-dvh w-(--sidebar) shrink-0 flex-col gap-6 px-3 pt-3 pb-4 md:flex">
        <a href="#node" className="flex h-(--topbar) items-center gap-2 px-2 outline-none focus-visible:focus-ring">
          <Mark className="w-6" />
          <span className="type-heading-sm tracking-heading text-text-1">Unbrowse</span>
        </a>
        {nav}
        <NodeCard mood={mood} state={state} />
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="sticky top-0 z-10 flex h-(--topbar) shrink-0 items-center gap-2 bg-(--surface-canvas) px-(--gutter-sm) md:px-2">
          <Button variant="ghost" size="icon-sm" className="md:hidden" aria-label="Open menu" onClick={() => setMenu(true)}>
            <Icon icon={List} />
          </Button>
          <div className="ms-auto flex items-center gap-2">
            {chainBadge && <Badge status={pay === "offline" ? "warn" : undefined}>{chainBadge}</Badge>}
            {area !== "browser" && <HandsNotice go={go} />}
          </div>
        </header>

        <main className="sheet mx-0 mb-0 min-w-0 flex-1 md:me-2 md:mb-2">
          <div className="mx-auto flex w-full max-w-(--container) flex-col gap-6 px-(--gutter-sm) py-6 sm:px-(--gutter)">
            {!node.live && (
              <p className="type-body text-text-2">
                {hasKey
                  ? "Can't reach the node on this machine. Start the Unbrowse app."
                  : "Open this window from the link its server printed (Window: …#key=…)."}
              </p>
            )}
            <ShareNotice go={go} />
            {area === "node" && <Overview go={go} />}
            {area === "browser" && <Browser />}
            {area === "routes" && <Routes />}
            {area === "money" && <Money />}
            {area === "vault" && <Vault />}
            {area === "access" && <Access />}
            {area === "activity" && <ActivityLog />}
            {area === "board" && <Leaderboard />}
            {area === "settings" && <Settings />}
          </div>
        </main>
      </div>

      {menu && (
        <div className="fixed inset-0 z-(--z-overlay) flex flex-col gap-6 bg-(--surface-canvas) p-4 md:hidden" role="dialog" aria-modal="true" aria-label="Menu">
          <div className="flex items-center gap-2">
            <Mark className="w-6" />
            <span className="type-heading-sm text-text-1">Unbrowse</span>
            <Button variant="ghost" size="icon-sm" className="ms-auto" aria-label="Close menu" onClick={() => setMenu(false)}>
              <Icon icon={Close} />
            </Button>
          </div>
          {nav}
          <NodeCard mood={mood} state={state} />
        </div>
      )}
    </div>
  );
}

/** An agent waits on the owner for a page, or the owner holds one: one press to it from any screen. */
function HandsNotice({ go }: { go: (a: AreaId) => void }) {
  const hands = useLive("hands");
  useEffect(() => {
    const off = on("hands", hands.reload);
    return off;
  }, [hands.reload]);
  const notice = handsNotice(hands.data);
  if (!notice) return null;
  return <Button size="sm" variant={notice.urgent ? "primary" : "secondary"} onClick={() => go("browser")}>{notice.word}</Button>;
}

/** Once, on the first run with sharing on: the node shares what it learns, and where to turn that off. */
function ShareNotice({ go }: { go: (a: AreaId) => void }) {
  const node = useNode();
  const s = node.settings.data;
  if (!s || s.share_notice_seen || (s.share_routes ?? "used") === "off") return null;
  // A "seen" that didn't save shows the notice once more: nothing worse, so it isn't said.
  const seen = () => node.saveSettings({ share_notice_seen: true }).catch(() => {});
  return (
    <div className="flex flex-col gap-3 rounded-xl bg-well p-4 sm:flex-row sm:items-center">
      <p className="type-body text-text-1">
        {s.share_routes === "all" ? "Sharing is on: every route your node learns is listed, and you earn its fee." : "Sharing is on: routes your agents keep using are listed, and you earn their fee."}{" "}
        <span className="text-text-2">Your sessions never go with them.</span>
      </p>
      <div className="flex shrink-0 gap-2">
        <Button size="sm" variant="secondary" onClick={() => { seen(); go("settings"); }}>Settings</Button>
        <Button size="sm" onClick={seen}>Got it</Button>
      </div>
    </div>
  );
}

/** Uni at the foot of the frame, showing what the node is doing. The word carries the state; Uni is the face. */
function NodeCard({ mood, state }: { mood: "neutral" | "sleepy" | "nervous"; state: string }) {
  const node = useNode();
  return (
    <div className="mt-auto flex items-end gap-3 px-2">
      <Uni mood={mood} className="w-14 shrink-0" />
      <div className="flex min-w-0 flex-col gap-0.5 pb-1">
        <span className="type-label text-text-1">{state}</span>
        <span className="truncate type-code-sm text-text-3">{node.info.name}</span>
        <span className="type-label-sm text-text-3 data">Version {node.info.version}</span>
      </div>
    </div>
  );
}
