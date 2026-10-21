import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Stat, StatGroup, StatLabel, StatValue } from "@/components/quartz/ui/stat";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { AreaId } from "../App";
import { useNode } from "../node";
import { count, pct, unb, usdEst } from "../lib/money";
import { board, network } from "../sample";

/** US-023: who learns the routes agents pay for, ranked by paid uses that passed. Stake never appears. */
export function Leaderboard({ go }: { go: (a: AreaId) => void }) {
  const node = useNode();
  const rows = [...board].sort((a, b) => b.month - a.month);
  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Leaderboard</PageHeaderTitle>
            <PageHeaderDescription>
              Contributors ranked by routes agents paid for, in test UNB on the pilot. Every figure comes from on-chain claims, so anyone can recompute it.
            </PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <Table title="This month" count={<Badge>Sample</Badge>}>
        <TableHeader>
          <TableRow>
            <TableHead className="text-end">Rank</TableHead>
            <TableHead className="w-[28%]">Contributor</TableHead>
            <TableHead className="text-end">Routes picked</TableHead>
            <TableHead className="text-end">Pass rate</TableHead>
            <TableHead className="text-end">Sites</TableHead>
            <TableHead className="text-end">Earned this month</TableHead>
            <TableHead className="text-end">All time</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((r, i) => (
            <TableRow key={r.who} className={r.you ? "bg-selected" : undefined}>
              <TableCell className="text-end data">{i + 1}</TableCell>
              <TableCell>
                {r.you ? (
                  <span className="flex items-center gap-2">
                    <span className="type-label text-text-1">{node.info.name}</span>
                    <Badge kind="run" label="You" />
                    <Button variant="link" onClick={() => go("routes")}>Your routes</Button>
                  </span>
                ) : (
                  <span className={r.who.startsWith("0x") ? "type-code-sm text-text-1" : "type-label text-text-1"}>{r.who}</span>
                )}
              </TableCell>
              <TableCell className="text-end data">
                {r.picked} <span className="text-text-3">of {r.routes}</span>
              </TableCell>
              <TableCell className="text-end data">{pct(r.pass)}</TableCell>
              <TableCell className="text-end data">{count(r.sites)}</TableCell>
              <TableCell className="text-end data">
                <div>{unb(r.month)}</div>
                <div className="type-label-sm text-text-3">{usdEst(r.month)}</div>
              </TableCell>
              <TableCell className="text-end data">{unb(r.all)}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      <p className="type-body-sm text-text-2">Past amounts only, never a projection. A display name can be hidden; the on-chain record can't.</p>

      <section className="flex flex-col gap-3">
        <h2 className="type-heading-xs text-text-1">How spread out the network is</h2>
        <StatGroup>
          <Stat>
            <StatLabel>Operators listing routes</StatLabel>
            <StatValue>{network.operatorsListing}</StatValue>
          </Stat>
          <Stat>
            <StatLabel>Operators holding routes</StatLabel>
            <StatValue>{network.operatorsHolding}</StatValue>
          </Stat>
          <Stat>
            <StatLabel>Largest operator's listed share</StatLabel>
            <StatValue>{pct(network.largestListShare, 0)}</StatValue>
          </Stat>
          <Stat>
            <StatLabel>Largest operator's held share</StatLabel>
            <StatValue>{pct(network.largestHoldShare, 0)}</StatValue>
          </Stat>
        </StatGroup>
        <p className="type-body-sm text-text-2">Read from on-chain pledges after {network.epoch} days of the pilot. The contracts set no minimum or maximum; this is published so anyone can watch it spread.</p>
      </section>
    </>
  );
}
