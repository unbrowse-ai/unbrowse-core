import { useCallback, useEffect, useRef, useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { Empty, EmptyHeader, EmptyTitle } from "@/components/quartz/ui/empty-state";
import { PageHeader, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Status } from "@/components/quartz/ui/status";
import type { HandsAsk, HandsInput, HandsPage } from "../core";
import { call, frame, on, said } from "../core";
import { useLive, useAction } from "../node";
import { Tabs } from "../parts/Tabs";
import { askTitle, pageless, payNote } from "../lib/hands";
import { Fail } from "../parts/Fail";

// Browser (the native window's screens/browser.zig): the node's site browsers, run with no window, shown here as a live picture
// the owner can use. A click on the picture is a click at the same point on the page; typed keys go to the page. For
// what only the owner can do (sign in, a two-step code, a check that wants a person), whether an agent asked or not.
// Agents' commands on the site wait while the owner has the page, and never see what was typed.

/** The keys that move about a form, by the name the node takes. Printable keys go as text. */
type HandsKey = Extract<HandsInput, { kind: "key" }>["key"];
const KEYS = new Set<string>(["Enter", "Tab", "Backspace", "Delete", "Escape", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown"] satisfies HandsKey[]);
const isKey = (k: string): k is HandsKey => KEYS.has(k);

export function Browser() {
  const hands = useLive("hands");
  const [site, setSite] = useState("");
  const browsers = hands.data?.browsers ?? [];
  const asks = hands.data?.asks ?? [];

  // A page changing hands refetches the list; an agent asking for the owner brings its page up.
  useEffect(() => {
    const off = on("hands", (ev) => {
      hands.reload();
      if (ev.kind === "ask") setSite(ev.site);
    });
    return off;
  }, [hands.reload]);

  // The site shown: the one already chosen while it's listed, else the one an agent asked about, else the first.
  useEffect(() => {
    if (site && (browsers.some((b) => b.site === site) || asks.some((k) => k.site === site))) return;
    const want = asks[0]?.site ?? browsers[0]?.site;
    if (want && want !== site) setSite(want);
  }, [hands.data]);

  // Leaving the screen stops the pictures; a page the owner holds stays theirs.
  useEffect(() => () => void call("hands_stop").catch(() => {}), []);

  const shown = browsers.find((b) => b.site === site);
  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Browser</PageHeaderTitle>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>
      <Fail error={hands.error} />
      {asks.filter((k) => k.site === site).map((k) => <AskCard key={k.id} ask={k} onExpired={hands.reload} />)}
      {browsers.length > 1 && (
        <Tabs label="Site browsers" value={site} onValueChange={setSite} items={browsers.map((b) => ({ value: b.site, label: b.held ? `${b.site} (yours)` : b.site }))} />
      )}
      {pageless(asks, site) ? null : site ? (
        <Page site={site} url={shown?.url ?? ""} held={shown?.held ?? false} asked={asks.some((k) => k.site === site)} />
      ) : (
        <Empty>
          <EmptyHeader>
            <EmptyTitle>No browser open</EmptyTitle>
          </EmptyHeader>
        </Empty>
      )}
    </>
  );
}

function AskCard({ ask, onExpired }: { ask: HandsAsk; onExpired: () => void }) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  const act = useAction();
  const busy = act.busy !== null;
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(t);
  }, []);
  const left = Math.max(0, Math.round(ask.expires_at - now));
  // Past its time the agent has moved on: the node's list says so, and nothing here can answer it.
  const over = left === 0;
  useEffect(() => {
    if (over) onExpired();
  }, [over, onExpired]);
  // A failed answer is said: an approval that didn't reach the node leaves the agent waiting.
  const give = (done: boolean) => act.run("give", "hands_give_back", { site: ask.site, done });
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>{askTitle(ask)}</PanelTitle>
        <PanelMeta>
          {over ? <Status status="idle">Timed out</Status> : <Status status="waiting" className="data">{Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")} left</Status>}
        </PanelMeta>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        {ask.pay?.route && (
          <div className="flex flex-col gap-1 type-body text-text-2">
            <span>The call: {ask.pay.route}</span>
            {ask.pay.inputs?.map((i) => <span key={i}>{i}</span>)}
          </div>
        )}
        {ask.pay && <p className="type-body text-text-2">{payNote(ask.pay)}</p>}
        <div className="flex flex-wrap gap-2">
          <Button pending={busy} disabled={over} onClick={() => give(true)}>{ask.pay ? "Approve payment" : "Done, give it back"}</Button>
          <Button variant="secondary" disabled={busy || over} onClick={() => give(false)}>{ask.pay ? "Decline" : "Can't do it"}</Button>
        </div>
        <Fail error={act.error} />
      </PanelBody>
    </Panel>
  );
}

