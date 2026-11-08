import { useMemo, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { useLive } from "../node";
import { Tabs } from "../parts/Tabs";
import { clock, count, date, shortHex } from "../lib/format";
import { download } from "../lib/download";
import { amountText, resultStatus, resultWord, toCsv } from "../lib/activity";

type View = "all" | "calls" | "money" | "node";
const views: Record<View, (k: string) => boolean> = {
  all: () => true,
  // "approval" lines are from before the node paid route fees by itself; they stay readable in the log.
  calls: (k) => k === "call" || k === "approval",
  // "bond" and "pledge" lines are from before stake on routes; they stay readable in the log, as stake lines.
  money: (k) => ["deposit", "withdraw", "stake", "bond", "pledge", "claim", "list", "body", "network"].includes(k),
  node: (k) => ["learn", "key", "vault", "wallet", "hands", "leak"].includes(k),
};

const kindWord: Record<string, string> = {
  call: "Route call",
  approval: "Approval",
  deposit: "Balance",
  withdraw: "Withdrawal",
  stake: "Stake",
  bond: "Stake",
  pledge: "Stake",
  claim: "Usage collected",
  network: "Network route",
  body: "Served a body",
  hands: "Your hands",
  wallet: "Account",
  list: "Listing",
  learn: "Learning",
  key: "Agent key",
  vault: "Vault",
  leak: "Leak check",
};

export function ActivityLog() {
  const log = useLive("activity", { limit: 500 });
  const [view, setView] = useState<View>("all");
  const all = log.data ?? [];
  const rows = useMemo(() => all.filter((a) => views[view](a.kind)), [all, view]);
  const n = (v: View) => all.filter((a) => views[v](a.kind)).length;

  const exportCsv = () => download(`unbrowse-activity-${view}.csv`, toCsv(rows), "text/csv");

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Activity</PageHeaderTitle>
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
                      {r.tx && <span className="font-mono" title={`Reference ${r.tx}`}> Ref. {shortHex(r.tx)}</span>}
                    </div>
                    {r.note && <div className="type-body-sm text-text-2">{r.note}</div>}
                  </TableCell>
                  <TableCell className="type-label text-text-2 align-top">{kindWord[r.kind] ?? r.kind}</TableCell>
                  <TableCell className="text-end data align-top">{amountText(r)}</TableCell>
                  <TableCell className="align-top"><Status status={resultStatus(r.result)}>{resultWord(r.result)}</Status></TableCell>
                  <TableCell className="text-end data align-top">{r.ms != null ? `${count(r.ms)} ms` : null}</TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>
    </>
  );
}
