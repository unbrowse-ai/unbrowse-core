import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { AreaId } from "../App";
import type { BoardRow, Wallet } from "../core";
import { useLive } from "../node";
import { count, short, amount } from "../lib/money";

/** US-023: contributors ranked by paid uses that passed, read from the chain's own logs. Stake never appears. */
export function Leaderboard({ go }: { go: (a: AreaId) => void }) {
  const board = useLive<BoardRow[]>("board", undefined, 15000);
  const me = useLive<Wallet>("wallet");
  const rows = board.data ?? [];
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
    </>
  );
}
