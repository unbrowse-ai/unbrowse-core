import { useState, type ReactNode } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Status } from "@/components/quartz/ui/status";
import { Switch } from "@/components/quartz/ui/switch";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import type { Browsers, OwnerLink, Settings as SettingsData, ShareMode, UpdateStatus, Wallet as WalletData } from "../core";
import { amount, short, usd } from "../lib/money";
import { KEEPING_CODES_COSTS, cardCodesCommand } from "../lib/settings";
import { useAction, useLive, useNode } from "../node";
import { Field } from "../parts/Input";
import { Advanced } from "../parts/Advanced";
import { KeyBackup, RecoveryPhrase } from "./Money";

/** Two columns per section: what it is on the left, its controls on the right. Every control saves itself. */
export function Settings() {
  const node = useNode();
  const s = node.settings.data;
  const [error, setError] = useState<string | null>(null);
  const update = useUpdates();
  if (!s) return <p className="type-body text-text-2">{node.settings.error ?? "Loading settings…"}</p>;

  async function save(patch: Partial<SettingsData>) {
    setError(null);
    try {
      await node.saveSettings(patch);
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
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>
      {error && <p className="type-body text-fail-text">{error}</p>}

      <div className="flex flex-col">
        <Section title="This node">
          <ToggleRow label="Paused" checked={s.paused} onChange={(v) => save({ paused: v })} />
          <ToggleRow label="Map while browsing" checked={s.map_while_browsing} onChange={(v) => save({ map_while_browsing: v })} />
          <ToggleRow label="Join the peer network" hint="From the next start. While it's off, claims, staking and witness duties on the chain go on" checked={s.peer_network ?? true} onChange={(v) => save({ peer_network: v })} />
          <ToggleRow label="Reach private networks" checked={s.private_network ?? false} onChange={(v) => save({ private_network: v })} />
          <ToggleRow label="Keep copies of others' routes" hint={`Up to ${s.storage_gb} GB`} checked={s.hold_routes} onChange={(v) => save({ hold_routes: v })} />
          <ToggleRow label="Keep up to date" hint={updates(update, s.auto_update ?? true)} checked={s.auto_update ?? true} onChange={(v) => save({ auto_update: v })} />
          <ToggleRow label="Answer bounties for me" hint="Your agent judges; the node reports, and asks you before it releases or declines" checked={s.bounty_auto ?? false} onChange={(v) => save({ bounty_auto: v })} />
          <Field label="Agent API port" inputMode="numeric" defaultValue={String(s.api_port)} onBlur={(e) => { const p = Number(e.target.value); if (p > 1023 && p < 65536 && p !== s.api_port) save({ api_port: p }); }} hint="From the next start" />
        </Section>

        <ShareSection settings={s} save={save} />

        <Section title="Paying for routes">
          <Field
            label="Most the node pays to fetch one route"
            suffix="$"
            inputMode="decimal"
            defaultValue={String(s.max_fetch_usdc ?? 0.05)}
            onBlur={(e) => {
              const v = e.target.value.trim();
              const n = Number(v);
              if (v === "" || !Number.isFinite(n) || n < 0) return setError("The most the node pays to fetch one route is a sum of dollars, zero or more.");
              if (n !== (s.max_fetch_usdc ?? 0.05)) save({ max_fetch_usdc: n });
            }}
            hint="0: free and your own routes only"
          />
        </Section>
        <CardCodesSection on={s.keep_card_codes ?? false} reload={node.settings.reload} />

        <AccountSection />

        <SecuritySection />

        <BrowserSection />

        <Section title="Excluded sites" last>
          {s.excluded.length > 0 && (
            <ItemGroup className="frame rounded-xl">
              {s.excluded.map((h) => (
                <Item key={h}>
                  <ItemContent><ItemTitle>{h}</ItemTitle></ItemContent>
                  <ItemActions>
                    <Button size="xs" variant="ghost" aria-label={`Remove ${h}`} onClick={() => save({ excluded: s.excluded.filter((x) => x !== h) })}>Remove</Button>
                  </ItemActions>
                </Item>
              ))}
            </ItemGroup>
          )}
          <AddSite onAdd={(h) => save({ excluded: [...s.excluded, h] })} />
        </Section>
      </div>

      <Advanced>
        <EarnSection settings={s} />
        <Section title="The deposit" last>
          <Field
            label="Keep this much in the deposit"
            suffix="USDC"
            inputMode="decimal"
            defaultValue={String(s.deposit_floor_usdc ?? 0.5)}
            onBlur={(e) => {
              const n = Number(e.target.value.trim());
              if (!Number.isFinite(n) || n < 0) return setError("The deposit to keep is a sum of USDC, zero or more.");
              if (n !== (s.deposit_floor_usdc ?? 0.5)) save({ deposit_floor_usdc: n });
            }}
            hint="0 never moves it"
          />
        </Section>
      </Advanced>
    </>
  );
}

function useUpdates() {
  return useLive<UpdateStatus>("update_status", undefined, 60000).data;
}

/** Where updates stand, in a line: what the node runs, what it's waiting to run, and what the network takes. */
function updates(u: UpdateStatus | null, on: boolean): string | undefined {
  if (!u) return undefined;
  if (u.outdated) return `Version ${u.running} is older than the network takes (${u.min_version ?? ""}): the node stays off it until it updates.`;
  if (!on) return `Off: the node stays at version ${u.running}.`;
  if (!u.enabled) return `Version ${u.running} was built from source, so it doesn't update itself.`;
  if (u.ready) return `Version ${u.ready} is ready: the node restarts into it once no call is running.`;
  if (u.halted) return `Running ${u.running}. Unbrowse has paused new releases: ${u.halted}`;
  if (u.checking) return "Checking for a newer release…";
  if (u.error) return `The last check failed: ${u.error}`;
  const channel = u.channel ? ` on ${u.channel}` : "";
  if (u.latest && u.latest !== u.running) return `Running ${u.running}; ${u.latest} is the latest${channel}.`;
  return `Up to date: version ${u.running}${channel}.`;
}

/** Share routes I learn: which routes the node lists on the network by itself, how many a day, and delisting them all. */
function ShareSection({ settings: s, save }: { settings: SettingsData; save: (patch: Partial<SettingsData>) => Promise<void> }) {
  const act = useAction();
  const mode: ShareMode = s.share_routes ?? "used";
  const perDay = s.list_per_day ?? (mode === "all" ? 20 : mode === "used" ? 5 : 0);
  return (
    <Section title="Share routes I learn">
      <div className="flex flex-col gap-2">
        <SegmentedControl aria-label="Share routes I learn" value={mode} onValueChange={(v) => save({ share_routes: v as ShareMode, share_notice_seen: true })}>
          <SegmentedControlItem value="used">Routes in use</SegmentedControlItem>
          <SegmentedControlItem value="all">Every route</SegmentedControlItem>
          <SegmentedControlItem value="off">Off</SegmentedControlItem>
        </SegmentedControl>
        {mode === "off" && <span className="type-body-sm text-text-2">Listed routes stay listed until you delist them.</span>}
      </div>
      {mode !== "off" && (
        <Field
          label="Most routes listed in a day"
          inputMode="numeric"
          defaultValue={String(perDay)}
          key={mode}
          onBlur={(e) => {
            const n = Number(e.target.value.trim());
            if (Number.isInteger(n) && n >= 0 && n !== perDay) save({ list_per_day: n });
          }}
        />
      )}
      <div>
        <Button size="sm" variant="secondary" pending={act.busy === "delist"} onClick={() => act.run("delist", "delist_all")}>Delist every route</Button>
      </div>
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Section>
  );
}

/** The one earning switch (spec §74, §75.3, §76.1 item 3): "Earn from routes I use" turns on verifying by use. Sharing
 *  your own routes earns with no switch; this is the step that puts part of the bond at risk, so the risk is said
 *  before it is turned on. The budget starts at 0 and the node never picks one: turning the switch on asks for it, and
 *  nothing is saved until the owner gives a budget above 0 (`earn_from_use`). The node stakes only UNB it holds
 *  unstaked. */
function EarnSection({ settings: s }: { settings: SettingsData }) {
  const node = useNode();
  const w = useLive<WalletData>("wallet", undefined, 30000);
  const act = useAction();
  const budget = s.auto_stake_unb ?? 0;
  const on = budget > 0;
  const [asking, setAsking] = useState(false);
  const [typed, setTyped] = useState("");
  const bond = w.data?.bond ?? 0;
  const n = Number(typed.trim());
  const ok = typed.trim() !== "" && Number.isFinite(n) && n > 0;
  const turnOn = async () => {
    if (!ok) return;
    if (!(await act.run("earn", "earn_from_use", { on: true, budget_unb: n }))) return;
    setAsking(false);
    node.settings.reload();
  };
  return (
    <Section title="Earn from routes I use">
      <ul className="flex list-disc flex-col gap-1 ps-5 type-body-sm text-text-2">
        <li>Your node stakes part of your security hold on the routes your agents pay for, more on the ones they use most. Stake is hold put on a route.</li>
        <li>Every paid use is a check of that exact recipe. A route's verifiers share 30% of what its learner earns, by stake, checked as a side effect of use as frequent and recent users stake on routes that work.</li>
        <li>A route your agents stop using drops out; its stake cools for 30 days before it is free again.</li>
        <li>Your agent may also check routes it doesn't use, spending at most {usd(s.check_budget_usdc ?? 0.1)} a day on checks.</li>
      </ul>
      <Status status="warn">
        You answer for recipes you checked. If one is proven fraud, your stake on that route can be taken, and all its backers together lose at most 10 times the fraudster's own bond. Your account is marked for 90 days, and its pool earnings meanwhile are burned. A broken or slow route never costs stake; only fraud does.
      </Status>
      <ToggleRow
        label="Earn from routes I use"
        hint={on ? `Stakes up to ${amount(budget, { decimals: 0 })} UNB points` : undefined}
        checked={on || asking}
        onChange={(v) => {
          if (v) setAsking(true);
          else {
            setAsking(false);
            void act.run("earn", "earn_from_use", { on: false }).then((r) => r && node.settings.reload());
          }
        }}
      />
      {asking && !on && (
        <div className="flex items-end gap-2">
          <Field
            className="flex-1"
            label="Most of your security hold to stake"
            suffix="UNB points"
            inputMode="numeric"
            autoFocus
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && void turnOn()}
            hint={bond > 0 ? `Your security hold: ${amount(bond, { decimals: 0 })} UNB points` : undefined}
          />
          <Button disabled={!ok} onClick={() => void turnOn()}>Turn on</Button>
        </div>
      )}
      {on && (
        <Field
          label="Most of your security hold to stake"
          suffix="UNB points"
          inputMode="numeric"
          defaultValue={String(budget)}
          key={budget}
          onBlur={(e) => {
            const v = Number(e.target.value.trim());
            if (Number.isFinite(v) && v >= 0 && v !== budget) void act.run("earn", "earn_from_use", { on: v > 0, budget_unb: v > 0 ? v : null }).then((r) => r && node.settings.reload());
          }}
          hint="0 turns it off"
        />
      )}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Section>
  );
}

