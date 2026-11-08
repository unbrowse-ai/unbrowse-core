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
  PageHeaderContent,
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
import { Stat, StatDescription, StatValue } from "@/components/quartz/ui/stat";
import { Switch } from "@/components/quartz/ui/switch";
import type { AreaId } from "../App";
import type { Activity, Agent, AgentSpend, Route, Site, Wallet } from "../core";
import { useLive, useNode, useSaveSettings } from "../node";
import { Fail } from "../parts/Fail";
import { AgentsEye } from "../parts/AgentsEye";
import { City } from "../parts/City";
import { Mark } from "../parts/Uni";
import { ago, count, usd } from "../lib/money";
import { isDevnet, payments } from "../lib/payments";

export function Overview({ go }: { go: (a: AreaId) => void }) {
  const node = useNode();
  const saving = useSaveSettings();
  const routes = useLive("routes");
  const sites = useLive("sites");
  const activity = useLive("activity", { limit: 300 });
  const wallet = useLive("wallet", undefined, 15000);
  const spend = useLive("agents_spend", undefined, 15000);
  const agents = useLive("agents_list");
  const s = node.settings.data;
  const failing = (routes.data ?? []).filter(
    (r) => r.stats.calls > 0 && r.stats.last_error,
  );
  const nearCap = (spend.data ?? []).filter(
    (x) => x.cap > 0 && x.spent / x.cap >= 0.8,
  );
  const needs = failing.length + nearCap.length + (node.chain.data?.error ? 1 : 0);
  const w = wallet.data;
  // Serving shares and what the stake collected from route pools: a lister's entries are paid nothing themselves.
  const earned = (w?.earned.holding ?? 0) + (w?.earned.pool ?? 0);
  const days = (w?.earned.by_day ?? []).map(([day, v]) => ({
    day: new Date(day * 86400 * 1000).toLocaleDateString("en-GB", {
      day: "numeric",
      month: "short",
    }),
    earned: Math.round(v * 1000) / 1000,
  }));

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">
              {node.info.name}
            </PageHeaderTitle>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      {needs > 0 && (
        <Panel>
          <PanelHeader>
            <PanelTitle>Needs a look</PanelTitle>
            <PanelMeta>{needs}</PanelMeta>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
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
                      aria-label={`Open ${r.what} in My routes`}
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
                    <ItemTitle>An agent is near its daily limit</ItemTitle>
                    <ItemDescription>
                      {usd(x.spent)} of {usd(x.cap)} today
                    </ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Button
                      size="sm"
                      variant="secondary"
                      aria-label="Open Money"
                      onClick={() => go("money")}
                    >
                      Open
                    </Button>
                  </ItemActions>
                </Item>
              ))}
              {node.chain.data?.error && (
                <Item>
                  <ItemContent>
                    <ItemTitle>
                      {isDevnet(node.chain.data) ? "The local chain didn't start" : payments(node.chain.data) === "not_open" ? "Payments aren't open on this network yet" : "Payments offline"}
                    </ItemTitle>
                    <ItemDescription>{node.chain.data.error}</ItemDescription>
                  </ItemContent>
                </Item>
              )}
            </ItemGroup>
          </PanelBody>
        </Panel>
      )}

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
            </PanelHeader>
            <PanelBody className="gap-4 p-4">
              <Stat size="lg" kind="run">
                <StatValue>{usd(earned)}</StatValue>
                <StatDescription>From serving and from stake on routes</StatDescription>
              </Stat>
              {days.length ? (
                <Chart
                  type="bar"
                  frame="none"
                  label="Dollars your stake collected per day"
                  data={days}
                  xKey="day"
                  config={{ earned: { label: "Collected ($)", kind: "run" } }}
                  height={140}
                />
              ) : (
                <p className="type-body text-text-2">
                  Nothing earned yet. You earn by serving routes, and from stake on the routes your agents use (Settings).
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
                hint={`127.0.0.1:${node.info.api_port}`}
                checked={!(s?.paused ?? false)}
                onChange={(v) => s && saving.save({ paused: !v })}
              />
              <Toggle
                label="Map while browsing"
                checked={s?.map_while_browsing ?? true}
                onChange={(v) => s && saving.save({ map_while_browsing: v })}
              />
            </ItemGroup>
            <div className="px-4 empty:hidden"><Fail error={saving.error} /></div>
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
              <p className="p-4 type-body text-text-2">No sites walked yet.</p>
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
                        {rs.length > 0 && (
                          <ItemDescription className="truncate">
                            {rs.map((r) => r.what).join(", ")}
                          </ItemDescription>
                        )}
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

      </div>
    </>
  );
}

function Toggle({
  label,
  hint,
  checked,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (v: boolean) => void;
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
        />
      </ItemActions>
    </Item>
  );
}
