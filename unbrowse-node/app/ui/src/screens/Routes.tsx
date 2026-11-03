import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { CallResult, Route, RouteChain, ShareRoute, ShareStatus, Wallet as WalletData } from "../core";
import { useAction, useLive, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { ago, count, pct, usd, usd3 } from "../lib/money";

export function Routes() {
  const routes = useLive<Route[]>("routes");
  const node = useNode();
  const onChain = useLive<RouteChain[]>("routes_on_chain", undefined, 15000);
  const sharing = useLive<ShareStatus>("share_status", undefined, 15000);
  const [running, setRunning] = useState<Route | null>(null);
  const [listing, setListing] = useState<Route | null>(null);
  const [removing, setRemoving] = useState<Route | null>(null);
  const act = useAction();
  const chainOf = (id: string) => onChain.data?.find((c) => c.id === id);
  const shareOf = (id: string) => sharing.data?.routes.find((r) => r.id === id);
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
                ? "No routes yet. Connect an agent: it learns the routes it needs as it works."
                : `${list.length} route${list.length === 1 ? "" : "s"} learned, ${live.length} listed for other agents to pay for.`}
            </PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <HowRoutesArrive />

      <Table title="Routes" count={count(list.length)} status={routes.error ? "fail" : undefined}>
        <TableHeader>
          <TableRow>
            <TableHead className="w-[34%]">Route</TableHead>
            <TableHead className="text-end">Calls</TableHead>
            <TableHead className="text-end">Passed</TableHead>
            <TableHead className="text-end">Last call</TableHead>
            <TableHead className="text-end">Detail fee</TableHead>
            <TableHead>State</TableHead>
            <TableHead>Sharing</TableHead>
            <TableHead className="text-end"><span className="sr-only">Actions</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {routes.error ? (
            <TableRow><TableCell colSpan={8} className="type-body text-fail-text">{routes.error}</TableCell></TableRow>
          ) : list.length === 0 ? (
            <TableRow><TableCell colSpan={8} className="type-body text-text-2">Nothing learned yet.</TableCell></TableRow>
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
                  <TableCell className="text-end data">{c?.live ? usd(c.fee) : <span className="text-text-3">Not listed</span>}</TableCell>
                  <TableCell>
                    {broken ? (
                      <Status status="fail">Last call failed</Status>
                    ) : c?.live ? (
                      <Status status="ok">{c.held ? "Listed, held here" : "Listed"}</Status>
                    ) : c?.listed ? (
                      <Status status="idle">Delisted</Status>
                    ) : (
                      <Status status="idle">Yours only</Status>
                    )}
                  </TableCell>
                  <TableCell>
                    <ShareCell standing={shareOf(r.id)} busy={act.busy === `share-${r.id}`} onToggle={async (on) => { await act.run(`share-${r.id}`, "share_route", { id: r.id, on }); sharing.reload(); onChain.reload(); }} />
                  </TableCell>
                  <TableCell className="text-end">
                    <div className="flex justify-end gap-1.5">
                      <Button size="xs" variant="secondary" onClick={() => setRunning(r)}>Try it</Button>
                      <Button size="xs" variant="secondary" onClick={() => setListing(r)} disabled={!node.chain.data?.up}>{c?.live ? "Listing" : "List"}</Button>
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
        description="The route is removed from this node. If it is listed, delist it first so other nodes stop fetching it."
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

/** Whether the route is shared, and why it waits if it isn't yet; a toggle to share it or keep it off. */
function ShareCell({ standing: r, busy, onToggle }: { standing: ShareRoute | undefined; busy: boolean; onToggle: (on: boolean) => void }) {
  if (!r) return <span className="type-label-sm text-text-3">…</span>;
  const [status, word, note] = shareWords(r);
  const canShare = r.why !== "not_shareable" && r.why !== "excluded" && r.why !== "local";
  const shared = r.why === "listed" || (r.share !== false && !["off", "opted_out", "not_shareable", "excluded"].includes(r.why));
  return (
    <div className="flex flex-col items-start gap-1">
      <Status status={status}>{word}</Status>
      {note && <span className="max-w-56 type-label-sm text-text-3">{note}</span>}
      {canShare && (
        <Button size="xs" variant="ghost" pending={busy} onClick={() => onToggle(!shared)}>
          {shared ? "Keep off the network" : "Share it"}
        </Button>
      )}
    </div>
  );
}

function shareWords(r: ShareRoute): ["ok" | "idle" | "warn" | "running" | "waiting", string, string | null] {
  switch (r.why) {
    case "listed":
      return ["ok", "Shared", null];
    case "local":
      return ["idle", "On this Mac", r.signed_in ? "Learned while this node was off the network, so it stays here" : "Routes stay here while this node is off the network"];
    case "preview":
      return ["waiting", "Will be shared", "Shared from your next listing pass; keep it off the network if it's private"];
    case "queued":
      return ["running", "Listing next", null];
    case "below_threshold":
      return ["idle", "Not yet", `Shared once used on ${r.days_needed} days or ${r.runs_needed} times: ${r.days} day${r.days === 1 ? "" : "s"}, ${r.runs} run${r.runs === 1 ? "" : "s"} so far`];
    case "not_run_yet":
      return ["idle", "Not yet", "Shared once it has run successfully"];
    case "cap_reached":
      return ["waiting", "Waiting", `Today's ${r.per_day} listings are made; it goes tomorrow`];
    case "blocked":
      return ["warn", "Waiting", r.reason.kind === "no_gas" ? "Your node needs a few cents for network fees: add funds on Money" : r.reason.kind === "network_off" ? "The node is off the peer network" : r.reason.kind === "locked" ? "The node's key isn't unlocked yet" : "Payments aren't open on this network yet"];
    case "failed":
      return ["warn", "Waiting", `The last try failed, tried again later: ${r.error}`];
    case "off":
      return ["idle", "Not shared", "Sharing is off in Settings"];
    case "opted_out":
      return ["idle", "Kept off", null];
    case "excluded":
      return ["idle", "Not shared", `${r.host} is excluded`];
    case "not_shareable":
      return ["idle", "Can't be shared", r.reason];
  }
}

/** Routes arrive from agents: an agent asks the node to learn a page with a goal, the node's browser walks it and
 *  keeps the call that answers. The owner sees how to connect an agent, not a form to fill. */
function HowRoutesArrive() {
  const node = useNode();
  const agents = useLive<{ revoked: boolean }[]>("agents_list");
  const live = (agents.data ?? []).filter((a) => !a.revoked).length;
  const port = node.info.api_port;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Your agents learn routes</PanelTitle>
        <PanelMeta>{live ? `${live} agent${live === 1 ? "" : "s"} connected` : "No agent connected yet"}</PanelMeta>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-1">
          An agent says what it wants. When no route does it, the node's browser walks a page that does, keeps the call that answers, and every call after goes straight to the site with no browser.
        </p>
        <pre className="overflow-x-auto rounded-md bg-well p-3 type-code text-text-1">{`unbrowse_do      goal: search Hacker News stories   url: https://hn.algolia.com/?q=rust
unbrowse_do      goal: search Hacker News stories   inputs: { "q": "tauri" }
unbrowse_browse  for a page that needs clicks or typing`}</pre>
        <p className="type-body-sm text-text-2">
          Tools on this node's MCP server at http://127.0.0.1:{port}/mcp, or the same through the unb command and the HTTP API. {live ? "" : "Add an agent on Money to get the setup."}
        </p>
      </PanelBody>
    </Panel>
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

/**
 * US-008, US-026: list the route for other agents at the node's fee, or delist or hold it. The fee is the node's own,
 * one for every route it lists: it is set on Money, under Advanced (`set_pricing`), not per route.
 */
function ListDialog({ route, chain, onClose }: { route: Route; chain: RouteChain | undefined; onClose: () => void }) {
  const wallet = useLive<WalletData>("wallet");
  const act = useAction();
  const live = !!chain?.live;
  const fee = wallet.data?.fee ?? 0;
  const auto = wallet.data?.pricing.auto ?? false;
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={live ? route.what : `List ${route.what}`}
      description={
        live
          ? "Agents pay your node's fee per detail fetch that passes. 55% comes to you, 30% to the site, 5% to the nodes that serve it."
          : "Listing lets other agents find this route, fetch its recipe and pay your node's fee for it. You put nothing in up front: your one security hold fills from your earnings. It never buys ranking."
      }
      footer={
        <>
          {live && (
            <Button variant="destructive" pending={act.busy === "delist"} onClick={async () => { if (await act.run("delist", "delist_route", { id: route.id })) onClose(); }}>
              Delist
            </Button>
          )}
          <Button variant="secondary" onClick={onClose}>{live ? "Close" : "Cancel"}</Button>
          {!live && (
            <Button
              pending={act.busy === "save"}
              onClick={async () => {
                if (await act.run("save", "list_route", { id: route.id })) onClose();
              }}
            >
              List it
            </Button>
          )}
        </>
      }
    >
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span className="type-label font-medium text-text-1 data">{fee > 0 ? `${usd3(fee)} a fetch, your node's fee` : "Your node has no fee yet"}</span>
          <span className="type-body-sm text-text-2">
            {fee > 0
              ? `Every route you list is priced the same${auto ? ", following demand" : ""}. You earn ${usd3(fee * 0.55)} each time an agent's fetch passes; a failed call is never charged.`
              : "Listing sets the suggested starting fee, $0.01; change it on Money, under Advanced, where it prices every route you list."}
          </span>
        </div>
        <Button size="sm" variant="secondary" onClick={() => { onClose(); window.location.hash = "money"; }}>Change on Money</Button>
      </div>
      {live && (
        <div className="flex items-center justify-between gap-4">
          <div>
            <div className="type-label font-medium text-text-1">Hold this route for the network</div>
            <div className="type-body-sm text-text-2">Your node keeps the body and serves it, earning the 5% serving share; your one security hold backs it, and holding locks nothing.</div>
          </div>
          <Button size="sm" variant="secondary" pending={act.busy === "hold"} onClick={async () => { await act.run("hold", "hold_route", { id: route.id, on: !chain?.held }); onClose(); }}>
            {chain?.held ? "Stop holding" : "Hold it"}
          </Button>
        </div>
      )}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}