/** A linked wallet, which is optional: signed in with email or Google in the browser, linked to this node by one
 *  signature. The node needs none: it is on the network with its own wallet (spec §86). */
function AccountSection() {
  const link = useLive<OwnerLink>("link_status");
  const act = useAction();
  const l = link.data;
  const run = async (label: string, cmd: string) => {
    await act.run(label, cmd);
    link.reload();
  };
  return (
    <Section title="Linked wallet">
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span className="type-label font-medium text-text-1">{l?.owner ? "Linked" : l?.waiting ? "Waiting for you in the browser" : "None linked"}</span>
          {l?.owner && <span className="type-code-sm text-text-3">Wallet {short(l.owner)}</span>}
          {(act.error ?? l?.error) && <span className="type-body-sm text-fail-text">{act.error ?? l?.error}</span>}
        </div>
        {l?.owner ? (
          <Button size="sm" variant="secondary" pending={act.busy === "unlink"} onClick={() => run("unlink", "unlink")}>Unlink</Button>
        ) : (
          <Button size="sm" variant="secondary" pending={act.busy === "start"} onClick={() => run("start", "link_start")}>{l?.waiting ? "Open the page again" : "Link a wallet"}</Button>
        )}
      </div>
    </Section>
  );
}

/** Security: the node's backup key, as its recovery phrase (12 seed words, or 24 for an older node) or an encrypted file.
 *  The words show only when asked for; the file only when a passphrase is typed twice. */
