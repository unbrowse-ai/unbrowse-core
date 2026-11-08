import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Status } from "@/components/quartz/ui/status";
import { cn } from "@/lib/quartz/utils";
import { on, type Eye, type Scored, type Sort } from "../core";
import { reducedMotion } from "../lib/motion";

// The agent's eye: while an agent's learn runs, the node's browser reports each response as it lands, then the calls
// it weighed, the one it kept and why. Only what happened moves: a row arrives, the kept call lifts out of the stream.

type Seen = Extract<Eye, { kind: "seen" }>;
type Walk = {
  id: string;
  url: string;
  goal: string;
  agent: string;
  seen: Seen[];
  total: number;
  sorts: Record<Sort, number>;
  scored?: { exchanges: number; candidates: Scored[] };
  picked?: Extract<Eye, { kind: "picked" }>;
  saved?: Extract<Eye, { kind: "saved" }>;
  failed?: string;
  /** The line to the node dropped with the walk under way: how it went wasn't seen. Any event of it clears this. */
  lost?: boolean;
};

const SHOWN = 8;
const none: Record<Sort, number> = { page: 0, data: 0, asset: 0, gate: 0, noise: 0 };

function useEye() {
  const [walk, setWalk] = useState<Walk | null>(null);
  useEffect(() => {
    const off = on("eye", (e) =>
      setWalk((w) => {
        if (e.kind === "started") return { id: e.walk, url: e.url, goal: e.goal, agent: e.agent, seen: [], total: 0, sorts: { ...none } };
        if (!w || w.id !== e.walk) return w;
        w = { ...w, lost: false };
        switch (e.kind) {
          case "seen":
            return { ...w, seen: [e, ...w.seen].slice(0, SHOWN), total: w.total + 1, sorts: { ...w.sorts, [e.sort]: w.sorts[e.sort] + 1 } };
          case "scored":
            return { ...w, scored: { exchanges: e.exchanges, candidates: e.candidates } };
          case "picked":
            return { ...w, picked: e };
          case "saved":
            return { ...w, saved: e };
          case "failed":
            return { ...w, failed: e.error };
          default:
            // An event a newer node sends that this window doesn't know: the walk stays as it was.
            return w;
        }
      }),
    );
    // The line came back: whatever a walk under way did meanwhile was said to no one.
    const back = on("open", () => setWalk((w) => (w && !w.saved && !w.failed ? { ...w, lost: true } : w)));
    return () => {
      off();
      back();
    };
  }, []);
  return walk;
}

const host = (url: string) => {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
};
const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;
const size = (b: number) => (b >= 1024 ? `${Math.round(b / 1024)} KB` : b ? `${b} B` : "");
const sortWords: Record<Sort, string> = { data: "data", page: "page", asset: "asset", gate: "gate", noise: "ping" };

/** Where the walk is, as the panel's status and word. */
function standing(walk: Walk | null): ["idle" | "fail" | "ok" | "running", string] {
  if (!walk) return ["idle", "Idle"];
  if (walk.lost) return ["idle", "Lost sight of this walk"];
  if (walk.failed) return ["fail", "Failed"];
  if (walk.saved) return ["ok", "Kept a route"];
  if (walk.picked) return ["running", "Keeping"];
  if (walk.scored) return ["running", "Weighing"];
  return ["running", "Walking"];
}

