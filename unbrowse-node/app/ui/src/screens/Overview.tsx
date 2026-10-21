import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Chart } from "@/components/quartz/ui/chart";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemMeta, ItemStatus, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelAction, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Stat, StatDescription, StatUnit, StatValue } from "@/components/quartz/ui/stat";
import { Progress } from "@/components/quartz/ui/progress";
import { Switch } from "@/components/quartz/ui/switch";
import type { StatusValue } from "@/components/quartz/ui/status";
import type { AreaId } from "../App";
import { useNode } from "../node";
import { Mark } from "../parts/Uni";
import { ago, count, unb, usdEst } from "../lib/money";
import { daily, earnedToday, earnedTodayTotal, entries, held, P_HOLD, stateWord } from "../sample";

/** Bodies and key shares this node keeps for the routes it holds (sample, like the holdings). */
const STORAGE = { used: 1.2, cap: 4 };

export function Overview({ go }: { go: (a: AreaId) => void }) {
  const node = useNode();
  const [services, setServices] = useState({ map: true, hold: true, signedIn: true });
  const broken = entries.filter((e) => e.state === "broken");
  const fetches = entries.reduce((s, e) => s + e.fetches24h, 0);

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">{node.info.name}</PageHeaderTitle>
            <PageHeaderDescription>
              {node.paused
                ? "Paused: not mapping, holding or serving. Your agents still call routes through it."
                : `Earned ${unb(earnedTodayTotal)} UNB so far today. ${broken.length} entry broke after its site changed; callers fell back to the next-best entry.`}
            </PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button variant="secondary" onClick={() => node.setPaused(!node.paused)}>
              {node.paused ? "Resume node" : "Pause node"}
            </Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <div className="grid gap-4 lg:grid-cols-3">
        <Panel className="lg:col-span-2">
          <PanelHeader>
            <PanelTitle>Earned today</PanelTitle>
            <PanelMeta>Sample</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-4 p-4">
            <div className="grid gap-4 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)] sm:items-end">
              <Stat size="lg" kind="run">
                <StatValue>
                  {unb(earnedTodayTotal)}
                  <StatUnit>UNB</StatUnit>
                </StatValue>
                <StatDescription>{usdEst(earnedTodayTotal)}, an estimate at the pilot's assumed price</StatDescription>
              </Stat>
              <dl className="grid grid-cols-3 gap-4">
                {([["Entries", earnedToday.entries], ["Skills", earnedToday.skills], ["Holding", earnedToday.holding]] as const).map(([k, v]) => (
                  <div key={k} className="flex flex-col gap-1">
                    <dt className="type-label text-text-2">{k}</dt>
                    <dd className="type-heading-sm text-text-1 data">{unb(v)}</dd>
                  </div>
                ))}
              </dl>
            </div>
            <Chart
              type="bar"
              frame="none"
              label="UNB earned per day since the first entry went live; the last bar is today so far"
              data={daily}
              xKey="day"
              config={{ earned: { label: "Earned (UNB)", kind: "run" } }}
              height={150}
            />
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>What this node does</PanelTitle>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Toggle
                label="Map while browsing"
                hint={`${count(node.sites.data?.length ?? 0)} sites walked so far`}
                checked={services.map && !node.paused}
                disabled={node.paused}
                onChange={(v) => setServices({ ...services, map: v })}
              />
              <Toggle
                label="Hold routes"
                hint={`${held.length} routes, ${unb(held.length * P_HOLD, { decimals: 0 })} UNB pledged`}
                checked={services.hold && !node.paused}
                disabled={node.paused}
                onChange={(v) => setServices({ ...services, hold: v })}
              />
              <Toggle
                label="Run my agents' signed-in calls"
                hint={`${count(node.sessions.data?.length ?? 0)} live session${node.sessions.data?.length === 1 ? "" : "s"} on this node`}
                checked={services.signedIn}
                onChange={(v) => setServices({ ...services, signedIn: v })}
              />
              <Toggle label="Relay for others" hint="Needs a public address; this node is behind a home router" checked={false} disabled />
              <Item>
                <ItemContent className="gap-2">
                  <ItemTitle>Storage for held routes</ItemTitle>
                  <Progress mode="meter" value={STORAGE.used} max={STORAGE.cap} aria-label="Storage used by held routes" />
                  <ItemDescription className="data">{STORAGE.used.toFixed(1)} of {STORAGE.cap} GB used</ItemDescription>
                </ItemContent>
              </Item>
            </ItemGroup>
          </PanelBody>
        </Panel>

        <Learned />

        <Panel>
          <PanelHeader>
            <PanelTitle>Needs a look</PanelTitle>
            <PanelMeta>3</PanelMeta>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Item>
                <ItemContent>
                  <ItemTitle>Shopping assistant wants to pay $148.00</ItemTitle>
                  <ItemDescription>ticketing.sistic.com.sg, over the key's $25 threshold</ItemDescription>
                </ItemContent>
                <ItemActions>
                  <Button size="sm" variant="secondary" onClick={() => go("access")}>Review</Button>
                </ItemActions>
              </Item>
              {broken.map((e) => (
                <Item key={e.id}>
                  <ItemContent>
                    <ItemTitle>{e.site} is broken</ItemTitle>
                    <ItemDescription>{e.what}: pass rate fell to {Math.round(e.pass7d * 100)}% this week. Nothing to do; it relearns on your next visit.</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Button size="sm" variant="secondary" onClick={() => go("routes")}>View entry</Button>
                  </ItemActions>
                </Item>
              ))}
              <Item>
                <ItemContent>
                  <ItemTitle>Page summary on en.wikipedia.org costs more to hold than it earns</ItemTitle>
                  <ItemDescription>96 fetches served today at 0.01 UNB</ItemDescription>
                </ItemContent>
                <ItemActions>
                  <Button size="sm" variant="secondary" onClick={() => go("routes")}>Review</Button>
                </ItemActions>
              </Item>
            </ItemGroup>
          </PanelBody>
        </Panel>
      </div>

      <p className="type-body-sm text-text-2">
        {count(fetches)} paid detail fetches passed on your entries in the last 24 hours.
      </p>
    </>
  );
}

