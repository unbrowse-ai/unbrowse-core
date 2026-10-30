import { useMemo, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { Activity } from "../core";
import { useLive } from "../node";
import { Tabs } from "../parts/Tabs";
import { clock, count, date, short, unb } from "../lib/money";

type View = "all" | "calls" | "money" | "node";
const views: Record<View, (k: string) => boolean> = {
  all: () => true,
  // "approval" lines are from before the node paid route fees by itself; they stay readable in the log.
  calls: (k) => k === "call" || k === "approval",
  money: (k) => ["deposit", "withdraw", "pledge", "claim", "list"].includes(k),
  node: (k) => ["learn", "key", "vault"].includes(k),
};

const kindWord: Record<string, string> = {
  call: "Route call",
  approval: "Approval",
  deposit: "Deposit",
  withdraw: "Withdrawal",
  pledge: "Pledge",
  claim: "Claim",
  list: "Listing",
  learn: "Learning",
  key: "Agent key",
  vault: "Vault",
};

const resultStatus = (r: string) => (r === "failed" || r === "declined" ? "fail" : r === "passed" || r === "done" ? "ok" : "idle");

function toCsv(rows: Activity[]) {
  const q = (v: unknown) => `"${String(v ?? "").replaceAll('"', '""')}"`;
  const head = ["time", "who", "site", "what", "kind", "result", "ms", "unb", "tx", "note"];
  const body = rows.map((r) => [new Date(r.at * 1000).toISOString(), r.who, r.site, r.what, r.kind, r.result, r.ms ?? "", r.unb ?? "", r.tx ?? "", r.note ?? ""].map(q).join(","));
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
            <PageHeaderDescription>Everything this node did: route calls with how they went, what moved on the chain with its transaction, what it learned. A call that failed is never charged.</PageHeaderDescription>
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
              <TableHead className="text-end">UNB</TableHead>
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
                      {r.tx && <span className="font-mono"> {short(r.tx)}</span>}
                    </div>
                    {r.note && <div className="type-body-sm text-text-2">{r.note}</div>}
                  </TableCell>
                  <TableCell className="type-label text-text-2 align-top">{kindWord[r.kind] ?? r.kind}</TableCell>
                  <TableCell className="text-end data align-top">{r.unb == null ? <span className="text-text-3">None</span> : unb(r.unb, { sign: true })}</TableCell>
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
