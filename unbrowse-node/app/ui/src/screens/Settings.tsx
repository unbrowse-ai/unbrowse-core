import { useState, type ReactNode } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Item, ItemActions, ItemContent, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Switch } from "@/components/quartz/ui/switch";
import type { Settings as SettingsData } from "../core";
import { useNode } from "../node";
import { Field } from "../parts/Input";

/** Two columns per section: what it is on the left, its controls on the right. Every control saves itself. */
export function Settings() {
  const node = useNode();
  const s = node.settings.data;
  const [error, setError] = useState<string | null>(null);
  if (!s) return <p className="type-body text-text-2">{node.settings.error ?? "Loading settings…"}</p>;

  async function save(patch: Partial<SettingsData>) {
    setError(null);
    try {
      await node.saveSettings({ ...s!, ...patch });
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Settings</PageHeaderTitle>
            <PageHeaderDescription>Changes save as you make them, to ~/.unbrowse/settings.json on this machine.</PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>
      {error && <p className="type-body text-fail-text">{error}</p>}

      <div className="flex flex-col">
        <Section title="This node" description={`${node.info.name}, version ${node.info.version}. Pausing stops agents' calls through the local API until you resume.`}>
          <ToggleRow label="Paused" hint="Agents get a clear refusal while paused" checked={s.paused} onChange={(v) => save({ paused: v })} />
          <ToggleRow label="Map while browsing" hint="Walks the node's browser makes can be kept as routes" checked={s.map_while_browsing} onChange={(v) => save({ map_while_browsing: v })} />
          <ToggleRow label="Reach private networks" hint="Let calls follow a public name to an address inside this network, for an intranet. Off: such a name is refused." checked={s.private_network ?? false} onChange={(v) => save({ private_network: v })} />
          <Field label="Agent API port" inputMode="numeric" defaultValue={String(s.api_port)} onBlur={(e) => { const p = Number(e.target.value); if (p > 1023 && p < 65536 && p !== s.api_port) save({ api_port: p }); }} hint="Takes effect the next time the app starts." />
        </Section>

        <Section title="Mapping" description="Sites your node never learns from: a walk there is refused before the browser opens." last>
          <ItemGroup className="frame rounded-xl">
            {s.excluded.length === 0 && <p className="p-3 type-body text-text-2">No sites excluded.</p>}
            {s.excluded.map((h) => (
              <Item key={h}>
                <ItemContent><ItemTitle>{h}</ItemTitle></ItemContent>
                <ItemActions>
                  <Button size="xs" variant="ghost" onClick={() => save({ excluded: s.excluded.filter((x) => x !== h) })}>Remove {h}</Button>
                </ItemActions>
              </Item>
            ))}
          </ItemGroup>
          <AddSite onAdd={(h) => save({ excluded: [...s.excluded, h] })} />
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