export function AgentsEye({ onOpenRoutes, className }: { onOpenRoutes: () => void; className?: string }) {
  const walk = useEye();
  const rows = useRef(new Map<string, HTMLLIElement>());
  const kept = useRef<HTMLDivElement>(null);
  const from = useRef<DOMRect | null>(null);

  // The kept call lifts out of the stream: remember where its row was, then move the kept block from there.
  const pickedKey = walk?.picked ? `${walk.picked.host}${walk.picked.path}` : null;
  if (pickedKey && !from.current) from.current = rows.current.get(pickedKey)?.getBoundingClientRect() ?? null;
  useLayoutEffect(() => {
    if (!pickedKey || !kept.current) return;
    const to = kept.current.getBoundingClientRect();
    const start = from.current;
    if (!reducedMotion()) {
      kept.current.animate(
        start
          ? [{ transform: `translate(${start.left - to.left}px, ${start.top - to.top}px)`, opacity: 0.6 }, { transform: "none", opacity: 1 }]
          : [{ transform: "translateY(8px)", opacity: 0 }, { transform: "none", opacity: 1 }],
        { duration: 520, easing: "cubic-bezier(0.2, 0.8, 0.2, 1)" },
      );
    }
  }, [pickedKey]);
  useEffect(() => {
    from.current = null;
  }, [walk?.id]);

  const [status, word] = standing(walk);

  return (
    <Panel className={className} aria-labelledby="eye-title">
      <PanelHeader>
        <PanelTitle id="eye-title">Agent's eye</PanelTitle>
        <PanelMeta>
          <Status status={status} live>
            {word}
          </Status>
        </PanelMeta>
      </PanelHeader>
      <PanelBody className="min-h-0 flex-1 gap-3 p-4">
        {!walk ? (
          <p className="type-body text-text-2">No walk yet.</p>
        ) : (
          <>
            <div className="flex flex-col gap-1">
              <p className="type-body text-text-1">
                <span className="type-label">{walk.agent}</span> wants to {walk.goal.replace(/^./, (c) => c.toLowerCase())}
              </p>
              <p className="truncate type-code-sm text-text-2">{walk.url}</p>
              <p className="type-body-sm text-text-2" role="status">
                {walk.failed
                  ? walk.failed
                  : `${plural(walk.total, "response")} from ${host(walk.url)}: ${walk.sorts.data} with data, ${plural(walk.sorts.page, "page")}, ${plural(walk.sorts.asset, "asset")}, ${plural(walk.sorts.noise, "ping")}${walk.sorts.gate ? `, ${plural(walk.sorts.gate, "gate check")}` : ""}`}
              </p>
            </div>

            {walk.picked && (
              <div ref={kept} className="flex flex-col gap-2 rounded-soft bg-well p-3" data-kind="run" data-surface>
                <p className="type-label text-accent-label">Kept, picked by {walk.picked.by}</p>
                <p className="break-all type-code-sm text-text-1">
                  {walk.picked.method} {walk.picked.host}
                  {walk.picked.path}
                </p>
                <ul className="flex flex-col gap-0.5 type-body-sm text-text-2">
                  {walk.picked.reasons.map((r) => (
                    <li key={r}>{r.replace(/^./, (c) => c.toUpperCase())}</li>
                  ))}
                </ul>
                {walk.saved && (
                  <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
                    <p className="type-body-sm text-text-1">
                      Saved as a route: {walk.saved.steps} step{walk.saved.steps === 1 ? "" : "s"}
                      {walk.saved.inputs.length ? `, takes ${walk.saved.inputs.join(", ")}` : ""}
                    </p>
                    <Button size="sm" variant="secondary" onClick={onOpenRoutes}>
                      Open my routes
                    </Button>
                  </div>
                )}
              </div>
            )}

            {walk.scored && !walk.saved && (
              <div className="flex flex-col gap-1">
                <p className="type-label text-text-2">
                  Weighed {walk.scored.candidates.length} of {walk.scored.exchanges} calls
                </p>
                <ol className="flex flex-col">
                  {walk.scored.candidates.slice(0, 4).map((c) => (
                    <li key={c.index} className="flex items-baseline gap-2 type-code-sm">
                      <span className="w-10 shrink-0 text-right text-text-1 data">{c.noise ? "ping" : c.score}</span>
                      <span className={cn("truncate", c.noise ? "text-text-3" : "text-text-2")}>
                        {c.host}
                        {c.path}
                      </span>
                    </li>
                  ))}
                </ol>
              </div>
            )}

            <ol aria-label="Responses as they land, newest first" className="flex flex-col">
              {walk.seen.slice(0, walk.saved ? 4 : SHOWN).map((s) => {
                const key = `${s.host}${s.path}`;
                const lifted = pickedKey === key;
                return (
                  <li
                    key={s.n}
                    ref={(el) => {
                      if (el) rows.current.set(key, el);
                      else rows.current.delete(key);
                    }}
                    className={cn(
                      "grid grid-cols-[3rem_minmax(0,1fr)_auto] items-baseline gap-2 border-b border-faint py-1 type-code-sm last:border-0 motion-safe:animate-[eye-in_var(--dur-base)_ease-out]",
                      s.sort === "data" ? "text-text-1" : "text-text-3",
                      lifted && "opacity-30",
                    )}
                  >
                    <span>{s.method}</span>
                    <span className="truncate">
                      {s.host}
                      {s.path}
                    </span>
                    <span className="flex gap-2 data">
                      <span className={s.status >= 400 ? "text-fail-text" : undefined}>{s.status}</span>
                      <span className="hidden w-12 text-right sm:inline">{s.sort === "data" ? size(s.bytes) || sortWords[s.sort] : sortWords[s.sort]}</span>
                    </span>
                  </li>
                );
              })}
            </ol>
          </>
        )}
      </PanelBody>
    </Panel>
  );
}
