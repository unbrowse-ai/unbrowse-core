import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { AreaId } from "../App";
import type { BoardRow, RouteEntries, Wallet } from "../core";
import { useLive } from "../node";
import { count, short, amount } from "../lib/money";

/** US-023: contributors ranked by paid uses that passed, read from the chain's own logs. Stake never appears. */
export function Leaderboard({ go }: { go: (a: AreaId) => void }) {
  const board = useLive<BoardRow[]>("board", undefined, 15000);
  const me = useLive<Wallet>("wallet");
  const rows = board.data ?? [];
  const routes = useLive<RouteEntries[]>("entries", undefined, 15000);
  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Leaderboard</PageHeaderTitle>
            <PageHeaderDescription>Contributors ranked by the paid fetches their routes served, computed from the chain's listing and claim logs, so anyone can recompute it. Earnings are USDC; test USDC on the local chain.</PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <Table title="All time" count={count(rows.length)} status={board.error ? "fail" : undefined}>
        <TableHeader>
          <TableRow>
            <TableHead className="text-end">Rank</TableHead>
            <TableHead className="w-[36%]">Contributor</TableHead>
            <TableHead className="text-end">Entries listed</TableHead>
            <TableHead className="text-end">Paid fetches</TableHead>
            <TableHead className="text-end">Sites</TableHead>
            <TableHead className="text-end">Earned</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {board.error ? (
            <TableRow><TableCell colSpan={6} className="type-body text-fail-text">{board.error}</TableCell></TableRow>
          ) : rows.length === 0 ? (
            <TableRow><TableCell colSpan={6} className="type-body text-text-2">No entries listed on this chain yet. List a route and it appears here once an agent pays for it.</TableCell></TableRow>
          ) : (
            rows.map((r, i) => {
              const you = me.data && r.contributor.toLowerCase() === me.data.address.toLowerCase();
              return (
                <TableRow key={r.contributor} className={you ? "bg-selected" : undefined}>
                  <TableCell className="text-end data">{i + 1}</TableCell>
                  <TableCell>
                    <span className="flex items-center gap-2">
                      <span className="type-code-sm text-text-1">{short(r.contributor)}</span>
                      {you && (
                        <>
                          <Badge kind="run" label="You" />
                          <Button variant="link" onClick={() => go("routes")}>Your routes</Button>
                        </>
                      )}
                    </span>
                  </TableCell>
                  <TableCell className="text-end data">{count(r.entries)}</TableCell>
                  <TableCell className="text-end data">{count(r.lines)}</TableCell>
                  <TableCell className="text-end data">{count(r.sites)}</TableCell>
                  <TableCell className="text-end data">{amount(r.earned, { decimals: 3 })} USDC</TableCell>
                </TableRow>
              );
            })
          )}
        </TableBody>
      </Table>
      <p className="type-body-sm text-text-2">Past amounts only, never a projection. Ranking counts paid fetches that passed; the bond and holding routes never enter it.</p>

      <Entries live={routes} />
    </>
  );
}

/**
 * R3.36: every live entry of every route on the chain, the default first, as the node ranks them from the chain's own
 * record of paid, passed uses. An entry under the evidence floor is tagged unverified; one no node served lately is
 * unavailable and isn't called.
 */
function Entries({ live }: { live: { data: RouteEntries[] | null; error: string | null } }) {
  const routes = live.data ?? [];
  const n = routes.reduce((k, r) => k + r.entries.length, 0);
  return (
    <>
      <Table title="Routes on the network" count={count(n)} status={live.error ? "fail" : undefined}>
        <TableHeader>
          <TableRow>
            <TableHead className="w-[30%]">Route</TableHead>
            <TableHead>Entry</TableHead>
            <TableHead>Contributor</TableHead>
            <TableHead className="text-end">Counted uses</TableHead>
            <TableHead className="text-end">Pass rate</TableHead>
            <TableHead className="text-end">Fee</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {live.error ? (
            <TableRow><TableCell colSpan={6} className="type-body text-fail-text">{live.error}</TableCell></TableRow>
          ) : routes.length === 0 ? (
            <TableRow><TableCell colSpan={6} className="type-body text-text-2">No live entries on this chain yet.</TableCell></TableRow>
          ) : (
            routes.flatMap((r) =>
              r.entries.map((e, i) => (
                <TableRow key={e.id} className={e.yours ? "bg-selected" : undefined}>
                  <TableCell>
                    {i === 0 && (
                      <span className="flex flex-col">
                        <span className="type-body text-text-1">{r.what}</span>
                        <span className="type-body-sm text-text-2">{r.site}</span>
                      </span>
                    )}
                  </TableCell>
                  <TableCell>
                    <span className="flex flex-wrap items-center gap-2">
                      <span className="type-code-sm text-text-1">{short(e.id)}</span>
                      {e.default && <Badge kind="run" label="Default" />}
                      {e.unverified && <Badge variant="outline">Unverified</Badge>}
                      {e.unavailable && <Badge status="warn">Unavailable</Badge>}
                      {e.yours && <Badge kind="run" label="You" />}
                    </span>
                  </TableCell>
                  <TableCell className="type-code-sm text-text-1">{short(e.contributor)}</TableCell>
                  <TableCell className="text-end data">{count(e.counted_uses)}</TableCell>
                  <TableCell className="text-end data">{Math.round(e.pass_rate * 100)}%</TableCell>
                  <TableCell className="text-end data">{amount(e.fee, { decimals: 3 })} USDC</TableCell>
                </TableRow>
              )),
            )
          )}
        </TableBody>
      </Table>
      <p className="type-body-sm text-text-2">
        Each route's default is the entry agents are sent to first: the first to pass 30 counted uses keeps it until another is clearly better. A use counts when it was paid and passed, from a payer with a record that the entry's contributor doesn't fund or hold keys for. Unverified entries still get a small share of picks. Your node computes this from the chain itself; stake never enters it.
      </p>
    </>
  );
}
