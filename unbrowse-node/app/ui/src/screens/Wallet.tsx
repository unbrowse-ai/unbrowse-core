import { useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Progress } from "@/components/quartz/ui/progress";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import { Stat, StatDescription, StatGroup, StatLabel, StatUnit, StatValue } from "@/components/quartz/ui/stat";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { Truncate } from "@/components/quartz/ui/truncate";
import { useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { count, pct, unb, usd, usdEst } from "../lib/money";
import { agentKeys, ASSUMED_USD_PER_UNB, earnedToday, earnedTodayTotal, entries, held, P_HOLD, P_LIST, pledges, wallet } from "../sample";

export function Wallet() {
  const node = useNode();
  const [funding, setFunding] = useState(false);
  const [newKey, setNewKey] = useState(false);
  const starterDaysLeft = wallet.starter.recallAfterIdleEpochs - wallet.starter.idleEpochs;
  const moreEntries = Math.floor(pledges.free / P_LIST);
  const moreHolds = Math.floor(pledges.free / P_HOLD);
  const address = node.identity.data?.address ?? wallet.wallet;

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Wallet</PageHeaderTitle>
            <PageHeaderDescription>
              Your agents pay from the deposit. Auto-buy keeps it above {unb(wallet.autoBuyLevel, { decimals: 0 })} UNB from your dollar balance, so you never buy UNB by hand.
            </PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button variant="secondary">Cash out</Button>
            <Button onClick={() => setFunding(true)}>Add funds</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <div className="grid gap-4 lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <StatGroup>
          <Stat size="lg" kind="run">
            <StatLabel>Deposit for your agents</StatLabel>
            <StatValue>
              {unb(wallet.deposit)}
              <StatUnit>UNB</StatUnit>
            </StatValue>
            <StatDescription>{usdEst(wallet.deposit)}, estimated</StatDescription>
          </Stat>
        </StatGroup>
        <StatGroup>
          <Stat>
            <StatLabel>Claimed, in your wallet</StatLabel>
            <StatValue>
              {unb(wallet.held)}
              <StatUnit>UNB</StatUnit>
            </StatValue>
            <StatDescription>{usdEst(wallet.held)}, estimated</StatDescription>
          </Stat>
          <Stat>
            <StatLabel>Pending withdrawal</StatLabel>
            <StatValue>{wallet.pendingWithdrawal ? unb(wallet.pendingWithdrawal.amount) : "None"}</StatValue>
            <StatDescription>Completes two days after you ask</StatDescription>
          </Stat>
          <Stat>
            <StatLabel>Trial credits left</StatLabel>
            <StatValue>
              {unb(wallet.trial.left)}
              <StatUnit>of {unb(wallet.trial.granted, { decimals: 0 })}</StatUnit>
            </StatValue>
            <StatDescription>Pay only route holders</StatDescription>
          </Stat>
        </StatGroup>
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Earned today, by role</PanelTitle>
            <PanelMeta>Sample</PanelMeta>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Role label="Entries" detail={`60% of every detail fee on your ${entries.length} entries`} amount={earnedToday.entries} />
              <Role label="Skills" detail="You have no skills listed" amount={earnedToday.skills} />
              <Role label="Holding" detail={`Your part of the holders' 10% on ${held.length} routes`} amount={earnedToday.holding} />
              <Item>
                <ItemContent>
                  <ItemTitle>Total</ItemTitle>
                  <ItemDescription>Claimed for you from the receipts, in batches, before each payer's withdrawal window</ItemDescription>
                </ItemContent>
                <ItemActions className="flex-col items-end gap-0 data">
                  <span className="type-label text-text-1">{unb(earnedTodayTotal)} UNB</span>
                  <span className="type-label-sm text-text-3">{usdEst(earnedTodayTotal)}</span>
                </ItemActions>
              </Item>
            </ItemGroup>
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>Pledges</PanelTitle>
            <PanelMeta>Sample</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            <Progress mode="meter" value={pledges.listing + pledges.holding} max={pledges.capacity} warnAt={0.9} aria-label="Pledged UNB in use" />
            <p className="type-body text-text-1 data">
              {unb(pledges.listing + pledges.holding, { decimals: 0 })} of {unb(pledges.capacity, { decimals: 0 })} UNB in use: room for {moreEntries} more entries or {count(moreHolds)} more held routes.
            </p>
            <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1.5 type-label">
              <dt className="text-text-2">Listing, {entries.length} entries</dt>
              <dd className="text-end text-text-1 data">{unb(pledges.listing, { decimals: 0 })}</dd>
              <dt className="text-text-2">Holding, {held.length} routes</dt>
              <dd className="text-end text-text-1 data">{unb(pledges.holding, { decimals: 0 })}</dd>
              <dt className="text-text-2">Your own pledged UNB</dt>
              <dd className="text-end text-text-1 data">{unb(wallet.pledgedOwn, { decimals: 0 })}</dd>
              <dt className="text-text-2">Lent by the network, recalled if idle</dt>
              <dd className="text-end text-text-1 data">{unb(wallet.starter.amount, { decimals: 0 })}</dd>
            </dl>
            <p className="type-body-sm text-text-2">
              The starter pledge stays the network's: it can't be withdrawn or sold, and it's recalled after {starterDaysLeft} idle days. Pledges let your node list and hold; they never raise what it earns or where it ranks, and calling routes needs none.
            </p>
          </PanelBody>
        </Panel>
      </div>

      <Table
        title="Agent keys"
        count={agentKeys.length}
        actions={<Button size="xs" variant="secondary" onClick={() => setNewKey(true)}>New agent key</Button>}
      >
        <TableHeader>
          <TableRow>
            <TableHead className="w-[30%]">Agent</TableHead>
            <TableHead className="text-end">Spent today</TableHead>
            <TableHead className="text-end">Daily cap</TableHead>
            <TableHead>Asks you above</TableHead>
            <TableHead className="text-end">Expires</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {agentKeys.map((k) => (
            <TableRow key={k.address}>
              <TableCell>
                <div className="type-label text-text-1">{k.name}</div>
                <div className="flex items-center gap-1 type-code-sm text-text-3">
                  <Truncate position="middle" tail={4} className="max-w-36">{k.address}</Truncate>
                  <span className="font-sans">{k.where}</span>
                </div>
              </TableCell>
              <TableCell className="text-end data">
                <div>{unb(k.spentUnb)} UNB</div>
                <div className="type-label-sm text-text-3">{pct(k.spentUnb / k.capUnb, 0)} of cap</div>
              </TableCell>
              <TableCell className="text-end data">
                <div>{unb(k.capUnb, { decimals: 0 })} UNB</div>
                <div className="type-label-sm text-text-3">{usdEst(k.capUnb)}</div>
              </TableCell>
              <TableCell className="type-label text-text-2">{k.approvalUsd ? `${usd(k.approvalUsd)} a payment` : "No payments allowed"}</TableCell>
              <TableCell className="text-end data">{k.expires}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Your record as a payer</PanelTitle>
            <PanelMeta>Sample</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-2 p-4">
            <StatGroup variant="plain">
              <Stat>
                <StatLabel>Failure rate, 30 days</StatLabel>
                <StatValue className="type-heading-sm">{pct(wallet.failure.failed30 / wallet.failure.paid30)}</StatValue>
                <StatDescription>{wallet.failure.failed30} of {count(wallet.failure.paid30)} paid uses</StatDescription>
              </Stat>
              <Stat>
                <StatLabel>All time</StatLabel>
                <StatValue className="type-heading-sm">{pct(wallet.failure.failedAll / wallet.failure.paidAll)}</StatValue>
                <StatDescription>{wallet.failure.failedAll} of {count(wallet.failure.paidAll)} paid uses</StatDescription>
              </Stat>
            </StatGroup>
            <p className="type-body-sm text-text-2">Anyone can compute this from your receipts. Contributors and holders may charge high-failure payers more, or refuse them.</p>
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>Identity and recovery</PanelTitle>
            {!node.live && <PanelMeta>Demo snapshot</PanelMeta>}
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Item>
                <ItemContent>
                  <ItemTitle>Wallet</ItemTitle>
                  <ItemDescription className="font-mono"><Truncate position="middle" tail={6}>{address}</Truncate></ItemDescription>
                </ItemContent>
                <ItemActions>
                  <CopyButton value={address} label="wallet address" />
                </ItemActions>
              </Item>
              <Item>
                <ItemContent>
                  <ItemTitle>Identity number on Arc</ItemTitle>
                  <ItemDescription>Payouts go to this identity's wallet; transferring the identity clears it</ItemDescription>
                </ItemContent>
                <ItemActions className="type-label data">{count(wallet.agentId)}</ItemActions>
              </Item>
              <Item>
                <ItemContent>
                  <ItemTitle>Backup key</ItemTitle>
                  <ItemDescription>Saved on {wallet.recovery.backupKeySaved}; passkey synced to this Mac</ItemDescription>
                </ItemContent>
                <ItemActions><Badge>Set</Badge></ItemActions>
              </Item>
            </ItemGroup>
          </PanelBody>
        </Panel>
      </div>

      <AddFunds open={funding} onOpenChange={setFunding} />
      <NewKey open={newKey} onOpenChange={setNewKey} />
    </>
  );
}

function Role({ label, detail, amount }: { label: string; detail: string; amount: number }) {
  return (
    <Item>
      <ItemContent>
        <ItemTitle>{label}</ItemTitle>
        <ItemDescription>{detail}</ItemDescription>
      </ItemContent>
      <ItemActions className="flex-col items-end gap-0 data">
        <span className="type-label text-text-1">{unb(amount)} UNB</span>
        <span className="type-label-sm text-text-3">{usdEst(amount)}</span>
      </ItemActions>
    </Item>
  );
}

/** US-003: funding takes dollars; the node buys the UNB. The price-risk sentence is required before the first funding. */
function AddFunds({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const [how, setHow] = useState("card");
  const [amount, setAmount] = useState("20");
  const n = Number(amount);
  const fee = n * 0.005;
  const gets = (n - fee) / ASSUMED_USD_PER_UNB;
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title="Add funds"
      description="Pay in dollars. The node buys UNB through the pool and puts it in your agents' deposit."
      footer={
        <>
          <Button variant="secondary" onClick={() => onOpenChange(false)}>Cancel</Button>
          <Button disabled={!(n > 0)} onClick={() => onOpenChange(false)}>{how === "card" ? `Pay ${usd(n || 0)} by card` : `Send ${usd(n || 0)} in USDC`}</Button>
        </>
      }
    >
      <SegmentedControl aria-label="How to pay" value={how} onValueChange={setHow}>
        <SegmentedControlItem value="card">Card</SegmentedControlItem>
        <SegmentedControlItem value="usdc">USDC on Arc</SegmentedControlItem>
        <SegmentedControlItem value="other">USDC elsewhere</SegmentedControlItem>
      </SegmentedControl>
      <Field
        label="Amount"
        suffix="USD"
        inputMode="decimal"
        value={amount}
        onChange={(e) => setAmount(e.target.value)}
        hint={n > 0 ? `About ${unb(gets, { decimals: 0 })} UNB after the 0.5% pool fee of ${usd(fee)}, at the pool's current price.` : "Enter an amount in dollars."}
      />
      <p className="type-body text-text-1">
        Prices are set in UNB, so what a call costs in dollars moves with UNB until contributors reprice. Dollar figures in this app are estimates, never fixed prices.
      </p>
    </Dialog>
  );
}

/** US-004: a key per agent, with a cap and an expiry set on-chain. */
function NewKey({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const [name, setName] = useState("");
  const [cap, setCap] = useState("2000");
  const [ask, setAsk] = useState("25");
  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title="New agent key"
      description="The key is derived from your root key; the agent gets a one-time setup string and never the root key."
      footer={
        <>
          <Button variant="secondary" onClick={() => onOpenChange(false)}>Cancel</Button>
          <Button disabled={!name.trim()} onClick={() => onOpenChange(false)}>Create key</Button>
        </>
      }
    >
      <Field label="Agent name" placeholder="Claude Code on the Deck" value={name} onChange={(e) => setName(e.target.value)} />
      <Field label="Daily cap" suffix="UNB" inputMode="decimal" value={cap} onChange={(e) => setCap(e.target.value)} hint={`${usdEst(Number(cap) || 0)} a day, estimated. Spending past it is refused before signing and again on-chain.`} />
      <Field label="Ask me for payments above" suffix="USD" inputMode="decimal" value={ask} onChange={(e) => setAsk(e.target.value)} hint="Larger payments wait up to 5 minutes for you here; no answer declines them." />
      <p className="type-body-sm text-text-2">Setting the cap and expiry is an on-chain write of about 0.30 UNB. Revoking later is one too.</p>
    </Dialog>
  );
}
