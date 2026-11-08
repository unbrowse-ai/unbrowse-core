import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { CallResult, Route, RouteChain, ShareRoute, ShareStatus, Wallet as WalletData } from "../core";
import { useAction, useLive, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { ago, count, pct, usd, usd3 } from "../lib/money";
import { mayDelete } from "../lib/routes";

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
  const waiting = sharing.data?.routes.filter((r) => r.why === "preview").length ?? 0;
  const deletable = (r: Route) => mayDelete(r.listing, chainOf(r.id)?.live ?? false, onChain.data !== null && onChain.error === null);

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">My routes</PageHeaderTitle>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      {waiting > 0 && (
        <div className="flex flex-wrap items-center gap-3">
          <p className="min-w-0 flex-1 type-body text-text-2">
            {waiting === 1 ? "1 route will be shared" : `${count(waiting)} routes will be shared`} within a day. Keep any of them off below, or share them now.
          </p>
          <Button
            size="sm"
            variant="secondary"
            pending={act.busy === "share_approve"}
            onClick={async () => {
              await act.run("share_approve", "share_approve");
              sharing.reload();
            }}
          >
            Share them now
          </Button>
        </div>
      )}

      <Table title="Routes" count={count(list.length)} status={routes.error ? "fail" : undefined}>
        <TableHeader>
          <TableRow>
            <TableHead className="w-[34%]">Route</TableHead>
            <TableHead className="text-end">Calls</TableHead>
            <TableHead className="text-end">Passed</TableHead>
            <TableHead className="text-end">Last call</TableHead>
            <TableHead className="text-end">Fee</TableHead>
            <TableHead>State</TableHead>
            <TableHead className="text-end"><span className="sr-only">Actions</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {routes.error ? (
            <TableRow><TableCell colSpan={7} className="type-body text-fail-text">{routes.error}</TableCell></TableRow>
          ) : list.length === 0 ? (
            <TableRow><TableCell colSpan={7} className="type-body text-text-2">No routes yet. Connect an agent on Agent access.</TableCell></TableRow>
          ) : (
            list.map((r) => {
              const c = chainOf(r.id);
              const broken = r.stats.calls > 0 && r.stats.last_error != null;
              const share = shareOf(r.id);
              return (
                <TableRow key={r.id} status={broken ? "fail" : undefined}>
                  <TableCell>
                    <div className="type-label text-text-1">
                      {r.what} <span className="text-text-2">on {r.site}</span>
                    </div>
                    <div className="max-w-full truncate type-code-sm text-text-3">
                      {r.method} {r.path}
                    </div>
                    {r.inputs.length > 0 && <div className="type-label-sm text-text-3">Inputs: {r.inputs.map((i) => i.name).join(", ")}</div>}
                  </TableCell>
                  <TableCell className="text-end data">{count(r.stats.calls)}</TableCell>
                  <TableCell className="text-end data">{r.stats.calls ? pct(r.stats.passed / r.stats.calls, 0) : null}</TableCell>
                  <TableCell className="text-end data">
                    {r.stats.last_ms != null ? (
                      <>
                        <div>{count(r.stats.last_ms)} ms</div>
                        <div className="type-label-sm text-text-3">{ago(r.stats.last_at)}</div>
                      </>
                    ) : null}
                  </TableCell>
                  <TableCell className="text-end data">{c?.live ? usd(c.fee) : null}</TableCell>
                  <TableCell>
                    <State route={r} chain={c} share={share} broken={broken} />
                  </TableCell>
                  <TableCell className="text-end">
                    <div className="flex justify-end gap-1.5">
                      <Button size="xs" variant="secondary" aria-label={`Try ${r.what}`} onClick={() => setRunning(r)}>Try it</Button>
                      <Button size="xs" variant="secondary" aria-label={`${c?.live ? "Listing" : "List"} ${r.what}`} onClick={() => setListing(r)} disabled={!node.chain.data?.up}>{c?.live ? "Listing" : "List"}</Button>
                      {share && canShare(share) && (
                        <ShareToggle
                          route={r}
                          shared={isShared(share)}
                          busy={act.busy === `share-${r.id}`}
                          onToggle={async (on) => { await act.run(`share-${r.id}`, "share_route", { id: r.id, on }); sharing.reload(); onChain.reload(); }}
                        />
                      )}
                      <Button size="xs" variant="ghost" aria-label={`Delete ${r.what}`} onClick={() => setRemoving(r)}>Delete</Button>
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
        description={removing && !deletable(removing) ? "Listed, or its listing can't be read right now. Delist it first, or try again once payments are up." : undefined}
        footer={
          <>
            <Button variant="secondary" onClick={() => setRemoving(null)}>Keep it</Button>
            <Button
              variant="destructive"
              disabled={!!removing && !deletable(removing)}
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

/**
 * One word for where a route stands: a failing last call first, then its listing on the chain, then whether it is
 * shared or waits to be. A note follows only when the owner can act on it.
 */
function State({ route: r, chain: c, share, broken }: { route: Route; chain: RouteChain | undefined; share: ShareRoute | undefined; broken: boolean }) {
  if (broken) return <Status status="fail">Last call failed</Status>;
  if (c?.live) return <Status status="ok">{c.held ? "Listed, held here" : "Listed"}</Status>;
  if (c?.listed) return <Status status="idle">Delisted</Status>;
  if (!share) return <Status status="idle">Yours only</Status>;
  const [status, word, note] = shareWords(share);
  return (
    <div className="flex flex-col items-start gap-0.5">
      <Status status={status}>{word}</Status>
      {note && <span className="max-w-56 type-label-sm text-text-3">{note}</span>}
    </div>
  );
}

// A listed route stays listed whatever is said of it here (R2.16): the only way off is its signed delist, under Listing,
// so no button here promises one.
const canShare = (r: ShareRoute) => r.why !== "not_shareable" && r.why !== "excluded" && r.why !== "local" && r.why !== "listed";
const isShared = (r: ShareRoute) => r.share !== false && !["off", "opted_out", "not_shareable", "excluded"].includes(r.why);

function ShareToggle({ route, shared, busy, onToggle }: { route: Route; shared: boolean; busy: boolean; onToggle: (on: boolean) => void }) {
  return (
    <Button size="xs" variant="ghost" pending={busy} aria-label={`${shared ? "Keep off the network:" : "Share"} ${route.what}`} onClick={() => onToggle(!shared)}>
      {shared ? "Keep off" : "Share"}
    </Button>
  );
}

function shareWords(r: ShareRoute): ["ok" | "idle" | "warn" | "running" | "waiting", string, string | null] {
  switch (r.why) {
    case "listed":
      return ["ok", "Shared", null];
    case "unsigned":
      return ["waiting", "Waiting for your wallet", "Sign it under Money: until your wallet signs it, nobody else can find it"];
    case "unspread":
      return ["waiting", "Waiting to spread", r.poster ? "Waiting for the reserve's next root" : "Needs a few cents for network fees to post its root"];
    case "local":
      return ["idle", "On this Mac", null];
    case "preview":
      return ["waiting", "Will be shared", null];
    case "queued":
      return ["running", "Listing next", null];
    case "below_threshold":
    case "not_run_yet":
      return ["idle", "Not shared yet", null];
    case "cap_reached":
      return ["waiting", "Shared tomorrow", null];
    case "blocked":
      return ["warn", "Waiting", r.reason.kind === "no_gas" ? "Add funds on Money" : r.reason.kind === "network_off" ? "Off the peer network" : r.reason.kind === "locked" ? "Key not unlocked" : "Payments not open"];
    case "failed":
      return ["warn", "Waiting", r.error];
    case "off":
      return ["idle", "Sharing off", null];
    case "opted_out":
      return ["idle", "Kept off", null];
    case "excluded":
      return ["idle", "Excluded", null];
    case "not_shareable":
      return ["idle", "Can't be shared", r.reason];
  }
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
      {route.inputs.map((i) => (
        <Field key={i.name} label={i.name} type={i.secret ? "password" : "text"} value={values[i.name] ?? ""} onChange={(e) => setValues({ ...values, [i.name]: e.target.value })} />
      ))}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      {result && (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-3">
            <Status status={result.ok ? "ok" : "fail"}>{result.ok ? "Passed" : "Failed"}</Status>
            <span className="type-label text-text-2 data">{count(result.ms)} ms</span>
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
      description={live ? undefined : "Nothing up front: your security hold fills from your earnings."}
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
          <span className="type-label font-medium text-text-1 data">{fee > 0 ? `${usd3(fee)} a fetch${auto ? ", following demand" : ""}` : "$0.010 a fetch to start"}</span>
          {fee > 0 && <span className="type-body-sm text-text-2 data">You earn {usd3(fee * 0.55)} a passed fetch</span>}
        </div>
        <Button size="sm" variant="secondary" onClick={() => { onClose(); window.location.hash = "money"; }}>Change on Money</Button>
      </div>
      {live && (
        <div className="flex items-center justify-between gap-4">
          <div className="type-label font-medium text-text-1">Hold this route for the network</div>
          <Button size="sm" variant="secondary" pending={act.busy === "hold"} onClick={async () => { if ((await act.run("hold", "hold_route", { id: route.id, on: !chain?.held })) !== undefined) onClose(); }}>
            {chain?.held ? "Stop holding" : "Hold it"}
          </Button>
        </div>
      )}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}
