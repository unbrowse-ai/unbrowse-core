import { useMemo, useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { Tabs } from "../parts/Tabs";
import { unb, usdEst } from "../lib/money";
import { activity, kindWord, type Activity, type ActivityKind } from "../sample";

type View = "all" | "calls" | "money" | "chain";
const views: Record<View, (k: ActivityKind) => boolean> = {
  all: () => true,
  calls: (k) => k === "detail" || k === "execute" || k === "skill",
  money: (k) => k === "purchase" || k === "claim",
  chain: (k) => k === "write" || k === "pledge",
};

const resultStatus = (r: Activity["result"]) => (r === "failed" ? "fail" : r === "passed" || r === "done" ? "ok" : "idle");

function toCsv(rows: Activity[]) {
  const q = (v: unknown) => `"${String(v ?? "").replaceAll('"', '""')}"`;
  const head = ["time", "agent", "site", "what", "kind", "unb", "usd_estimate", "result", "rating", "note"];
  const body = rows.map((r) => [r.time, r.agent, r.site, r.what, kindWord[r.kind], r.unb ?? "", r.unb == null ? "" : usdEst(r.unb), r.result, r.rating ?? "", r.note ?? ""].map(q).join(","));
  return [head.join(","), ...body].join("\n");
}

export function ActivityLog() {
  const [view, setView] = useState<View>("all");
  const rows = useMemo(() => activity.filter((a) => views[view](a.kind)), [view]);
  const n = (v: View) => activity.filter((a) => views[v](a.kind)).length;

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
            <PageHeaderDescription>Every detail fetch, execute and payment your agents made today, with what it cost and how it went. A call that failed is never charged.</PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button variant="secondary" onClick={exportCsv}>Export CSV</Button>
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
            { value: "money", label: "Buys and claims", count: n("money") },
            { value: "chain", label: "Writes and pledges", count: n("chain") },
          ]}
        />
        <Table title="Today" count={<Badge>Sample</Badge>}>
          <TableHeader>
            <TableRow>
              <TableHead className="text-end">Time</TableHead>
              <TableHead className="w-[38%]">What</TableHead>
              <TableHead>Kind</TableHead>
              <TableHead className="text-end">UNB</TableHead>
              <TableHead>Result</TableHead>
              <TableHead className="text-end">Rating</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((r, i) => (
              <TableRow key={i} status={r.result === "failed" ? "fail" : undefined}>
                <TableCell className="text-end data align-top">{r.time}</TableCell>
                <TableCell>
                  <div className="type-label text-text-1">{r.what}</div>
                  <div className="type-label-sm text-text-3">
                    {r.agent} on {r.site}
                  </div>
                  {r.note && <div className="type-body-sm text-text-2">{r.note}</div>}
                </TableCell>
                <TableCell className="type-label text-text-2 align-top">{kindWord[r.kind]}</TableCell>
                <TableCell className="text-end data align-top">
                  {r.unb == null ? (
                    <span className="text-text-3">Nothing</span>
                  ) : (
                    <>
                      <div>{unb(r.unb, { sign: true })}</div>
                      <div className="type-label-sm text-text-3">{usdEst(r.unb)}</div>
                    </>
                  )}
                </TableCell>
                <TableCell className="align-top">
                  <Status status={resultStatus(r.result)}>{r.result[0].toUpperCase() + r.result.slice(1)}</Status>
                </TableCell>
                <TableCell className="text-end data align-top">{r.rating ?? <span className="text-text-3">None</span>}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
    </>
  );
}
