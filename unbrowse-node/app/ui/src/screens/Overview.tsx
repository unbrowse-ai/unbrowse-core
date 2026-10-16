import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Chart } from "@/components/quartz/ui/chart";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMeta, ItemStatus, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelTitle } from "@/components/quartz/ui/panel";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import { Stat, StatDelta, StatDescription, StatGroup, StatLabel, StatUnit, StatValue } from "@/components/quartz/ui/stat";
import { Switch } from "@/components/quartz/ui/switch";
import { earnings, learned } from "../sample";

const usd = (n: number) => `$${n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;

export function Overview() {
  const [range, setRange] = useState("30d");
  const [toggles, setToggles] = useState({ map: true, serve: true, signedIn: true });

  return (
    <>
      <PageHeader>
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle>Overview</PageHeaderTitle>
          </PageHeaderContent>
          <PageHeaderActions>
            <SegmentedControl aria-label="Time range" value={range} onValueChange={setRange}>
              <SegmentedControlItem value="24h">24h</SegmentedControlItem>
              <SegmentedControlItem value="30d">30d</SegmentedControlItem>
              <SegmentedControlItem value="all">All</SegmentedControlItem>
            </SegmentedControl>
            <Button variant="secondary">Pause node</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <div className="grid gap-4 lg:grid-cols-3">
        <Panel className="lg:col-span-2">
          <PanelHeader>
            <PanelTitle>Earned, last 30 days</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-4 p-4">
            <Stat size="xl">
              <StatValue>
                {usd(4812.4)}
                <StatUnit>USDC</StatUnit>
              </StatValue>
              <StatDelta from={4072} to={4812.4} format={usd} period="last 30 days" />
              <StatDescription>$1,203 paid and $3,609 still vesting</StatDescription>
            </Stat>
            <Chart
              type="line"
              frame="plain"
              title="Daily earnings"
              label="Daily earnings in USDC"
              data={earnings}
              xKey="day"
              config={{ earned: { label: "Earned (USDC)", kind: "agent" } }}
              area
              height={160}
            />
          </PanelBody>
        </Panel>

        <StatGroup className="lg:flex-col">
          <Stat>
            <StatLabel>Calls served, 24h</StatLabel>
            <StatValue>8,412</StatValue>
            <StatDescription>Across 31 routes</StatDescription>
          </Stat>
          <Stat status="warn">
            <StatLabel>Best on their route</StatLabel>
            <StatValue>
              19<StatUnit>of 41</StatUnit>
            </StatValue>
            <StatDescription>3 losing ground and 1 broken</StatDescription>
          </Stat>
          <Stat>
            <StatLabel>Bodies served to others</StatLabel>
            <StatValue>
              2.1<StatUnit>GB</StatUnit>
            </StatValue>
            <StatDescription>Encrypted end to end</StatDescription>
          </Stat>
        </StatGroup>

        <Panel className="lg:col-span-2">
          <PanelHeader>
            <PanelTitle>Learned while you browsed</PanelTitle>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              {learned.map((r) => (
                <Item key={r.path}>
                  <ItemContent>
                    <ItemTitle>{r.site}</ItemTitle>
                    <ItemDescription>{r.what}</ItemDescription>
                  </ItemContent>
                  <ItemMeta className="font-mono">
                    {r.method} {r.path}
                  </ItemMeta>
                  <ItemStatus status={r.status}>{r.word}</ItemStatus>
                </Item>
              ))}
            </ItemGroup>
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>This node</PanelTitle>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Toggle label="Map while browsing" checked={toggles.map} onChange={(v) => setToggles({ ...toggles, map: v })} />
              <Toggle label="Serve encrypted bodies" hint="4 GB cap" checked={toggles.serve} onChange={(v) => setToggles({ ...toggles, serve: v })} />
              <Toggle label="Run my agents' signed-in calls" checked={toggles.signedIn} onChange={(v) => setToggles({ ...toggles, signedIn: v })} />
              <Toggle label="Verify routes" hint="Stake $96 of the $250 minimum" checked={false} disabled />
            </ItemGroup>
          </PanelBody>
        </Panel>
      </div>
    </>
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