/**
 * The sites this node's browser really walked, newest first, each with what became of it: an entry with its state,
 * or nothing yet. A published route carries the chalk U, the mark Uni leaves beside a door it found.
 */
function Learned() {
  const node = useNode();
  const sites = node.sites.data ?? [];
  const rows = sites.slice(0, 6).map((s) => {
    const e = entries.find((x) => x.site === s.host);
    const h = held.find((x) => x.site === s.host);
    let word = "Walked, no route yet";
    let status: StatusValue = "idle";
    if (e) ({ word, status } = stateWord[e.state]);
    else if (h) [word, status] = ["Held for others", "idle"];
    return { site: s, e, h, word: e && e.state !== "broken" ? `Published, ${word.toLowerCase()}` : word, status };
  });

  return (
    <Panel className="lg:col-span-2">
      <PanelHeader>
        <PanelTitle>Learned while you browsed</PanelTitle>
        <PanelMeta>{node.live ? "This machine" : "Demo snapshot"}</PanelMeta>
        <PanelAction>
          <Button variant="ghost" onClick={node.refresh}>Refresh</Button>
        </PanelAction>
      </PanelHeader>
      <PanelBody>
        {node.sites.error ? (
          <p className="p-4 type-body text-fail-text">Couldn't read the node's profiles: {node.sites.error}</p>
        ) : rows.length === 0 ? (
          <p className="p-4 type-body text-text-2">No sites walked yet. Browse with an agent and each site it visits shows here.</p>
        ) : (
          <ItemGroup>
            {rows.map(({ site, e, h, word, status }) => (
              <Item key={site.host}>
                <ItemMedia className="w-6">{e && e.state !== "broken" && <Mark className="w-5 opacity-90" />}</ItemMedia>
                <ItemContent>
                  <ItemTitle>{site.host}</ItemTitle>
                  <ItemDescription className="truncate font-mono">
                    {e ? `${e.method} ${e.path}` : h ? h.what : "Pages only so far"}
                  </ItemDescription>
                </ItemContent>
                <ItemMeta className="hidden sm:block">{ago(site.walked)}</ItemMeta>
                <ItemStatus status={status}>{word}</ItemStatus>
              </Item>
            ))}
          </ItemGroup>
        )}
      </PanelBody>
    </Panel>
  );
}

function Toggle({ label, hint, checked, onChange, disabled }: { label: string; hint?: string; checked: boolean; onChange?: (v: boolean) => void; disabled?: boolean }) {
  return (
    <Item>
      <ItemContent>
        <ItemTitle>{label}</ItemTitle>
        {hint && <ItemDescription>{hint}</ItemDescription>}
      </ItemContent>
      <ItemActions>
        <Switch aria-label={label} checked={checked} onCheckedChange={onChange} disabled={disabled} />
      </ItemActions>
    </Item>
  );
}
