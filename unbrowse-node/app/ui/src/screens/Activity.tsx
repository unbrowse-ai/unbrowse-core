import { useMemo, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { Activity } from "../core";
import { useLive } from "../node";
import { Tabs } from "../parts/Tabs";
import { clock, count, date, short, amount, usd } from "../lib/money";

type View = "all" | "calls" | "money" | "node";
const views: Record<View, (k: string) => boolean> = {
  all: () => true,
  // "approval" lines are from before the node paid route fees by itself; they stay readable in the log.
  calls: (k) => k === "call" || k === "approval",
  // "pledge" lines are from before the one entry bond; they stay readable in the log.
  money: (k) => ["deposit", "withdraw", "bond", "pledge", "claim", "list", "body", "network"].includes(k),
  node: (k) => ["learn", "key", "vault", "wallet", "hands"].includes(k),
};

const kindWord: Record<string, string> = {
  call: "Route call",
  approval: "Approval",
  deposit: "Balance",
  withdraw: "Withdrawal",
  bond: "Security hold",
  pledge: "Pledge",
  claim: "Usage collected",
  network: "Network route",
  body: "Served a body",
  hands: "Your hands",
  wallet: "Account",
  list: "Listing",
  learn: "Learning",
  key: "Agent key",
  vault: "Vault",
};

/**
 * The currency of a line's amount. The node calls the field `unb` from before fees were USDC: every amount in it is
 * USDC (fees, deposits, claims), except a bond line's, which is UNB.
 */
export const unitOf = (a: Pick<Activity, "kind">) => (a.kind === "bond" || a.kind === "pledge" ? "UNB" : "USDC");

const resultStatus = (r: string) => (r === "failed" || r === "declined" ? "fail" : r === "passed" || r === "done" ? "ok" : "idle");

function toCsv(rows: Activity[]) {
  const q = (v: unknown) => `"${String(v ?? "").replaceAll('"', '""')}"`;
  const head = ["time", "who", "site", "what", "kind", "result", "ms", "amount", "currency", "reference", "note"];
  const body = rows.map((r) => [new Date(r.at * 1000).toISOString(), r.who, r.site, r.what, r.kind, r.result, r.ms ?? "", r.unb ?? "", r.unb == null ? "" : unitOf(r), r.tx ?? "", r.note ?? ""].map(q).join(","));
  return [head.join(","), ...body].join("\n");
}

export function ActivityLog() {
  const log = useLive<Activity[]>("activity", { limit: 500 });
  const [view, setView] = useState<View>("all");
  const all = log.data ?? [];
  const rows = useMemo(() => all.filter((a) => views[view](a.kind)), [all, view]);
  const n = (v: View) => all.filter((a) => views[v](a.kind)).length;

  function exportCsv() {
    const url = URL.createObjectURL(new Blob([toCsv(rows)], { type: "text/csv" }));
    const a = Object.assign(document.createElement("a"), { href: url, download: `unbrowse-activity-${view}.csv` });
    a.click();
    URL.revokeObjectURL(url);
  }

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Activity</PageHeaderTitle>
            <PageHeaderDescription>Everything this node did: route calls with how they went, money that moved with its reference, what it learned. A call that failed is never charged.</PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button variant="secondary" onClick={exportCsv} disabled={!rows.length}>Export CSV</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <div className="flex flex-col gap-4">
        <Tabs
          label="Activity by kind"
          value={view}
          onValueChange={setView}
          items={[
            { value: "all", label: "All", count: n("all") },
            { value: "calls", label: "Calls", count: n("calls") },
            { value: "money", label: "Money", count: n("money") },
            { value: "node", label: "Node", count: n("node") },
          ]}
        />
        <Table title="Newest first" count={count(rows.length)}>
          <TableHeader>
            <TableRow>
              <TableHead className="text-end">When</TableHead>
              <TableHead className="w-[40%]">What</TableHead>
              <TableHead>Kind</TableHead>
              <TableHead className="text-end">Amount</TableHead>
              <TableHead>Result</TableHead>
              <TableHead className="text-end">Time</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.length === 0 ? (
              <TableRow><TableCell colSpan={6} className="type-body text-text-2">Nothing here yet.</TableCell></TableRow>
            ) : (
              rows.map((r, i) => (
                <TableRow key={`${r.at}-${i}`} status={r.result === "failed" ? "fail" : undefined}>
                  <TableCell className="text-end data align-top">
                    <div>{clock(r.at)}</div>
                    <div className="type-label-sm text-text-3">{date(r.at)}</div>
                  </TableCell>
                  <TableCell>
                    <div className="type-label text-text-1">{r.what}</div>
                    <div className="type-label-sm text-text-3">
                      {r.who} on {r.site}
                      {r.tx && <span className="font-mono" title={`Reference ${r.tx}`}> Ref. {short(r.tx)}</span>}
                    </div>
                    {r.note && <div className="type-body-sm text-text-2">{r.note}</div>}
                  </TableCell>
                  <TableCell className="type-label text-text-2 align-top">{kindWord[r.kind] ?? r.kind}</TableCell>
                  <TableCell className="text-end data align-top">{r.unb == null ? <span className="text-text-3">None</span> : unitOf(r) === "UNB" ? `${amount(r.unb, { sign: true })} UNB points` : `${r.unb < 0 ? "-" : "+"}${usd(Math.abs(r.unb))}`}</TableCell>
                  <TableCell className="align-top"><Status status={resultStatus(r.result)}>{r.result[0].toUpperCase() + r.result.slice(1)}</Status></TableCell>
                  <TableCell className="text-end data align-top">{r.ms != null ? `${count(r.ms)} ms` : <span className="text-text-3">None</span>}</TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>
    </>
  );
}
