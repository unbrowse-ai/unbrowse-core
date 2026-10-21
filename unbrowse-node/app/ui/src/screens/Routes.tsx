import { useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { CallResult, Candidate, Route, RouteChain, WalkView } from "../core";
import { useAction, useLive, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { ago, count, pct, unb } from "../lib/money";

export function Routes() {
  const routes = useLive<Route[]>("routes");
  const node = useNode();
  const onChain = useLive<RouteChain[]>("routes_on_chain", undefined, 15000);
  const [running, setRunning] = useState<Route | null>(null);
  const [listing, setListing] = useState<Route | null>(null);
  const [removing, setRemoving] = useState<Route | null>(null);
  const act = useAction();
  const chainOf = (id: string) => onChain.data?.find((c) => c.id === id);
  const list = routes.data ?? [];
  const live = list.filter((r) => chainOf(r.id)?.live);

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">My routes</PageHeaderTitle>
            <PageHeaderDescription>
              {list.length === 0
                ? "No routes yet. Walk a page below and keep the call that carries its data."
                : `${list.length} route${list.length === 1 ? "" : "s"} learned, ${live.length} listed for other agents to pay for.`}
            </PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <Learn onKept={routes.reload} />

      <Table title="Routes" count={count(list.length)} status={routes.error ? "fail" : undefined}>
        <TableHeader>
          <TableRow>
            <TableHead className="w-[34%]">Route</TableHead>
            <TableHead className="text-end">Calls</TableHead>
            <TableHead className="text-end">Passed</TableHead>
            <TableHead className="text-end">Last call</TableHead>
            <TableHead className="text-end">Detail fee</TableHead>
            <TableHead>State</TableHead>
            <TableHead className="text-end"><span className="sr-only">Actions</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {routes.error ? (
            <TableRow><TableCell colSpan={7} className="type-body text-fail-text">{routes.error}</TableCell></TableRow>
          ) : list.length === 0 ? (
            <TableRow><TableCell colSpan={7} className="type-body text-text-2">Nothing learned yet.</TableCell></TableRow>
          ) : (
            list.map((r) => {
              const c = chainOf(r.id);
              const broken = r.stats.calls > 0 && r.stats.last_error != null;
              return (
                <TableRow key={r.id} status={broken ? "fail" : undefined}>
                  <TableCell>
                    <div className="type-label text-text-1">
                      {r.what} <span className="text-text-2">on {r.site}</span>
                    </div>
                    <div className="max-w-full truncate type-code-sm text-text-3">
                      {r.method} {r.path}
                    </div>
                    <div className="type-label-sm text-text-3">
                      {r.inputs.length ? `Inputs: ${r.inputs.map((i) => i.name).join(", ")}` : "No inputs"}
                      {r.browser_assisted && ", one step in the browser"}
                      {r.provisional && ", one sighting so far"}
                    </div>
                  </TableCell>
                  <TableCell className="text-end data">{count(r.stats.calls)}</TableCell>
                  <TableCell className="text-end data">{r.stats.calls ? pct(r.stats.passed / r.stats.calls, 0) : <span className="text-text-3">None yet</span>}</TableCell>
                  <TableCell className="text-end data">
                    {r.stats.last_ms != null ? (
                      <>
                        <div>{count(r.stats.last_ms)} ms</div>
                        <div className="type-label-sm text-text-3">{ago(r.stats.last_at)}</div>
                      </>
                    ) : (
                      <span className="text-text-3">Never</span>
                    )}
                  </TableCell>
                  <TableCell className="text-end data">{c?.live ? `${unb(c.fee)} UNB` : <span className="text-text-3">Not listed</span>}</TableCell>
                  <TableCell>
                    {broken ? (
                      <Status status="fail">Last call failed</Status>
                    ) : c?.live ? (
                      <Status status="ok">{c.held ? "Listed, held here" : "Listed"}</Status>
                    ) : c?.listed ? (
                      <Status status="idle">Delisted, unbonding</Status>
                    ) : (
                      <Status status="idle">Yours only</Status>
                    )}
                  </TableCell>
                  <TableCell className="text-end">
                    <div className="flex justify-end gap-1.5">
                      <Button size="xs" variant="secondary" onClick={() => setRunning(r)}>Run</Button>
                      <Button size="xs" variant="secondary" onClick={() => setListing(r)} disabled={!node.chain.data?.up}>{c?.live ? "Price" : "List"}</Button>
                      <Button size="xs" variant="ghost" onClick={() => setRemoving(r)}>Delete</Button>
                    </div>
                  </TableCell>
                </TableRow>
              );
            })
          )}
        </TableBody>
      </Table>
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}

      {running && <RunDialog route={running} onClose={() => setRunning(null)} />}
      {listing && <ListDialog route={listing} chain={chainOf(listing.id)} onClose={() => setListing(null)} />}
      <Dialog
        open={removing != null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={`Delete ${removing?.what}?`}
        description="The route is removed from this node. If it is listed, delist it first so its pledge starts unbonding."
        footer={
          <>
            <Button variant="secondary" onClick={() => setRemoving(null)}>Keep it</Button>
            <Button
              variant="destructive"
              disabled={!!(removing && chainOf(removing.id)?.live)}
              pending={act.busy === "delete"}
              onClick={async () => {
                await act.run("delete", "delete_route", { id: removing!.id });
                setRemoving(null);
                routes.reload();
              }}
            >
              Delete {removing?.what}
            </Button>
          </>
        }
      />
    </>
  );
}

/** US-005: walk a page in the node's browser, see the calls it made, keep the one that carries the data. */
function Learn({ onKept }: { onKept: () => void }) {
  const [url, setUrl] = useState("");
  const [walk, setWalk] = useState<WalkView | null>(null);
  const [keeping, setKeeping] = useState<Candidate | null>(null);
  const act = useAction();

  async function go() {
    setWalk(null);
    const w = await act.run<WalkView>("walk", "learn_walk", { url: url.trim() });
    if (w) setWalk(w);
  }

  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Learn a site</PanelTitle>
        <PanelMeta>The node's browser walks the page once</PanelMeta>
      </PanelHeader>
      <PanelBody className="gap-4 p-4">
        <form className="flex flex-wrap items-end gap-3" onSubmit={(e) => { e.preventDefault(); if (url.trim()) go(); }}>
          <Field
            className="min-w-0 flex-1"
            label="Page to learn from"
            placeholder="https://hn.algolia.com/?q=rust"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            hint="Put what you'd search for in the address: the page's query becomes the route's input."
          />
          <Button type="submit" pending={act.busy === "walk"} pendingLabel="Walking the page" disabled={!url.trim()}>Walk the page</Button>
        </form>
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
        {walk && (
          <div className="flex flex-col gap-2">
            <p className="type-body text-text-2">
              Saw {count(walk.exchanges)} requests on {walk.site}
              {walk.gates.length ? `, passing ${walk.gates.join(", ")} on the way` : ""}. {walk.candidates.length ? "Keep the call that carries the data you want:" : "None of them carried data. Try a page that shows results."}
            </p>
            <Table title="Calls the page made" count={walk.candidates.length}>
              <TableHeader>
                <TableRow>
                  <TableHead className="w-[50%]">Call</TableHead>
                  <TableHead>Answer</TableHead>
                  <TableHead className="text-end">Size</TableHead>
                  <TableHead className="text-end"><span className="sr-only">Keep</span></TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {walk.candidates.map((c) => (
                  <TableRow key={c.index}>
                    <TableCell>
                      <div className="type-label text-text-1">{c.page ? "The page itself" : c.host}</div>
                      <div className="max-w-xl truncate type-code-sm text-text-3">{c.method} {c.path}</div>
                    </TableCell>
                    <TableCell className="type-label-sm text-text-2">{c.keys.length ? c.keys.join(", ") : c.page ? "HTML" : "Data"}</TableCell>
                    <TableCell className="text-end data">{count(Math.max(1, Math.round(c.bytes / 1024)))} KB</TableCell>
                    <TableCell className="text-end"><Button size="xs" variant="secondary" onClick={() => setKeeping(c)}>Keep</Button></TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
      </PanelBody>
      {walk && keeping && <KeepDialog walk={walk} candidate={keeping} onClose={(kept) => { setKeeping(null); if (kept) { setWalk(null); setUrl(""); onKept(); } }} />}
    </Panel>
  );
}

function KeepDialog({ walk, candidate, onClose }: { walk: WalkView; candidate: Candidate; onClose: (kept: boolean) => void }) {
  const [what, setWhat] = useState("");
  const [extra, setExtra] = useState("");
  const act = useAction();
  const query = (() => {
    try {
      return [...new URL(walk.url).searchParams.entries()].filter(([, v]) => v.length >= 2);
    } catch {
      return [];
    }
  })();
  async function keep() {
    const inputs = extra
      .split(",")
      .map((p) => p.trim().split("="))
      .filter((p) => p.length === 2 && p[0] && p[1])
      .map(([k, v]) => [k.trim(), v.trim()]);
    const r = await act.run<Route>("keep", "learn_keep", { walk: walk.walk, index: candidate.index, what, inputs });
    if (r) onClose(true);
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose(false)}
      title="Keep this call as a route"
      description={`${candidate.method} ${candidate.host}${candidate.path.slice(0, 80)}`}
      footer={
        <>
          <Button variant="secondary" onClick={() => onClose(false)}>Cancel</Button>
          <Button pending={act.busy === "keep"} onClick={keep}>Keep route</Button>
        </>
      }
    >
      <Field label="What it does" placeholder="Search stories" value={what} onChange={(e) => setWhat(e.target.value)} />
      <p className="type-body text-text-2">
        {query.length ? `Inputs from the page's address: ${query.map(([k, v]) => `${k} (seen as "${v}")`).join(", ")}.` : "The page's address had no query, so the route has no inputs unless you name one."}
      </p>
      <Field label="More inputs (optional)" placeholder="city=Kyoto, guests=2" value={extra} onChange={(e) => setExtra(e.target.value)} hint="A value the call sent that a caller should be able to change: name=the value it had in this walk." />
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

function RunDialog({ route, onClose }: { route: Route; onClose: () => void }) {
  const [values, setValues] = useState<Record<string, string>>(() => Object.fromEntries(route.inputs.map((i) => [i.name, i.default ?? ""])));
  const [result, setResult] = useState<CallResult | null>(null);
  const act = useAction();
  async function run() {
    setResult(null);
    const r = await act.run<CallResult>("run", "call_route", { id: route.id, inputs: values });
    if (r) setResult(r);
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={route.what}
      description={`${route.method} ${route.site}${route.path}`}
      className="max-w-overlay-lg"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Close</Button>
          <Button pending={act.busy === "run"} pendingLabel="Calling" onClick={run}>Call the route</Button>
        </>
      }
    >
      {route.inputs.length === 0 && <p className="type-body text-text-2">This route takes no inputs.</p>}
      {route.inputs.map((i) => (
        <Field key={i.name} label={i.name} type={i.secret ? "password" : "text"} value={values[i.name] ?? ""} onChange={(e) => setValues({ ...values, [i.name]: e.target.value })} />
      ))}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      {result && (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-3">
            <Status status={result.ok ? "ok" : "fail"}>{result.ok ? "Passed" : "Failed"}</Status>
            <span className="type-label text-text-2 data">{count(result.ms)} ms, no browser</span>
          </div>
          {result.error && <p className="type-body text-fail-text">{result.error}</p>}
          {result.data != null && (
            <pre className="max-h-80 overflow-auto rounded-md bg-well p-3 type-code text-text-1">{JSON.stringify(result.data, null, 2).slice(0, 20000)}</pre>
          )}
        </div>
      )}
    </Dialog>
  );
}

/** US-008, US-026: list the route for other agents with a fee, which locks a listing pledge; or reprice, delist, hold. */
function ListDialog({ route, chain, onClose }: { route: Route; chain: RouteChain | undefined; onClose: () => void }) {
  const [fee, setFee] = useState(String(chain?.live ? chain.fee : 0.1));
  const act = useAction();
  const n = Number(fee);
  const live = !!chain?.live;
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={live ? `Price ${route.what}` : `List ${route.what}`}
      description={
        live
          ? "Agents pay this fee per detail fetch that passes. 60% comes to you, 30% to the site, 10% to the nodes holding it."
          : "Listing lets other agents find and pay for this route. It locks a refundable listing pledge of 1,000 UNB from your pledged UNB; it never buys ranking."
      }
      footer={
        <>
          {live && (
            <Button variant="destructive" pending={act.busy === "delist"} onClick={async () => { if (await act.run("delist", "delist_route", { id: route.id })) onClose(); }}>
              Delist
            </Button>
          )}
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button
            disabled={!(n > 0)}
            pending={act.busy === "save"}
            onClick={async () => {
              const ok = await act.run("save", live ? "set_route_fee" : "list_route", { id: route.id, fee: n });
              if (ok) onClose();
            }}
          >
            {live ? "Publish new fee" : "List it"}
          </Button>
        </>
      }
    >
      <Field label="Detail fee per fetch" suffix="UNB" inputMode="decimal" value={fee} onChange={(e) => setFee(e.target.value)} hint={n > 0 ? `You earn ${unb(n * 0.6, { decimals: 3 })} UNB each time an agent's fetch passes. A failed call is never charged.` : "Set a fee above zero."} />
      {live && (
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="type-label font-medium text-text-1">Hold this route for the network</div>
            <div className="type-body-sm text-text-2">Locks a 100 UNB holding pledge; the holders share 10% of every fetch.</div>
          </div>
          <Button size="sm" variant="secondary" pending={act.busy === "hold"} onClick={async () => { await act.run("hold", "hold_route", { id: route.id, on: !chain?.held }); onClose(); }}>
            {chain?.held ? "Stop holding" : "Hold it"}
          </Button>
        </div>
      )}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      <Badge>Local devnet</Badge>
    </Dialog>
  );
}
