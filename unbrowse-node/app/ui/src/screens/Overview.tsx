import { Button } from "@/components/quartz/ui/button";
import { Chart } from "@/components/quartz/ui/chart";
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemMedia,
  ItemMeta,
  ItemStatus,
  ItemTitle,
} from "@/components/quartz/ui/item";
import {
  PageHeader,
  PageHeaderActions,
  PageHeaderContent,
  PageHeaderDescription,
  PageHeaderRow,
  PageHeaderTitle,
} from "@/components/quartz/ui/page-header";
import {
  Panel,
  PanelAction,
  PanelBody,
  PanelHeader,
  PanelMeta,
  PanelTitle,
} from "@/components/quartz/ui/panel";
import {
  Stat,
  StatDescription,
  StatUnit,
  StatValue,
} from "@/components/quartz/ui/stat";
import { Switch } from "@/components/quartz/ui/switch";
import type { AreaId } from "../App";
import type { Activity, Agent, AgentSpend, Route, Site, Wallet } from "../core";
import { useLive, useNode } from "../node";
import { AgentsEye } from "../parts/AgentsEye";
import { City } from "../parts/City";
import { Mark } from "../parts/Uni";
import { ago, count, unb, usd } from "../lib/money";

export function Overview({ go }: { go: (a: AreaId) => void }) {
  const node = useNode();
  const routes = useLive<Route[]>("routes");
  const sites = useLive<Site[]>("sites");
  const activity = useLive<Activity[]>("activity", { limit: 300 });
  const wallet = useLive<Wallet>("wallet", undefined, 15000);
  const spend = useLive<AgentSpend[]>("agents_spend", undefined, 15000);
  const agents = useLive<Agent[]>("agents_list");
  const s = node.settings.data;
  const dayStart = new Date().setHours(0, 0, 0, 0) / 1000;
  const today = (activity.data ?? []).filter(
    (a) => a.kind === "call" && a.at >= dayStart,
  );
  const passed = today.filter((a) => a.result === "passed").length;
  const failing = (routes.data ?? []).filter(
    (r) => r.stats.calls > 0 && r.stats.last_error,
  );
  const nearCap = (spend.data ?? []).filter(
    (x) => x.cap > 0 && x.spent / x.cap >= 0.8,
  );
  const w = wallet.data;
  const earned = (w?.earned.entries ?? 0) + (w?.earned.holding ?? 0);
  const days = (w?.earned.by_day ?? []).map(([day, v]) => ({
    day: new Date(day * 86400 * 1000).toLocaleDateString("en-GB", {
      day: "numeric",
      month: "short",
    }),
    earned: Math.round(v * 1000) / 1000,
  }));
  const waiting = node.approvals.data ?? [];

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">
              {node.info.name}
            </PageHeaderTitle>
            <PageHeaderDescription>
              {s?.paused
                ? "Paused: agents' calls are refused until you resume."
                : `${count(routes.data?.length ?? 0)} routes learned. ${count(today.length)} calls today, ${count(passed)} passed. Agents reach this node at 127.0.0.1:${node.info.api_port}.`}
            </PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button
              variant="secondary"
              disabled={!s}
              onClick={() =>
                s && node.saveSettings({ ...s, paused: !s.paused })
              }
            >
              {s?.paused ? "Resume node" : "Pause node"}
            </Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <div className="grid gap-4 lg:grid-cols-3">
        <div className="flex min-w-0 flex-col gap-4 lg:col-span-2">
          <City
            sites={sites.data ?? []}
            routes={routes.data ?? []}
            agents={agents.data ?? []}
            activity={activity.data ?? []}
          />

          <Panel>
            <PanelHeader>
              <PanelTitle>Earned</PanelTitle>
              <PanelMeta>
                {node.chain.data?.up
                  ? "From the chain's claims"
                  : "Waiting for the chain"}
              </PanelMeta>
            </PanelHeader>
            <PanelBody className="gap-4 p-4">
              <div className="grid gap-4 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)] sm:items-end">
                <Stat size="lg" kind="run">
                  <StatValue>
                    {unb(earned, { decimals: 3 })}
                    <StatUnit>UNB</StatUnit>
                  </StatValue>
                  <StatDescription>
                    {count(w?.earned.lines ?? 0)} paid fetches claimed, all time
                  </StatDescription>
                </Stat>
                <dl className="grid grid-cols-2 gap-4">
                  {(
                    [
                      ["As contributor", w?.earned.entries ?? 0],
                      ["As holder", w?.earned.holding ?? 0],
                    ] as const
                  ).map(([k, v]) => (
                    <div key={k} className="flex flex-col gap-1">
                      <dt className="type-label text-text-2">{k}</dt>
                      <dd className="type-heading-sm text-text-1 data">
                        {unb(v, { decimals: 3 })}
                      </dd>
                    </div>
                  ))}
                </dl>
              </div>
              {days.length ? (
                <Chart
                  type="bar"
                  frame="none"
                  label="UNB earned per day"
                  data={days}
                  xKey="day"
                  config={{ earned: { label: "Earned (UNB)", kind: "run" } }}
                  height={140}
                />
              ) : (
                <p className="type-body text-text-2">
                  Nothing earned yet. Routes your agents learn can be listed on
                  My routes; each passed fetch another agent pays for earns you
                  60% of the fee.
                </p>
              )}
            </PanelBody>
          </Panel>
        </div>
        <AgentsEye onOpenRoutes={() => go("routes")} />

        <Panel>
          <PanelHeader>
            <PanelTitle>What this node does</PanelTitle>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Toggle
                label="Serve agents"
                hint={`Local API on port ${node.info.api_port}`}
                checked={!(s?.paused ?? false)}
                onChange={(v) => s && node.saveSettings({ ...s, paused: !v })}
              />
              <Toggle
                label="Map while browsing"
                hint={`${count(sites.data?.length ?? 0)} sites walked so far`}
                checked={s?.map_while_browsing ?? true}
                onChange={(v) =>
                  s && node.saveSettings({ ...s, map_while_browsing: v })
                }
              />
              <Item>
                <ItemContent>
                  <ItemTitle>Claim earnings</ItemTitle>
                  <ItemDescription>
                    Every minute, from agents' signed receipts
                  </ItemDescription>
                </ItemContent>
                <ItemMeta>{node.chain.data?.up ? "On" : "Waiting"}</ItemMeta>
              </Item>
              <Toggle
                label="Relay for others"
                hint="Comes with the peer network; this node serves only agents on this machine"
                checked={false}
                disabled
              />
            </ItemGroup>
          </PanelBody>
        </Panel>

        <Panel className="lg:col-span-2">
          <PanelHeader>
            <PanelTitle>Learned while you browsed</PanelTitle>
            <PanelMeta>{count(sites.data?.length ?? 0)} sites</PanelMeta>
            <PanelAction>
              <Button variant="ghost" onClick={() => go("routes")}>
                All routes
              </Button>
            </PanelAction>
          </PanelHeader>
          <PanelBody>
            {(sites.data ?? []).length === 0 ? (
              <p className="p-4 type-body text-text-2">
                No sites walked yet. When your agents ask the node to learn a
                page, its browser walks it and the site shows here.
              </p>
            ) : (
              <ItemGroup>
                {(sites.data ?? []).slice(0, 6).map((site) => {
                  const rs = (routes.data ?? []).filter(
                    (r) => r.site === site.host || r.root.includes(site.host),
                  );
                  const listed = rs.some((r) => r.listing?.live);
                  return (
                    <Item key={site.host}>
                      <ItemMedia className="w-6">
                        {listed && <Mark className="w-5" />}
                      </ItemMedia>
                      <ItemContent>
                        <ItemTitle>{site.host}</ItemTitle>
                        <ItemDescription className="truncate">
                          {rs.length
                            ? rs.map((r) => r.what).join(", ")
                            : "Pages only so far"}
                        </ItemDescription>
                      </ItemContent>
                      <ItemMeta className="hidden sm:block">
                        {ago(site.walked)}
                      </ItemMeta>
                      <ItemStatus status={rs.length ? "ok" : "idle"}>
                        {listed
                          ? "Listed"
                          : rs.length
                            ? `${rs.length} route${rs.length === 1 ? "" : "s"}`
                            : "No route yet"}
                      </ItemStatus>
                    </Item>
                  );
                })}
              </ItemGroup>
            )}
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>Needs a look</PanelTitle>
            <PanelMeta>
              {waiting.length +
                failing.length +
                nearCap.length +
                (node.chain.data?.error ? 1 : 0)}
            </PanelMeta>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              {waiting.map((p) => (
                <Item key={p.id}>
                  <ItemContent>
                    <ItemTitle>
                      {p.agent} wants to pay{" "}
                      {p.amount_usd != null
                        ? usd(p.amount_usd)
                        : "an unknown amount"}
                    </ItemTitle>
                    <ItemDescription>{p.site}</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Button size="sm" onClick={() => go("access")}>
                      Review
                    </Button>
                  </ItemActions>
                </Item>
              ))}
              {failing.map((r) => (
                <Item key={r.id}>
                  <ItemContent>
                    <ItemTitle>{r.what} failed its last call</ItemTitle>
                    <ItemDescription className="line-clamp-2">
                      {r.stats.last_error}
                    </ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => go("routes")}
                    >
                      Open
                    </Button>
                  </ItemActions>
                </Item>
              ))}
              {nearCap.map((x) => (
                <Item key={x.index}>
                  <ItemContent>
                    <ItemTitle>An agent key is near its cap</ItemTitle>
                    <ItemDescription>
                      {unb(x.spent)} of {unb(x.cap)} UNB this epoch
                    </ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => go("wallet")}
                    >
                      Open
                    </Button>
                  </ItemActions>
                </Item>
              ))}
              {node.chain.data?.error && (
                <Item>
                  <ItemContent>
                    <ItemTitle>The local chain didn't start</ItemTitle>
                    <ItemDescription>{node.chain.data.error}</ItemDescription>
                  </ItemContent>
                </Item>
              )}
              {waiting.length + failing.length + nearCap.length === 0 &&
                !node.chain.data?.error && (
                  <p className="p-4 type-body text-text-2">
                    Nothing needs you right now.
                  </p>
                )}
            </ItemGroup>
          </PanelBody>
        </Panel>
      </div>
    </>
  );
}

function Toggle({
  label,
  hint,
  checked,
  onChange,
  disabled,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange?: (v: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <Item>
      <ItemContent>
        <ItemTitle>{label}</ItemTitle>
        {hint && <ItemDescription>{hint}</ItemDescription>}
      </ItemContent>
      <ItemActions>
        <Switch
          aria-label={label}
          checked={checked}
          onCheckedChange={onChange}
          disabled={disabled}
        />
      </ItemActions>
    </Item>
  );
}
