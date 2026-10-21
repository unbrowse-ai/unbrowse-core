import { useEffect, useMemo, useRef, useState } from "react";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { inApp, onPayload, type Activity, type Agent, type CallEvent, type Route, type Site } from "../core";
import { uni, type Mood } from "./art";

// This node as the film's city: every site an agent has walked is a building, every route a door on it with the
// chalk U beside it, lit in Uni's blue once it is listed. Nothing moves on its own. When an agent calls a route a
// light leaves that agent for that door, and the door answers with the call's status and time.

const W = 1000;
const H = 380;
const GROUND = 322;
const STREET = { from: 236, to: 984 };
const MAX_BUILDINGS = 7;
const MAX_DOORS = 4;
const FLIGHT_MS = 900;
const ANSWER_MS = 3200;

type Building = { host: string; routes: Route[]; x: number; w: number; h: number; roof: number; seed: number };
type Figure = { name: string; x: number };
type Flight = { id: string; agent: string; route: string; started: number; answer?: { ok: boolean; ms: number | null; at: number } };

function hash(s: string) {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return h >>> 0;
}

const rootHost = (r: Route) => {
  try {
    return new URL(r.root).host.replace(/^www\./, "");
  } catch {
    return r.site;
  }
};

function layout(sites: Site[], routes: Route[]): { buildings: Building[]; more: number } {
  const byHost = new Map<string, Route[]>();
  for (const s of sites) byHost.set(s.host.replace(/^www\./, ""), []);
  for (const r of routes) {
    const h = rootHost(r);
    byHost.set(h, [...(byHost.get(h) ?? []), r]);
  }
  const all = [...byHost.entries()].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]));
  const shown = all.slice(0, MAX_BUILDINGS);
  const gap = 18;
  const span = STREET.to - STREET.from;
  const w = Math.min(150, (span - gap * (shown.length - 1)) / Math.max(shown.length, 1));
  const used = shown.length * w + (shown.length - 1) * gap;
  const start = STREET.from + (span - used) / 2;
  return {
    buildings: shown.map(([host, rs], i) => {
      const seed = hash(host);
      return { host, routes: rs, x: start + i * (w + gap), w, h: 118 + Math.min(rs.length, 4) * 34 + (seed % 46), roof: seed % 3, seed };
    }),
    more: Math.max(0, all.length - shown.length),
  };
}

function doorAt(b: Building, i: number) {
  const n = Math.min(b.routes.length, MAX_DOORS);
  const dw = 22;
  const pitch = Math.min(40, (b.w - 16) / Math.max(n, 1));
  const x = b.x + b.w / 2 - ((n - 1) * pitch) / 2 + i * pitch - dw / 2;
  return { x, y: GROUND - 40, w: dw, h: 40 };
}

/** The arc a call flies along: up out of the agent's hands, over the street, down onto the door. */
function arc(from: Figure, b: Building, i: number) {
  const d = doorAt(b, i);
  const ax = from.x + 30;
  const ay = GROUND - 62;
  const dx = d.x + d.w / 2;
  const dy = d.y - 4;
  const lift = 120 + Math.abs(dx - ax) * 0.12;
  return `M ${ax} ${ay} C ${ax + 40} ${ay - lift}, ${dx - 30} ${dy - lift}, ${dx} ${dy}`;
}

const reduced = () => typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

