import { useState, type ReactNode } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import { Switch } from "@/components/quartz/ui/switch";
import { useNode } from "../node";
import { Field } from "../parts/Input";
import { unb, usdEst } from "../lib/money";
import { wallet } from "../sample";

/** Two columns per section: what it is on the left, its controls on the right. Every control saves itself. */
export function Settings() {
  const node = useNode();
  const [mode, setMode] = useState("full");
  const [storage, setStorage] = useState("4");
  const [excluded, setExcluded] = useState(["mail.google.com", "www.dbs.com.sg"]);
  const [autoBuy, setAutoBuy] = useState(wallet.autoBuy);
  const [level, setLevel] = useState(String(wallet.autoBuyLevel));
  const [model, setModel] = useState("hosted");
  const [telemetry, setTelemetry] = useState(false);

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Settings</PageHeaderTitle>
            <PageHeaderDescription>Changes apply as you make them. These are kept in this window until the core runs the node's services.</PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <div className="flex flex-col">
        <Section title="This node" description={`${node.info.name}, version ${node.info.version}. Light mode searches, pays and learns, but stores and serves nothing.`}>
          <SegmentedControl aria-label="Node mode" value={mode} onValueChange={setMode}>
            <SegmentedControlItem value="full">Full node</SegmentedControlItem>
            <SegmentedControlItem value="light">Light mode</SegmentedControlItem>
          </SegmentedControl>
          <Field label="Storage for held routes" suffix="GB" inputMode="decimal" value={storage} onChange={(e) => setStorage(e.target.value)} disabled={mode === "light"} hint={mode === "light" ? "Light mode holds nothing." : "Encrypted bodies and key shares; the node announces only what fits."} />
        </Section>

        <Section title="Mapping" description="Sites your node never learns from, whoever is browsing. Pages there are still visited; nothing is published.">
          <ItemGroup className="frame rounded-xl">
            {excluded.map((h) => (
              <Item key={h}>
                <ItemContent>
                  <ItemTitle>{h}</ItemTitle>
                </ItemContent>
                <ItemActions>
                  <Button size="xs" variant="ghost" onClick={() => setExcluded(excluded.filter((x) => x !== h))}>Remove {h}</Button>
                </ItemActions>
              </Item>
            ))}
          </ItemGroup>
          <AddSite onAdd={(h) => setExcluded([...excluded, h])} />
        </Section>

        <Section title="Auto-buy" description="The node buys UNB through the pool from your dollar balance, earned UNB first. Every purchase shows in Activity.">
          <ToggleRow label="Keep the deposit topped up" hint="Also funds pledges and write fees" checked={autoBuy} onChange={setAutoBuy} />
          <Field label="Top up when the deposit falls below" suffix="UNB" inputMode="decimal" value={level} onChange={(e) => setLevel(e.target.value)} disabled={!autoBuy} hint={`${usdEst(Number(level) || 0)}, estimated. Currently ${unb(wallet.deposit)} UNB.`} />
        </Section>

        <Section title="Decisions" description="Which model answers the node's small questions: which entry to pick, whether a page is real content or a block page.">
          <SegmentedControl aria-label="Decision model" value={model} onValueChange={setModel}>
            <SegmentedControlItem value="local">On this Mac</SegmentedControlItem>
            <SegmentedControlItem value="hosted">Hosted</SegmentedControlItem>
          </SegmentedControl>
          <p className="type-body-sm text-text-2">{model === "local" ? "No local model is installed. Install Clef Flash to answer on the device." : "Answers by rule first; the rest go to the hosted endpoint, one request per page state."}</p>
        </Section>

        <Section title="Telemetry" description="Off by default. Never includes request or response content, credentials, or who stands behind an agent key." last>
          <ToggleRow label="Send crash reports and timing" checked={telemetry} onChange={setTelemetry} />
        </Section>
      </div>
    </>
  );
}

function Section({ title, description, children, last }: { title: string; description: string; children: ReactNode; last?: boolean }) {
  return (
    <section className={`grid gap-4 py-8 md:grid-cols-[minmax(0,2fr)_minmax(0,3fr)] md:gap-8 ${last ? "" : "border-b border-hair"}`}>
      <div className="flex flex-col gap-1">
        <h2 className="type-heading-xs text-text-1">{title}</h2>
        <p className="type-body text-text-2">{description}</p>
      </div>
      <div className="flex flex-col gap-4 rounded-xl bg-well p-4">{children}</div>
    </section>
  );
}

function ToggleRow({ label, hint, checked, onChange }: { label: string; hint?: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="flex items-start justify-between gap-4">
      <div className="flex flex-col gap-0.5">
        <span className="type-label font-medium text-text-1">{label}</span>
        {hint && <span className="type-body-sm text-text-2">{hint}</span>}
      </div>
      <Switch aria-label={label} checked={checked} onCheckedChange={onChange} />
    </div>
  );
}

function AddSite({ onAdd }: { onAdd: (host: string) => void }) {
  const [v, setV] = useState("");
  const host = v.trim().toLowerCase().replace(/^https?:\/\//, "").split("/")[0];
  return (
    <form className="flex items-end gap-2" onSubmit={(e) => { e.preventDefault(); if (host) { onAdd(host); setV(""); } }}>
      <Field className="min-w-0 flex-1" label="Exclude a site" placeholder="www.ocbc.com" value={v} onChange={(e) => setV(e.target.value)} />
      <Button type="submit" variant="secondary" disabled={!host}>Exclude</Button>
    </form>
  );
}
