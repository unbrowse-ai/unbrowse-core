import { useMemo, useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import { Status } from "@/components/quartz/ui/status";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { Tabs } from "../parts/Tabs";
import { count, pct, unb, usdEst } from "../lib/money";
import { entries, entryEarned, held, heldEarned, modeWord, P_HOLD, P_LIST, stateWord, type Entry, type EntryState, type PricingMode } from "../sample";

type Filter = "all" | EntryState;

export function Routes() {
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState<Entry | null>(null);

  const rows = useMemo(
    () =>
      entries
        .filter((e) => filter === "all" || e.state === filter)
        .filter((e) => `${e.site} ${e.what} ${e.path}`.toLowerCase().includes(query.trim().toLowerCase())),
    [filter, query],
  );
  const by = (s: EntryState) => entries.filter((e) => e.state === s).length;
  const locked = entries.length * P_LIST;

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">My routes</PageHeaderTitle>
            <PageHeaderDescription>
              {entries.length} entries listed, {unb(locked, { decimals: 0 })} UNB locked in listing pledges ({usdEst(locked)}). A broken entry needs nothing from you: it keeps what it earned.
            </PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <div className="flex flex-col gap-4">
        <Tabs
          label="Entries by state"
          value={filter}
          onValueChange={setFilter}
          items={[
            { value: "all", label: "All", count: entries.length },
            { value: "best", label: "Best", count: by("best") },
            { value: "competing", label: "Competing", count: by("competing") },
            { value: "losing", label: "Losing ground", count: by("losing") },
            { value: "broken", label: "Broken", count: by("broken") },
          ]}
        />
        <div className="flex flex-wrap items-center justify-between gap-3">
          <label className="flex h-(--control) w-full items-center rounded-md bg-page px-3 shadow-[inset_0_0_0_1px_var(--line-control)] focus-within:focus-ring sm:w-80">
            <span className="sr-only">Search entries</span>
            <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search by site, action or path" className="min-w-0 flex-1 bg-transparent type-label text-text-1 outline-none placeholder:text-text-3" />
          </label>
          <span className="type-label text-text-2 data">
            {rows.length} of {entries.length} entries
          </span>
        </div>

        <Table title="Entries" count={<Badge>Sample</Badge>} frameClassName="min-w-0">
          <TableHeader>
            <TableRow>
              <TableHead className="w-[34%]">Entry</TableHead>
              <TableHead className="text-end">Rank</TableHead>
              <TableHead className="text-end">Pass, 7 days</TableHead>
              <TableHead className="text-end">Fetches, 24 h</TableHead>
              <TableHead className="text-end">Detail fee</TableHead>
              <TableHead className="text-end">Earned today</TableHead>
              <TableHead>State</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.length === 0 ? (
              <TableRow>
                <TableCell colSpan={7} className="type-body text-text-2">
                  No entries match <code className="type-code-sm">{query}</code> in this view.
                </TableCell>
              </TableRow>
            ) : (
              rows.map((e) => (
                <TableRow key={e.id} status={e.state === "broken" ? "fail" : undefined}>
                  <TableCell>
                    <button type="button" className="flex min-w-0 flex-col items-start text-start outline-none focus-visible:focus-ring" onClick={() => setOpen(e)}>
                      <span className="type-label text-text-1">
                        {e.what} <span className="text-text-2">on {e.site}</span>
                      </span>
                      <span className="max-w-full truncate type-code-sm text-text-3">
                        {e.method} {e.path}
                      </span>
                    </button>
                  </TableCell>
                  <TableCell className="text-end data">
                    {e.rank} <span className="text-text-3">of {e.of}</span>
                  </TableCell>
                  <TableCell className="text-end data">{pct(e.pass7d)}</TableCell>
                  <TableCell className="text-end data">{count(e.fetches24h)}</TableCell>
                  <TableCell className="text-end data">
                    <div>{unb(e.fee)} UNB</div>
                    <div className="type-label-sm text-text-3">
                      {e.of === 1 ? "only entry" : `market ${unb(e.market[0])} to ${unb(e.market[1])}`}
                    </div>
                  </TableCell>
                  <TableCell className="text-end data">{unb(entryEarned(e))}</TableCell>
                  <TableCell>
                    <Status status={stateWord[e.state].status}>{stateWord[e.state].word}</Status>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>

        <Table title="Held for the network" count={<Badge>Sample</Badge>}>
          <TableHeader>
            <TableRow>
              <TableHead className="w-[40%]">Route</TableHead>
              <TableHead className="text-end">Served, 24 h</TableHead>
              <TableHead className="text-end">Holding pledge</TableHead>
              <TableHead className="text-end">Your part of the 10%</TableHead>
              <TableHead className="text-end">Rating</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {held.map((h) => (
              <TableRow key={h.site + h.what}>
                <TableCell>
                  <span className="type-label text-text-1">{h.what}</span> <span className="type-label text-text-2">on {h.site}</span>
                  {h.underwater && <div className="type-label-sm text-warn-text">Earns less than it costs to hold</div>}
                </TableCell>
                <TableCell className="text-end data">{count(h.served24h)}</TableCell>
                <TableCell className="text-end data">{unb(P_HOLD, { decimals: 0 })} UNB</TableCell>
                <TableCell className="text-end data">{unb(heldEarned(h))} UNB</TableCell>
                <TableCell className="text-end data">{h.rating.toFixed(1)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>

      {open && <Pricing entry={open} onClose={() => setOpen(null)} />}
    </>
  );
}

/** US-008: the contributor sets the fee in UNB, sees the market range and an estimate, and picks a mode. */
function Pricing({ entry, onClose }: { entry: Entry; onClose: () => void }) {
  const [mode, setMode] = useState<PricingMode>(entry.mode);
  const [fee, setFee] = useState(String(entry.fee));
  const [limit, setLimit] = useState("10");
  const n = Number(fee);
  const invalid = !(n > 0);

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={entry.what}
      description={
        <>
          {entry.site}, rank {entry.rank} of {entry.of}, rated {entry.rating.toFixed(1)} from paid receipts.
        </>
      }
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={invalid} onClick={onClose}>Publish new fee</Button>
        </>
      }
    >
      {entry.note && <p className="type-body text-text-1">{entry.note}</p>}
      <p className="type-code-sm text-text-2 break-all">
        {entry.method} {entry.path}
      </p>
      <SegmentedControl aria-label="Pricing mode" value={mode} onValueChange={(v) => setMode(v as PricingMode)}>
        {(["manual", "dollar", "beat"] as const).map((m) => (
          <SegmentedControlItem key={m} value={m}>{modeWord[m]}</SegmentedControlItem>
        ))}
      </SegmentedControl>
      <Field
        label={mode === "dollar" ? "Dollar target per fetch" : mode === "beat" ? "Ceiling per fetch" : "Detail fee per fetch"}
        suffix={mode === "dollar" ? "USD" : "UNB"}
        inputMode="decimal"
        value={fee}
        onChange={(e) => setFee(e.target.value)}
        hint={
          invalid
            ? "Enter a fee above UNB's smallest unit."
            : `${usdEst(n)} per fetch, an estimate. ${entry.of === 1 ? "No other entry serves this route yet." : `Competing working entries charge ${unb(entry.market[0])} to ${unb(entry.market[1])} UNB.`} Automatic modes reprice at most once a day.`
        }
      />
      <Field
        label="Charge more above this payer failure rate"
        suffix="%"
        inputMode="decimal"
        value={limit}
        onChange={(e) => setLimit(e.target.value)}
        hint="Payers whose receipts fail more often than this pay double. The rule is published with the entry."
      />
      <p className="type-body-sm text-text-2">
        The new fee is published with the entry and costs a write fee of about 0.20 UNB. Your listing pledge of {unb(P_LIST, { decimals: 0 })} UNB stays as it is.
      </p>
    </Dialog>
  );
}