/**
 * Keep card security codes (#185): off by default, as card rules ask. Its own command, never a settings save: the node
 * asks the owner in its own dialog before it goes on, and forgets every kept code as it goes off.
 */
function CardCodesSection({ on, reload }: { on: boolean; reload: () => void }) {
  const act = useAction();
  const turn = async (v: boolean) => {
    const { cmd, args } = cardCodesCommand(v);
    await act.run("codes", cmd, args);
    reload();
  };
  return (
    <Section title="Card security codes">
      <ToggleRow
        label="Keep card security codes"
        hint={on ? "On: agents pay with a card's code without you, within your card limits. Off forgets every code." : "Off: you type the code at each checkout."}
        checked={on}
        onChange={turn}
      />
      <p className="type-body-sm text-text-2">{KEEPING_CODES_COSTS}</p>
      {act.error && <p className="type-body-sm text-fail-text">{act.error}</p>}
    </Section>
  );
}

function SecuritySection() {
  const node = useNode();
  return (
    <Section title="Backup key">
      <RecoveryPhrase onRestored={() => node.identity.reload()} />
      <KeyBackup onRestored={() => node.identity.reload()} />
    </Section>
  );
}

/** The browser the node walks and browses in: the Chromium browsers on this Mac, and Chrome for Testing to download. */
function BrowserSection() {
  const b = useLive<Browsers>("browsers");
  const act = useAction();
  const v = b.data;
  const choose = async (path: string | null) => {
    if (await act.run("choose", "choose_browser", { path })) b.reload();
  };
  const download = async () => {
    if (await act.run("download", "download_browser")) b.reload();
  };
  const hasDownload = v?.found.some((f) => f.downloaded) ?? false;
  return (
    <Section title="Browser">
      {!v && <p className="type-body text-text-2">{b.error ?? "Looking for browsers…"}</p>}
      {v && v.using === null && !v.downloading && (
        <Status status="fail">No browser: agents can't browse until you install Chrome or download Chrome for Testing</Status>
      )}
      {v && v.found.length > 0 && (
        <ItemGroup className="frame rounded-xl">
          {v.found.map((f) => (
            <Item key={f.path}>
              <ItemContent>
                <ItemTitle>{f.name}</ItemTitle>
                <ItemDescription className="font-mono break-all">{f.path}</ItemDescription>
              </ItemContent>
              <ItemActions>
                {f.path === v.using ? (
                  <Status status="ok">{v.chosen === f.path ? "In use, your choice" : "In use"}</Status>
                ) : (
                  <Button size="xs" variant="secondary" disabled={act.busy !== null} aria-label={`Use ${f.name} at ${f.path}`} onClick={() => choose(f.path)}>Use {f.name}</Button>
                )}
              </ItemActions>
            </Item>
          ))}
        </ItemGroup>
      )}
      {v && (
        <div className="flex flex-wrap items-center gap-2">
          {v.chosen !== null && <Button size="sm" variant="ghost" disabled={act.busy !== null} onClick={() => choose(null)}>Let the node pick</Button>}
          {v.downloading ? (
            <Status status="running">Downloading Chrome for Testing</Status>
          ) : (
            !hasDownload && <Button size="sm" variant="secondary" disabled={act.busy !== null} onClick={download}>Download Chrome for Testing</Button>
          )}
        </div>
      )}
      {v?.download_error && <Status status="fail">The download failed: {v.download_error}</Status>}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Section>
  );
}

function Section({ title, children, last }: { title: string; children: ReactNode; last?: boolean }) {
  return (
    <section className={`grid gap-4 py-8 md:grid-cols-[minmax(0,2fr)_minmax(0,3fr)] md:gap-8 ${last ? "" : "border-b border-hair"}`}>
      <h2 className="type-heading-xs text-text-1">{title}</h2>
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