/** One site's page: its newest picture, and what the owner does on it passed on, one at a time, in the order done. */
function Page({ site, url, held, asked }: { site: string; url: string; held: boolean; asked: boolean }) {
  const [page, setPage] = useState<HandsPage | null>(null);
  const [pic, setPic] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const walk = useRef("");
  const fetching = useRef<{ busy: boolean; again: boolean }>({ busy: false, again: false });
  const queue = useRef<Promise<void>>(Promise.resolve());
  const surface = useRef<HTMLDivElement>(null);

  // The newest picture of the page's walk. Pictures that come while one is fetched fold into one more fetch.
  const show = useCallback(async () => {
    const f = fetching.current;
    if (f.busy) return void (f.again = true);
    f.busy = true;
    try {
      do {
        f.again = false;
        const at = walk.current;
        if (!at) return;
        const blob = await frame(at).catch(() => null);
        if (blob && at === walk.current) setPic((old) => (old && URL.revokeObjectURL(old), URL.createObjectURL(blob)));
      } while (f.again);
    } finally {
      f.busy = false;
    }
  }, []);

  useEffect(() => {
    let gone = false;
    walk.current = "";
    setPic((old) => (old && URL.revokeObjectURL(old), null));
    // Another site's page: its address isn't this one's.
    setPage(null);
    setError(null);
    call("hands_watch", { site })
      .then((p) => {
        if (gone) return;
        setPage(p);
        walk.current = p.walk;
        void show();
      })
      .catch((e) => !gone && setError(said(e)));
    const off = on("hands_frame", (n) => n.walk === walk.current && void show());
    return () => {
      gone = true;
      off();
    };
  }, [site, show]);
  useEffect(() => () => setPic((old) => (old && URL.revokeObjectURL(old), null)), []);

  // Sent after everything sent before it, so what is typed reaches the page as typed.
  const send = useCallback(
    (input: HandsInput) => {
      queue.current = queue.current.then(() =>
        call("hands_input", { site, ...input })
          .then((p) => {
            setPage(p);
            setError(null);
          })
          .catch((e) => setError(said(e))),
      );
    },
    [site],
  );

  // Where a point lands on the picture: fractions of its width and height from its top left, or null off it.
  const at = (x: number, y: number): [number, number] | null => {
    const r = surface.current?.querySelector("img")?.getBoundingClientRect();
    if (!r || r.width <= 0 || r.height <= 0) return null;
    const fx = (x - r.left) / r.width;
    const fy = (y - r.top) / r.height;
    return fx >= 0 && fx <= 1 && fy >= 0 && fy <= 1 ? [fx, fy] : null;
  };

  // The wheel scrolls the page, not this window: a listener that may cancel it.
  useEffect(() => {
    const el = surface.current;
    if (!el) return;
    const wheel = (e: WheelEvent) => {
      const f = at(e.clientX, e.clientY);
      if (!f || e.deltaY === 0) return;
      e.preventDefault();
      send({ kind: "scroll", x: f[0], y: f[1], dy: Math.round(e.deltaY) });
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [send, pic != null]);

  // `held` is from the node's list, which every change of hands reloads: `page` is from when this page was first watched.
  const giveBack = () => call("hands_give_back", { site, done: true }).catch((e) => setError(said(e)));
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>{site}</PanelTitle>
        <PanelMeta className="flex min-w-0 items-center gap-3">
          <span className="truncate type-code-sm text-text-3">{page?.url ?? url}</span>
          {held ? <Badge kind="run" label="You have the page" /> : <Status status="idle">Agents have the page</Status>}
          {held && !asked && <Button size="xs" variant="secondary" onClick={giveBack}>Give back</Button>}
        </PanelMeta>
      </PanelHeader>
      <PanelBody className="items-center gap-3 p-4">
        {pic ? (
          <div
            ref={surface}
            role="application"
            tabIndex={0}
            aria-label={`${site}'s page. Click to take it from the agents; typing goes to the page, Command-V pastes.`}
            className="w-full overflow-hidden rounded-lg outline-none focus-visible:focus-ring"
            onClick={(e) => {
              const f = at(e.clientX, e.clientY);
              if (f) send({ kind: "click", x: f[0], y: f[1], clicks: e.detail >= 2 ? 2 : 1 });
            }}
            onKeyDown={(e) => {
              // Command-V and Control-V paste (onPaste); other shortcuts stay this window's.
              if (e.metaKey || e.ctrlKey || e.altKey) return;
              if (isKey(e.key)) {
                e.preventDefault();
                send({ kind: "key", key: e.key });
              } else if (e.key.length === 1) {
                e.preventDefault();
                send({ kind: "text", text: e.key });
              }
            }}
            onPaste={(e) => {
              // The clipboard's text, typed into the page as one line (a password from a password manager).
              e.preventDefault();
              const one = e.clipboardData.getData("text").replace(/[\r\n\t]/g, " ").trim();
              if (one && one.length <= 4096) send({ kind: "text", text: one });
            }}
          >
            <img src={pic} alt={`The page on ${site}`} draggable={false} className="block h-auto w-full select-none" />
          </div>
        ) : (
          <p className="w-full rounded-lg bg-well p-6 type-body text-text-3">Waiting for the page's picture.</p>
        )}
        {error && <p className="w-full type-body text-fail-text">{error}</p>}
      </PanelBody>
    </Panel>
  );
}
