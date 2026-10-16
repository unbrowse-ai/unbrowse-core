import { useEffect, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemStatus, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelTitle } from "@/components/quartz/ui/panel";
import { Progress } from "@/components/quartz/ui/progress";
import { Stat, StatDescription, StatUnit, StatValue } from "@/components/quartz/ui/stat";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { Truncate } from "@/components/quartz/ui/truncate";
import { getIdentity, type Identity } from "../core";
import { agentKeys } from "../sample";

export function Wallet() {
  const [identity, setIdentity] = useState<Identity | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    getIdentity().then(setIdentity, (e) => setError(String(e)));
  }, []);

  return (
    <>
      <PageHeader>
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle>Wallet</PageHeaderTitle>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button>Add funds</Button>
            <Button variant="secondary">Withdraw</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      {/* Real: the address comes from the Rust core. Everything below it is sample data. */}
      <Panel>
        <PanelHeader>
          <PanelTitle>Your identity</PanelTitle>
        </PanelHeader>
        <PanelBody>
          <ItemGroup>
            <Item>
              <ItemContent>
                <ItemTitle>Wallet address</ItemTitle>
                <ItemDescription>
                  {identity
                    ? identity.created
                      ? "Created on this device just now and saved to your Keychain."
                      : "Loaded from your Keychain. The key never leaves this device."
                    : error
                      ? `Couldn't open your key: ${error}`
                      : "Opening your Keychain"}
                </ItemDescription>
              </ItemContent>
              {identity && (
                <ItemActions>
                  <span className="type-code text-text-1">{identity.address}</span>
                  <CopyButton value={identity.address} aria-label="Copy wallet address" />
                </ItemActions>
              )}
            </Item>
            <Item>
              <ItemContent>
                <ItemTitle>Backup key</ItemTitle>
                <ItemDescription>Without one you can't recover this wallet if this Mac is lost.</ItemDescription>
              </ItemContent>
              <ItemStatus status="warn">Not set</ItemStatus>
            </Item>
          </ItemGroup>
        </PanelBody>
      </Panel>

      <div className="grid gap-4 lg:grid-cols-3">
        <Panel className="lg:col-span-2">
          <PanelHeader>
            <PanelTitle>Available</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-4 p-4">
            <Stat size="xl">
              <StatValue>
                $1,284.50<StatUnit>USDC</StatUnit>
              </StatValue>
              <StatDescription>$3,609.20 vesting, released daily over 90 days. Vesting earnings are your bond.</StatDescription>
            </Stat>
            <Progress value={26} aria-label="Share of earnings paid out" />
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>Staked</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-2 p-4">
            <Stat>
              <StatValue>
                12,000<StatUnit>UNB</StatUnit>
              </StatValue>
              <StatDescription>About $960. Holding earns nothing.</StatDescription>
            </Stat>
            <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-2 type-body-sm">
              <dt className="text-text-2">Verifier stake</dt>
              <dd className="data text-text-1">8,000</dd>
              <dt className="text-text-2">Bonds on 2 write routes</dt>
              <dd className="data text-text-1">2,500</dd>
              <dt className="text-text-2">Call discount, 6% off</dt>
              <dd className="data text-text-1">1,500</dd>
            </dl>
          </PanelBody>
        </Panel>
      </div>

      <Table title="Agent keys" actions={<Button>New key</Button>}>
        <TableHeader>
          <TableRow>
            <TableHead>Agent</TableHead>
            <TableHead>Daily cap</TableHead>
            <TableHead>Spent today</TableHead>
            <TableHead>Asks on phone for</TableHead>
            <TableHead>Expires</TableHead>
            <TableHead>
              <span className="sr-only">Actions</span>
            </TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {agentKeys.map((k) => (
            <TableRow key={k.address}>
              <TableCell>
                <div className="flex flex-col">
                  <span>{k.name}</span>
                  <Truncate position="middle" tail={4} className="w-32 type-code-sm text-text-3">{k.address}</Truncate>
                </div>
              </TableCell>
              <TableCell className="data">{k.cap}</TableCell>
              <TableCell className="data">{k.spent}</TableCell>
              <TableCell>{k.approval}</TableCell>
              <TableCell>{k.expires}</TableCell>
              <TableCell className="text-end">
                <Button variant="destructive" size="sm" aria-label={`Revoke ${k.name}`}>
                  Revoke
                </Button>
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </>
  );
}