export function City({ sites, routes, agents, activity, className }: { sites: Site[]; routes: Route[]; agents: Agent[]; activity: Activity[]; className?: string }) {
  const { buildings, more } = useMemo(() => layout(sites, routes), [sites, routes]);
  const live = agents.filter((a) => !a.revoked && a.expires > Date.now() / 1000);
  const [flights, setFlights] = useState<Flight[]>([]);
  const [now, setNow] = useState(() => performance.now());

  // Figures on the left: the agents that hold keys, plus anyone else a call has come from (you, trying a route).
  const names = useMemo(() => {
    const n = live.map((a) => a.name);
    for (const f of flights) if (!n.includes(f.agent)) n.push(f.agent);
    return n.slice(0, 3);
  }, [live, flights]);
  const figures: Figure[] = names.map((name, i) => ({ name, x: 22 + i * 68 }));

  useEffect(() => {
    if (!inApp) return;
    const off = onPayload<CallEvent>("call", (e) =>
      setFlights((fs) => {
        const t = performance.now();
        const live = fs.filter((f) => !f.answer || t - f.answer.at < ANSWER_MS);
        if (e.phase === "start") return [...live, { id: `${e.route}-${e.at}-${t}`, agent: e.agent, route: e.route, started: t }];
        const i = live.findIndex((f) => f.route === e.route && f.agent === e.agent && !f.answer);
        const answer = { ok: !!e.ok, ms: e.ms, at: t };
        if (i < 0) return [...live, { id: `${e.route}-${e.at}-${t}`, agent: e.agent, route: e.route, started: t - FLIGHT_MS, answer }];
        return live.map((f, j) => (j === i ? { ...f, answer } : f));
      }),
    );
    return () => void off.then((f) => f());
  }, []);

  // A frame clock only while something is in the air or a door is still answering; at rest nothing runs.
  const busy = flights.some((f) => !f.answer || now - f.answer.at < ANSWER_MS);
  useEffect(() => {
    if (!busy) return;
    let raf = requestAnimationFrame(function tick(t) {
      setNow(t);
      raf = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(raf);
  }, [busy]);

  const doorOf = (route: string) => {
    for (const b of buildings) {
      const i = b.routes.slice(0, MAX_DOORS).findIndex((r) => r.id === route);
      if (i >= 0) return { b, i };
    }
    return null;
  };

  // The routes each agent has used, from the activity log: drawn as faint chalk lines from the agent to the door.
  const used = useMemo(() => {
    const out: { fig: Figure; b: Building; i: number }[] = [];
    for (const fig of figures) {
      for (const b of buildings) {
        b.routes.slice(0, MAX_DOORS).forEach((r, i) => {
          if (activity.some((a) => a.kind === "call" && a.who === fig.name && a.what === r.what && (a.site === r.site || a.site === rootHost(r)))) out.push({ fig, b, i });
        });
      }
    }
    return out;
  }, [figures.map((f) => f.name).join(), buildings, activity]);

  const mood = (name: string): Mood => {
    const f = flights.filter((x) => x.agent === name).at(-1);
    if (!f) return "neutral";
    if (!f.answer) return "determined";
    if (now - f.answer.at > ANSWER_MS) return "neutral";
    return f.answer.ok ? "happy" : "nervous";
  };

  const listed = routes.filter((r) => r.listing?.live).length;
  // The sky ends just above the tallest thing drawn: a building's roof or a call's arc.
  const top = Math.max(0, Math.min(GROUND - 230, ...buildings.map((b) => GROUND - b.h - 44)));
  const paths = useRef(new Map<string, SVGPathElement>());

  return (
    <Panel className={className} aria-labelledby="city-title">
      <PanelHeader>
        <PanelTitle id="city-title">This node's city</PanelTitle>
        <PanelMeta>
          {routes.length} doors, {listed} lit
        </PanelMeta>
      </PanelHeader>
      <PanelBody className="gap-2 p-2">
        {buildings.length === 0 && (
          <p className="px-2 pt-2 type-body text-text-2">
            No doors yet. When an agent has the node learn a page, the site goes up here as a building, and the call it kept becomes a door with the chalk U beside it.
          </p>
        )}
        <div className="city overflow-x-auto">
          <svg viewBox={`0 ${top} ${W} ${H - top}`} className="block h-auto w-full min-w-160" role="group" aria-label="The sites this node knows, as buildings, with a door for each route">
            <defs>
              {/* The film's hand: every line a little uneven, the way the brush draws it. Static; nothing animates it. */}
              <filter id="hand" x="-5%" y="-5%" width="110%" height="110%">
                <feTurbulence type="fractalNoise" baseFrequency="0.035" numOctaves="2" seed="7" />
                <feDisplacementMap in="SourceGraphic" scale="2.6" />
              </filter>
            </defs>

            <g filter="url(#hand)" fill="none" strokeLinecap="round" strokeLinejoin="round">
              <path d={`M 8 ${GROUND} H ${W - 8}`} stroke="var(--ink)" strokeWidth="2.5" />
              <path d={`M 8 ${GROUND + 14} H ${W - 8}`} stroke="var(--border-strong)" strokeWidth="1.2" strokeDasharray="18 14" />
              {used.map(({ fig, b, i }) => (
                <path key={`${fig.name}-${b.host}-${i}`} d={arc(fig, b, i)} stroke="var(--border-strong)" strokeWidth="1.4" strokeDasharray="2 7" />
              ))}
              {buildings.map((b) => (
                <BuildingShape key={b.host} b={b} />
              ))}
            </g>

            {buildings.map((b) =>
              b.routes.slice(0, MAX_DOORS).map((r, i) => {
                const d = doorAt(b, i);
                const f = flights.filter((x) => x.route === r.id && x.answer && now - x.answer.at < ANSWER_MS).at(-1);
                const lit = !!r.listing?.live;
                const answer = f?.answer;
                const fill = answer ? (answer.ok ? "var(--hue-1-mark)" : "var(--fail-mark)") : lit ? "var(--hue-3-mark)" : "var(--surface-page)";
                const label = `${r.what} on ${b.host}${lit ? ", listed" : ""}, ${r.stats.calls} calls, ${r.stats.passed} passed`;
                return (
                  <a key={r.id} href="#routes" aria-label={label}>
                    <title>{label}</title>
                    <g filter="url(#hand)" strokeLinecap="round" strokeLinejoin="round">
                      <rect className="door-frame" x={d.x} y={d.y} width={d.w} height={d.h} rx="2" fill={fill} stroke="var(--ink)" strokeWidth="2.2" style={{ transition: reduced() ? undefined : "fill var(--dur-slow) ease-out" }} />
                      <circle cx={d.x + d.w - 6} cy={d.y + d.h / 2 + 2} r="1.6" fill="var(--ink)" />
                      {/* the chalk U, beside the door */}
                      <path d={`M ${d.x + d.w + 6} ${d.y + 6} v 9 a 5.5 5.5 0 0 0 11 0 v -9`} fill="none" stroke={lit ? "var(--hue-3-mark)" : "var(--ink)"} strokeWidth="2.6" />
                    </g>
                    {answer && (
                      <text x={d.x + d.w / 2} y={d.y - 10} textAnchor="middle" className="type-label data" fill={answer.ok ? "var(--text-1)" : "var(--fail-text)"}>
                        {answer.ok ? `${answer.ms ?? ""} ms` : "Failed"}
                      </text>
                    )}
                  </a>
                );
              }),
            )}

            {buildings.map((b) => (
              <text key={b.host} x={b.x + b.w / 2} y={GROUND + 36} textAnchor="middle" className="type-label-sm" fill="var(--text-2)">
                {b.host.length > 22 ? `${b.host.slice(0, 20)}…` : b.host}
                {b.routes.length > MAX_DOORS ? ` +${b.routes.length - MAX_DOORS}` : ""}
              </text>
            ))}

            {figures.map((fig) => (
              <g key={fig.name}>
                <image href={uni[mood(fig.name)]} x={fig.x} y={GROUND - 72} width="60" height="72" aria-hidden="true" />
                <text x={fig.x + 30} y={GROUND + 36} textAnchor="middle" className="type-label-sm" fill="var(--text-2)">
                  {fig.name.length > 11 ? `${fig.name.slice(0, 10)}…` : fig.name}
                </text>
              </g>
            ))}

            {/* Calls in the air: a light rides the arc from the agent to the door. */}
            {flights.map((f) => {
              const fig = figures.find((x) => x.name === f.agent);
              const door = doorOf(f.route);
              if (!fig || !door) return null;
              const d = arc(fig, door.b, door.i);
              const t = reduced() ? 1 : Math.min(1, (now - f.started) / FLIGHT_MS);
              if (f.answer && now - f.answer.at > 260) return null;
              const el = paths.current.get(f.id);
              const e = 1 - Math.pow(1 - t, 3);
              const p = el ? el.getPointAtLength(el.getTotalLength() * e) : null;
              return (
                <g key={f.id} aria-hidden="true">
                  <path
                    ref={(x) => {
                      if (x) paths.current.set(f.id, x);
                    }}
                    d={d}
                    fill="none"
                    stroke="var(--hue-1-mark)"
                    strokeWidth="2.4"
                    strokeLinecap="round"
                    pathLength={1}
                    strokeDasharray={`${e} 1`}
                  />
                  {p && <circle cx={p.x} cy={p.y} r="6" fill="var(--hue-1-mark)" stroke="var(--ink)" strokeWidth="1.6" />}
                </g>
              );
            })}
          </svg>
        </div>
        <p className="sr-only" aria-live="polite">
          {flights
            .filter((f) => f.answer && now - f.answer.at < ANSWER_MS)
            .map((f) => `${f.agent} called ${routes.find((r) => r.id === f.route)?.what ?? "a route"}: ${f.answer!.ok ? `passed in ${f.answer!.ms} ms` : "failed"}.`)
            .join(" ")}
        </p>
      </PanelBody>
    </Panel>
  );
}

/** One building in the film's line: a body, a roof that differs by site, rows of windows. */
function BuildingShape({ b }: { b: Building }) {
  const top = GROUND - b.h;
  const empty = b.routes.length === 0;
  const ink = empty ? "var(--border-strong)" : "var(--ink)";
  const cols = Math.max(2, Math.floor((b.w - 20) / 22));
  const rows = Math.max(1, Math.floor((b.h - 78) / 28));
  const windows = [];
  for (let r = 0; r < rows; r++)
    for (let c = 0; c < cols; c++) {
      const x = b.x + 12 + c * ((b.w - 24) / cols) + 3;
      const y = top + 18 + r * 28;
      windows.push(<rect key={`${r}-${c}`} x={x} y={y} width="10" height="14" rx="1" stroke="var(--border-strong)" strokeWidth="1.3" />);
    }
  return (
    <g>
      <rect x={b.x} y={top} width={b.w} height={b.h} fill="var(--surface-page)" stroke={ink} strokeWidth="2.4" strokeDasharray={empty ? "6 6" : undefined} />
      {b.roof === 0 && <path d={`M ${b.x - 4} ${top} H ${b.x + b.w + 4} M ${b.x + 6} ${top - 7} H ${b.x + b.w - 6} V ${top}`} stroke={ink} strokeWidth="2" />}
      {b.roof === 1 && <path d={`M ${b.x + b.w * 0.2} ${top} V ${top - 14} H ${b.x + b.w * 0.6} V ${top}`} stroke={ink} strokeWidth="2" fill="var(--surface-page)" />}
      {b.roof === 2 && (
        <path d={`M ${b.x + b.w * 0.68} ${top} V ${top - 10} M ${b.x + b.w * 0.84} ${top} V ${top - 10} M ${b.x + b.w * 0.62} ${top - 10} H ${b.x + b.w * 0.9} V ${top - 30} H ${b.x + b.w * 0.62} Z`} stroke={ink} strokeWidth="2" fill="var(--surface-page)" />
      )}
      {windows}
    </g>
  );
}
