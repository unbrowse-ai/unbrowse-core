import { useEffect, useRef, useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { type OwnerLink } from "../core";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Status } from "@/components/quartz/ui/status";
import { Switch } from "@/components/quartz/ui/switch";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { AddFunds, Agent, Earnings, EarningsLine, ListingsSign, ListingToSign, Money as MoneyData, OwnerNodes, Restored, WalletGrant, WalletRenew, Wallet as WalletData } from "../core";
import { call } from "../core";
import { useAction, useLive, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { Advanced } from "../parts/Advanced";
import { amount, cashedOut, count, date, duration, short, usd } from "../lib/money";
import { askable, askAgainNote, leaving, withdrawReady as ready } from "../lib/withdraw";
import { isDevnet, payments, PAYMENTS_WORD } from "../lib/payments";

type Move = "faucet" | "deposit" | "withdraw" | null;

/** A decimal string of USDC from the node, as dollars. */
const dollars = (s: string | null | undefined) => usd(Number(s ?? 0));

/**
 * Money (the dollar account): one balance in dollars, Add funds, each agent's daily limit, and earnings with Cash out.
 * USDC, Arc and Settlement do the work underneath; their detail, and every control that withdraws or puts money at
 * risk, is under Advanced. There is no control here that withdraws the balance.
 */
export function Money() {
  const node = useNode();
  const m = useLive<MoneyData>("money", undefined, 10000);
  const w = useLive<WalletData>("wallet", undefined, 30000);
  const d = m.data;
  const state = payments(node.chain.data);
  const arrived = useArrived(d?.balance);

  if (state !== "test" && state !== "open") {
    return (
      <>
        <Header />
        <Status status={state === "offline" ? "warn" : "idle"}>{notUp(node.chain.data)}</Status>
        <Agents money={d} />
        <Advanced>
          <IdentityPanel settlement={null} meta={null} />
        </Advanced>
      </>
    );
  }

  return (
    <>
      <Header />
      {m.error && <p className="type-body text-fail-text">{m.error}</p>}
      {/* Above the fold: past that date agents quietly pay from this node's own balance instead. */}
      <RenewBanner />
      <SignListings />
      <Balance money={d} arrived={arrived} test={state === "test"} />
      <Agents money={d} />
      <EarningsSummary money={d} />
      <Advanced>
        <Details money={d} wallet={w.data} />
        <EarningsPanel />
        <PricePanel wallet={w.data} />
        <WithdrawPanel wallet={w.data} onDone={() => { m.reload(); w.reload(); }} />
        <BondPanel wallet={w.data} />
        <WalletNodes />
        <IdentityPanel settlement={w.data?.settlement ?? null} meta={w.data ? `Chain ${w.data.chain_id}, block ${count(w.data.block)}` : null} />
      </Advanced>
    </>
  );
}

/** Whether the balance just went up between two reads: funds a top-up added have landed. Shown for a minute. */
function useArrived(balance: string | undefined): string | null {
  const last = useRef<number | null>(null);
  const [arrived, setArrived] = useState<{ amount: number; at: number } | null>(null);
  useEffect(() => {
    if (balance === undefined) return;
    const now = Number(balance);
    if (last.current !== null && now > last.current + 0.004) setArrived({ amount: now - last.current, at: Date.now() });
    last.current = now;
  }, [balance]);
  useEffect(() => {
    if (!arrived) return;
    const t = setTimeout(() => setArrived(null), 60000);
    return () => clearTimeout(t);
  }, [arrived]);
  return arrived ? usd(arrived.amount) : null;
}

/** Why there's no balance to show: the devnet's local chain, or a live network's payments. */
function notUp(c: Parameters<typeof payments>[0]): string {
  if (isDevnet(c)) return c?.error ? `The local chain didn't start: ${c.error}` : "Starting the local chain…";
  switch (payments(c)) {
    case "not_open":
      return "Payments aren't open on this network yet.";
    case "offline":
      return `${PAYMENTS_WORD.offline}: ${c?.error ?? "the network doesn't answer"}.`;
    default:
      return "Connecting to the network…";
  }
}

function Header() {
  return (
    <PageHeader size="sm">
      <PageHeaderRow>
        <PageHeaderContent>
          <PageHeaderTitle className="max-sm:type-heading">Money</PageHeaderTitle>
        </PageHeaderContent>
      </PageHeaderRow>
    </PageHeader>
  );
}

/** The one figure, Add funds, and "Add $X to start" while it is too low to start. */
function Balance({ money: d, arrived, test }: { money: MoneyData | null; arrived: string | null; test: boolean }) {
  const act = useAction();
  const [opened, setOpened] = useState<AddFunds | null>(null);
  const [testFunds, setTestFunds] = useState(false);
  const [own, setOwn] = useState(false);
  const need = Number(d?.needed_to_start ?? 0);
  const add = async () => setOpened((await act.run<AddFunds>("add", "add_funds")) ?? null);
  return (
    <Panel>
      <PanelBody className="gap-4 p-6">
        <div className="flex flex-wrap items-end justify-between gap-6">
          <div className="flex flex-col gap-1">
            <span className="type-label text-text-2">Balance{test && <Badge className="ms-2">Test mode</Badge>}</span>
            <span className="type-display text-text-1 data">{d ? dollars(d.balance) : "…"}</span>
            <span className="type-body-sm text-text-2">{d ? `${dollars(d.available_to_spend)} available` : ""}</span>
          </div>
          <div className="flex flex-wrap gap-2">
            {test && <Button variant="secondary" onClick={() => setTestFunds(true)}>Add test funds</Button>}
            <Button size="lg" pending={act.busy === "add"} onClick={add}>Add funds</Button>
          </div>
        </div>
        {arrived && <Status status="ok">Your balance rose by {arrived}.</Status>}
        {need > 0 && (
          <p className="type-body-lg text-text-1">
            Add {usd(need)} to start.
          </p>
        )}
        {opened && (
          <p className="type-body-sm text-text-2">
            {opened.opened ? "Opened in your browser." : <>Open <code className="type-code-sm break-all text-text-1">{opened.url}</code> to add funds.</>}
          </p>
        )}
        <div>
          <button type="button" className="type-body-sm text-text-2 underline hover:text-text-1" onClick={() => setOwn((v) => !v)}>Already have USDC?</button>
        </div>
        {own && <SendYourself />}
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </PanelBody>
      {testFunds && <TestFundsDialog onClose={() => setTestFunds(false)} />}
    </Panel>
  );
}

/** For someone who already holds USDC: where to send it. The node moves it into its balance by itself. */
function SendYourself() {
  const node = useNode();
  const me = node.identity.data?.address;
  return (
    <div className="flex flex-col gap-2 rounded-md bg-well p-3">
      <p className="type-body-sm text-text-2">Send USDC on Arc to</p>
      <div className="flex items-center gap-2">
        <code className="min-w-0 type-code-sm break-all text-text-1">{me ?? "Reading the address…"}</code>
        {me && <CopyButton value={me} label="node address" />}
      </div>
    </div>
  );
}

/** Test mode only: mints test money and moves it into the balance, as a real top-up would land. */
function TestFundsDialog({ onClose }: { onClose: () => void }) {
  const [value, setValue] = useState("10");
  const act = useAction();
  const n = Number(value);
  const add = async () => {
    if ((await act.run("mint", "faucet", { amount: n })) === undefined) return;
    if ((await act.run("move", "deposit", { amount: n })) !== undefined) onClose();
  };
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="Add test funds"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={!(n > 0)} pending={act.busy !== null} onClick={add}>Add {n > 0 ? usd(n) : ""}</Button>
        </>
      }
    >
      <Field label="Amount" suffix="$" inputMode="decimal" value={value} onChange={(e) => setValue(e.target.value)} />
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/** Each agent with its daily limit and what it spent today; add one, change a limit, or remove one. */
function Agents({ money: d }: { money: MoneyData | null }) {
  const agents = useLive<Agent[]>("agents_list");
  const act = useAction();
  const [newKey, setNewKey] = useState(false);
  const [limit, setLimit] = useState<Agent | null>(null);
  const [removing, setRemoving] = useState<Agent | null>(null);
  const live = (agents.data ?? []).filter((a) => !a.revoked);
  const now = Date.now() / 1000;
  return (
    <Table title="Agents" count={count(live.filter((a) => a.expires > now).length)} actions={<Button size="xs" variant="secondary" onClick={() => setNewKey(true)}>Add agent</Button>}>
      <TableHeader>
        <TableRow>
          <TableHead className="w-[40%]">Agent</TableHead>
          <TableHead className="text-end">Spent today</TableHead>
          <TableHead className="text-end">Daily limit</TableHead>
          <TableHead className="text-end"><span className="sr-only">Change</span></TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {live.length === 0 ? (
          <TableRow><TableCell colSpan={4} className="type-body text-text-2">No agents yet.</TableCell></TableRow>
        ) : (
          live.map((a) => {
            const s = d?.agents.find((x) => x.index === a.index);
            return (
              <TableRow key={a.index}>
                <TableCell>
                  <div className="type-label text-text-1">{a.name}</div>
                  {a.expires <= now && <Status status="warn">Expired: this key is refused</Status>}
                  {s?.pays_from === "account" && <div className="type-body-sm text-text-3">Pays from your account</div>}
                </TableCell>
                <TableCell className="text-end data">{s ? dollars(s.spent_today) : <span className="text-text-3">None</span>}</TableCell>
                <TableCell className="text-end data">{usd(a.cap_usdc)}</TableCell>
                <TableCell className="text-end">
                  <Button size="xs" variant="ghost" aria-label={`Change limit of ${a.name}`} onClick={() => setLimit(a)}>Change limit</Button>
                  <Button size="xs" variant="ghost" aria-label={`Remove ${a.name}`} onClick={() => setRemoving(a)}>Remove</Button>
                </TableCell>
              </TableRow>
            );
          })
        )}
      </TableBody>
      {newKey && <NewKeyDialog onClose={() => { setNewKey(false); agents.reload(); }} />}
      {limit && <LimitDialog agent={limit} onClose={() => { setLimit(null); agents.reload(); }} />}
      <Dialog
        open={removing != null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={`Remove ${removing?.name}?`}
        description="It stops working at once."
        footer={
          <>
            <Button variant="secondary" onClick={() => setRemoving(null)}>Keep it</Button>
            <Button variant="destructive" pending={act.busy === "revoke"} onClick={async () => { if ((await act.run("revoke", "agent_revoke", { index: removing!.index })) === undefined) return; setRemoving(null); agents.reload(); }}>
              Remove {removing?.name}
            </Button>
          </>
        }
      >
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </Dialog>
    </Table>
  );
}

/** An agent's daily limit, changed: kept at every renewal. */
function LimitDialog({ agent, onClose }: { agent: Agent; onClose: () => void }) {
  const [value, setValue] = useState(String(agent.cap_usdc));
  const act = useAction();
  const n = Number(value);
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={`${agent.name}'s daily limit`}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={!(n > 0)} pending={act.busy === "cap"} onClick={async () => { if (await act.run("cap", "agent_set_cap", { index: agent.index, cap_usdc: n })) onClose(); }}>Save limit</Button>
        </>
      }
    >
      <Field label="Daily limit" suffix="$" inputMode="decimal" value={value} onChange={(e) => setValue(e.target.value)} />
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/** Earnings in plain words: what can be cashed out now, what is on hold, and the security hold in UNB points. */
function EarningsSummary({ money: d }: { money: MoneyData | null }) {
  const link = useLive<OwnerLink>("link_status");
  const act = useAction();
  const e = d?.earnings;
  const available = Number(e?.available ?? 0);
  const signedIn = !!link.data?.owner;
  const [out, setOut] = useState<string | null>(null);
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Earnings</PanelTitle>
      </PanelHeader>
      <PanelBody className="gap-4 p-4">
        <div className="grid gap-4 sm:grid-cols-3">
          <Figure label="Available" value={dollars(e?.available)} />
          <Figure label="On hold" value={dollars(e?.on_hold)} hint="For 14 days" />
          <Figure label="Security hold" value={`${amount(Number(e?.security_hold ?? 0), { decimals: 0 })} UNB points`} hint="Its value can change" />
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <Button disabled={!(available > 0)} pending={act.busy === "out"} onClick={async () => { const tx = await act.run<string>("out", "withdraw_vested"); setOut(tx === undefined ? null : cashedOut(tx)); }}>Cash out{available > 0 ? ` ${dollars(e?.available)}` : ""}</Button>
          <span className="type-body-sm text-text-2">{signedIn ? "To your linked wallet" : "To this node's wallet"}</span>
        </div>
        {out && <p className="type-body text-text-2">{out}</p>}
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </PanelBody>
    </Panel>
  );
}

function Figure({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="flex flex-col gap-0.5">
      <span className="type-label text-text-2">{label}</span>
      <span className="type-heading text-text-1 data">{value}</span>
      {hint && <span className="type-body-sm text-text-3">{hint}</span>}
    </div>
  );
}

/** Advanced: where the balance sits, in USDC on Arc, and the chain's day. */
function Details({ money: d, wallet: w }: { money: MoneyData | null; wallet: WalletData | null }) {
  const act = useAction();
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Where the balance sits</PanelTitle>
      </PanelHeader>
      <PanelBody className="p-4">
        <dl className="grid grid-cols-[1fr_auto] gap-x-6 gap-y-1 type-body-sm">
          <dt className="text-text-2">At this node's address</dt>
          <dd className="text-end data text-text-1">{d?.parts.at_address ?? "…"} USDC</dd>
          <dt className="text-text-2">Of that, kept for network fees</dt>
          <dd className="text-end data text-text-1">{d?.parts.kept_for_fees ?? "…"} USDC</dd>
          <dt className="text-text-2">In the Settlement deposit agents pay from</dt>
          <dd className="text-end data text-text-1">{d?.parts.deposit ?? "…"} USDC</dd>
          {d?.parts.account_deposit != null && (
            <>
              <dt className="text-text-2">In your account's deposit</dt>
              <dd className="text-end data text-text-1">{d.parts.account_deposit} USDC</dd>
            </>
          )}
          <dt className="text-text-2">Used by agents, collected automatically</dt>
          <dd className="text-end data text-text-1">{d?.parts.signed ?? "…"} USDC</dd>
          {w && (
            <>
              <dt className="text-text-2">Today (epoch {w.epoch}) ends in</dt>
              <dd className="text-end data text-text-1">{duration(w.epoch_ends_in)}</dd>
            </>
          )}
        </dl>
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" pending={act.busy === "claim"} onClick={() => act.run("claim", "claim_now")}>Collect usage now</Button>
        </div>
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </PanelBody>
    </Panel>
  );
}

/** Advanced: the node's one fee for every route it lists. */
function PricePanel({ wallet: d }: { wallet: WalletData | null }) {
  const [pricing, setPricing] = useState(false);
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Your price</PanelTitle>
        <PanelMeta>{d?.pricing.auto ? `Follows demand between ${amount(d.pricing.floor, { decimals: 4 })} and ${amount(d.pricing.ceiling, { decimals: 4 })} USDC` : "Set by you"}</PanelMeta>
      </PanelHeader>
      <PanelBody className="p-4">
        <div className="flex flex-wrap items-center justify-between gap-4">
          <div className="flex min-w-0 flex-col gap-0.5">
            <span className="type-label font-medium text-text-1 data">{d && d.fee > 0 ? `${amount(d.fee, { decimals: 3 })} USDC a fetch, for every route you list` : "No fee set on the chain: each listing carries its own price"}</span>
            {d?.pricing.auto && <span className="type-body-sm text-text-2 data">Yesterday: {count(d.pricing.lines)} paid fetches</span>}
          </div>
          <Button size="sm" variant="secondary" onClick={() => setPricing(true)} disabled={!d}>{d && d.fee > 0 ? "Change price" : "Set price"}</Button>
        </div>
      </PanelBody>
      {pricing && d && <PricingDialog wallet={d} onClose={() => setPricing(false)} />}
    </Panel>
  );
}

/** Advanced: withdrawing from the Settlement deposit, which takes two days. The main path never offers it. */
function WithdrawPanel({ wallet: d, onDone }: { wallet: WalletData | null; onDone: () => void }) {
  const node = useNode();
  const act = useAction();
  const [move, setMove] = useState<Move>(null);
  const withdrawReady = d && ready(d);
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Withdraw from the deposit</PanelTitle>
        {d?.pending_withdrawal ? <PanelMeta>{`${amount(leaving(d))} USDC leaving${withdrawReady ? ", ready now" : ` from epoch ${d.withdraw_epoch}`}`}</PanelMeta> : null}
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-2">A withdrawal completes two days after you ask. It goes to your linked wallet; with none linked, it stays at this node's own address.</p>
        {d && leaving(d) < d.pending_withdrawal && (
          <Status status="warn">{`Agents' payments used part of the deposit since you asked: ${amount(leaving(d))} USDC is what's left to go, not the ${amount(d.pending_withdrawal)} you asked for.`}</Status>
        )}
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" onClick={() => setMove("deposit")} disabled={!d?.held}>Move to the deposit</Button>
          <Button size="sm" variant="secondary" onClick={() => setMove("withdraw")} disabled={!d || askable(d) <= 0}>Ask to withdraw</Button>
          {withdrawReady && <Button size="sm" pending={act.busy === "withdraw"} onClick={() => act.run("withdraw", "withdraw").then(onDone)}>Complete withdrawal</Button>}
          {node.info.dev && <Button size="sm" variant="ghost" pending={act.busy === "day"} onClick={() => act.run("day", "advance_day").then(onDone)}>Advance a day (devnet)</Button>}
        </div>
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </PanelBody>
      {move && <MoveDialog move={move} wallet={d} onClose={() => setMove(null)} />}
    </Panel>
  );
}

/** Advanced: the security hold (the bond), in UNB points: exactly the stake on routes, from zero (spec §85). */
function BondPanel({ wallet: d }: { wallet: WalletData | null }) {
  const act = useAction();
  const free = d?.bond_free ?? 0;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Security hold</PanelTitle>
        <PanelMeta>Staked on routes</PanelMeta>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-1 data">
          {amount(d?.bond ?? 0, { decimals: 0 })} UNB points staked on routes.
        </p>
        <BondExplained />
        {d && d.bond_cooling > 0 && (
          <p className="type-body-sm text-text-2">{amount(d.bond_cooling)} UNB points taken off routes and cooling, still part of the hold.</p>
        )}
        {free > 0 && <p className="type-body-sm text-text-2">{amount(free)} UNB points have cooled out of the hold and are yours to take back.</p>}
        <div className="flex flex-wrap gap-2">
          {free > 0 && <Button size="sm" pending={act.busy === "unbonded"} onClick={() => act.run("unbonded", "unbond")}>Take back free points</Button>}
        </div>
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </PanelBody>
    </Panel>
  );
}

/** The node's own address (the key that signs its writes and pays their network fees) and the owner's account linked to
 *  it, both read apart from the chain's wallet reply, so they show while Settlement isn't deployed. Settlement's
 *  address, once there is one. */
function IdentityPanel({ settlement, meta }: { settlement: string | null; meta: string | null }) {
  const node = useNode();
  const link = useLive<OwnerLink>("link_status");
  const me = node.identity.data?.address;
  const owner = link.data?.owner;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Addresses</PanelTitle>
        {meta && <PanelMeta>{meta}</PanelMeta>}
      </PanelHeader>
      <PanelBody>
        <ItemGroup>
          <Item>
            <ItemContent>
              <ItemTitle>This node's wallet</ItemTitle>
              <ItemDescription className="font-mono break-all">{me ?? node.identity.error ?? "Reading the key"}</ItemDescription>
            </ItemContent>
            <ItemActions>{me && <CopyButton value={me} label="node address" />}</ItemActions>
          </Item>
          <Item>
            <ItemContent>
              <ItemTitle>Linked wallet</ItemTitle>
              <ItemDescription className="font-mono break-all">{owner ?? "None"}</ItemDescription>
            </ItemContent>
            <ItemActions>{owner && <CopyButton value={owner} label="linked wallet" />}</ItemActions>
          </Item>
          {settlement && (
            <Item>
              <ItemContent>
                <ItemTitle>Settlement contract</ItemTitle>
                <ItemDescription className="font-mono">{settlement}</ItemDescription>
              </ItemContent>
            </Item>
          )}
        </ItemGroup>
      </PanelBody>
    </Panel>
  );
}

/** Each move, the currency it moves and the command that makes it (Advanced only). */
const MOVES: Record<Exclude<Move, null>, { title: string; description?: string; cmd: string; button: string; unit: "USDC" | "UNB" }> = {
  faucet: { title: "Get test USDC and UNB", cmd: "faucet", button: "Mint test money", unit: "USDC" },
  deposit: { title: "Move to the deposit", cmd: "deposit", button: "Move", unit: "USDC" },
  withdraw: { title: "Ask to withdraw", description: "It leaves the deposit in two days.", cmd: "request_withdraw", button: "Ask to withdraw", unit: "USDC" },
};

/** What a move can take at most: the wallet's USDC for a deposit, the deposit for a withdrawal. */
function maxOf(move: Exclude<Move, null>, w: WalletData | null): number | undefined {
  if (!w) return undefined;
  switch (move) {
    case "deposit":
      return w.held;
    case "withdraw":
      return askable(w);
    case "faucet":
      return undefined;
  }
}

function MoveDialog({ move, wallet, onClose }: { move: Exclude<Move, null>; wallet: WalletData | null; onClose: () => void }) {
  const m = MOVES[move];
  const max = maxOf(move, wallet);
  const [value, setValue] = useState(move === "faucet" ? "300000" : max ? String(Math.floor(max)) : "");
  const act = useAction();
  const n = Number(value);
  const tooMuch = max != null && n > max;
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={m.title}
      description={m.description}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={!(n > 0) || tooMuch} pending={act.busy === "go"} onClick={async () => { if (await act.run("go", m.cmd, { amount: n })) onClose(); }}>
            {m.button}
          </Button>
        </>
      }
    >
      <Field label="Amount" suffix={move === "faucet" ? "of each" : m.unit === "UNB" ? "UNB points" : m.unit} inputMode="decimal" value={value} onChange={(e) => setValue(e.target.value)} hint={max != null ? `${amount(max)} ${m.unit} available` : undefined} />
      {tooMuch && <p className="type-body text-fail-text">That's more than you have.</p>}
      {move === "withdraw" && wallet && askAgainNote(wallet, amount) && <Status status="warn">{askAgainNote(wallet, amount)}</Status>}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/** The node's one fee for every route it lists: set by hand, or moved with demand once an epoch between bounds. */
function PricingDialog({ wallet, onClose }: { wallet: WalletData; onClose: () => void }) {
  const [fee, setFee] = useState(String(wallet.fee > 0 ? wallet.fee : 0.01));
  const [auto, setAuto] = useState(wallet.pricing.auto);
  const [floor, setFloor] = useState(String(wallet.pricing.floor));
  const [ceiling, setCeiling] = useState(String(wallet.pricing.ceiling));
  const act = useAction();
  const n = Number(fee);
  const [lo, hi] = [Number(floor), Number(ceiling)];
  const badBounds = auto && !(lo > 0 && hi >= lo);
  async function save() {
    // Off auto, the node keeps the bounds it had; it reads them only while auto pricing is on.
    const args = { fee: n, auto, floor: auto ? lo : wallet.pricing.floor, ceiling: auto ? hi : wallet.pricing.ceiling };
    if (await act.run("price", "set_pricing", args)) onClose();
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="Your price"
      description="Agents pay this fee per fetch that passes, on every route your node lists. 55% comes to you, 30% to the site, 5% to the nodes that serve it, 5% to the platform and 5% is a network fee."
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={!(n > 0) || badBounds} pending={act.busy === "price"} onClick={save}>Save price</Button>
        </>
      }
    >
      <Field label="Detail fee per fetch" suffix="USDC" inputMode="decimal" value={fee} onChange={(e) => setFee(e.target.value)} hint={n > 0 ? `You earn ${amount(n * 0.55, { decimals: 4 })} USDC a passed fetch` : "Set a fee above zero."} />
      <div className="flex items-start justify-between gap-4">
        <span className="type-label font-medium text-text-1">Adjust with demand</span>
        <Switch aria-label="Adjust with demand" checked={auto} onCheckedChange={setAuto} />
      </div>
      {auto && (
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Floor" suffix="USDC" inputMode="decimal" value={floor} onChange={(e) => setFloor(e.target.value)} />
          <Field label="Ceiling" suffix="USDC" inputMode="decimal" value={ceiling} onChange={(e) => setCeiling(e.target.value)} />
        </div>
      )}
      {badBounds && <p className="type-body text-fail-text">Set a floor above zero and a ceiling at or above it.</p>}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/** US-004: an agent of its own, with a daily limit and how long it lasts. Its setup is shown once. */
function NewKeyDialog({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const [cap, setCap] = useState("5");
  const [days, setDays] = useState("30");
  const [setup, setSetup] = useState<string | null>(null);
  const act = useAction();
  async function create() {
    const r = await act.run<{ agent: Agent; setup: string }>("create", "agent_create", { name, cap_usdc: Number(cap), days: Number(days) });
    if (r) setSetup(r.setup);
  }
  if (setup) {
    return (
      <Dialog open onOpenChange={(o) => !o && onClose()} title={`${name} is ready`} description="It won't be shown again." footer={<Button onClick={onClose}>Done</Button>}>
        <pre className="overflow-x-auto rounded-md bg-well p-3 type-code text-text-1 whitespace-pre-wrap break-all">{setup}</pre>
        <CopyButton value={setup} label="setup string" showLabel />
      </Dialog>
    );
  }
  // The node may be waiting on the owner's yes in its own dialog. Left now, the key could still be made, and its setup,
  // shown once, would have nowhere to go.
  const making = act.busy === "create";
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && !making && onClose()}
      title="Add an agent"
      footer={
        <>
          <Button variant="secondary" disabled={making} onClick={onClose}>Cancel</Button>
          <Button disabled={!name.trim()} pending={act.busy === "create"} onClick={create}>Add agent</Button>
        </>
      }
    >
      <Field label="Agent name" placeholder="Claude Code" value={name} onChange={(e) => setName(e.target.value)} />
      <Field label="Daily limit" suffix="$" inputMode="decimal" value={cap} onChange={(e) => setCap(e.target.value)} />
      <Field label="Expires after" suffix="days" inputMode="numeric" value={days} onChange={(e) => setDays(e.target.value)} />
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/**
 * The node's recovery phrase: 12 seed words for a node made from them, which open its wallet in any wallet app, or
 * 24 words for an older node, which bring back this node only. The word count says which. The words live in this
 * component's state only while shown: hiding them or leaving the screen drops them, and nothing caches them.
 */
export function RecoveryPhrase({ onRestored }: { onRestored: () => void }) {
  const [words, setWords] = useState<string[] | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function show() {
    if (words) return setWords(null);
    setBusy(true);
    setError(null);
    try {
      setWords((await call<string>("wallet_phrase")).split(" "));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Recovery phrase</PanelTitle>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-2">Anyone with these words has everything on this node. Keep them off this computer.</p>
        {words && (
          <p className="type-body text-text-2">
            {words.length === 12 ? "They open this wallet in any wallet app." : "An older node's key: it restores this node only, not in a wallet app."}
          </p>
        )}
        {words && (
          <ol className="grid grid-cols-2 gap-x-4 gap-y-1 rounded-lg bg-well p-3 sm:grid-cols-4">
            {words.map((w, i) => (
              <li key={i} className="type-code-sm text-text-1 select-all"><span className="text-text-3">{i + 1}.</span> {w}</li>
            ))}
          </ol>
        )}
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" pending={busy} onClick={show}>{words ? "Hide the words" : "Show the words"}</Button>
          <Button size="sm" variant="ghost" onClick={() => { setWords(null); setRestoring(true); }}>Restore from the words</Button>
        </div>
        {error && <p className="type-body text-fail-text">{error}</p>}
      </PanelBody>
      {restoring && <RestoreDialog onClose={(done) => { setRestoring(false); if (done) onRestored(); }} />}
    </Panel>
  );
}

/** The bond, said plainly (spec §74.3, §85: the bond is the UNB a listing wallet stakes on routes behind its identity). */
export function BondExplained() {
  return (
    <ul className="flex list-disc flex-col gap-1 ps-5 type-body-sm text-text-2">
      <li>Your security hold is the UNB points you stake on routes, behind your identity. It is what a proven fraud takes, and the only thing it takes.</li>
      <li>You put nothing in up front: it starts at zero. Half of every payout is staked on the routes that earned it, with no target, so this never stops.</li>
      <li>Stake you take off a route cools for 30 days, still in the hold, then comes back to you. Its value can change.</li>
      <li>Wrong data, downtime or a broken route never cost your hold. They cost you picks and ratings.</li>
    </ul>
  );
}

/** The three places earnings come from, each with what is vesting, withdrawable, held and still to collect. */
const SOURCES: { key: keyof Pick<Earnings, "routes" | "serving" | "verifying">; label: string; always?: boolean }[] = [
  { key: "routes", label: "From your routes", always: true },
  { key: "verifying", label: "From verifying", always: true },
  { key: "serving", label: "From serving" },
];

/**
 * Earnings by where they came from (the owner, 1 Nov 2026): your own routes, verifying and serving, each apart, with
 * what is vesting, ready to withdraw, held with stake a fraud proof froze, and still to collect. Read from the chain
 * (`earnings`), exact to the unit.
 */
function EarningsPanel() {
  const e = useLive<Earnings>("earnings", undefined, 30000);
  const act = useAction();
  const d = e.data;
  const shown = SOURCES.filter((s) => s.always || (d && (d[s.key].earned > 0 || d[s.key].uncollected > 0)));
  const toCollect = d ? d.verifying.uncollected : 0;
  const usdc = (v: number) => (v > 0 ? amount(v, { decimals: 5 }) : "0");
  const rows = (key: string, l: EarningsLine): [string, number][] => [
    ["On hold", l.vesting],
    ["Available", l.withdrawable],
    ["Cashed out", l.withdrawn],
    ["Into your security hold", l.to_bond],
    ...(key === "verifying" ? ([["To collect", l.uncollected], ["Held during a fraud vote", l.held]] as [string, number][]) : []),
  ];
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Earnings by source</PanelTitle>
        {d && <PanelMeta>{usdc(d.withdrawable)} USDC available, {usdc(d.vesting)} on hold</PanelMeta>}
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <div className="grid gap-3 md:grid-cols-3">
          {shown.map(({ key, label }) => {
            const l = d?.[key];
            return (
              <div key={key} className="flex flex-col gap-2 rounded-md bg-well p-3">
                <div className="type-label font-medium text-text-1">{label}</div>
                <div className="type-heading text-text-1 data">{l ? `${usdc(l.earned)} USDC` : "…"}</div>
                {l && (
                  <dl className="grid grid-cols-[1fr_auto] gap-x-3 gap-y-0.5 type-body-sm">
                    {rows(key, l).map(([k, v]) => (
                      <div key={k} className="contents">
                        <dt className="text-text-2">{k}</dt>
                        <dd className={`text-end data ${v > 0 ? "text-text-1" : "text-text-3"}`}>{usdc(v)}</dd>
                      </div>
                    ))}
                  </dl>
                )}
              </div>
            );
          })}
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" disabled={!(toCollect > 0)} pending={act.busy === "collect"} onClick={() => act.run("collect", "collect_earnings").then(() => e.reload())}>
            {toCollect > 0 ? `Collect ${usdc(toCollect)} USDC` : "Nothing to collect"}
          </Button>
          <Button size="sm" disabled={!(d && d.withdrawable > 0)} pending={act.busy === "vested"} onClick={() => act.run("vested", "withdraw_vested").then(() => e.reload())}>Cash out</Button>
        </div>
        {(e.error || act.error) && <p className="type-body text-fail-text">{e.error ?? act.error}</p>}
      </PanelBody>
    </Panel>
  );
}

/** Asked before the wallet's grant to this node's agents runs out (§76.2 item 3): renew it in one step. */
export function RenewBanner() {
  const link = useLive<OwnerLink>("link_status");
  const nodes = useLive<OwnerNodes>("owner_nodes", undefined, 60000);
  const act = useAction();
  const [sent, setSent] = useState<WalletRenew | null>(null);
  const by = link.data?.owner ? nodes.data?.renew_by : null;
  // A new date is a renewal done: the next one starts from the button again.
  useEffect(() => setSent(null), [by]);
  if (!by) return null;
  return (
    <Status status="warn">
      Your account's permission for this node's agents to spend from it runs out on {date(by)}. After that they pay from this node's own balance.{" "}
      {sent ? (sent.opened ? "Renew it in the page that opened in your browser." : `Open ${sent.url} to renew it.`) : (
        <Button size="xs" pending={act.busy === "renew"} onClick={async () => setSent((await act.run<WalletRenew>("renew", "wallet_renew")) ?? null)}>Renew</Button>
      )}
    </Status>
  );
}

/**
 * The listings this node keeps for the owner's wallet to sign (`listings_to_sign`): it lists under the wallet's identity
 * and doesn't hold its key, and no agent key signs for it, so the wallet signs each one on the sign-in page, as it sends
 * its grants. Each is said as the node words it; nothing spreads before it is signed.
 */
export function SignListings() {
  const waiting = useLive<ListingToSign[]>("listings_to_sign", undefined, 30000);
  const act = useAction();
  const [sent, setSent] = useState<ListingsSign | null>(null);
  const all = waiting.data ?? [];
  if (all.length === 0) return null;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>{all.length === 1 ? "A listing for your wallet to sign" : `${all.length} listings for your wallet to sign`}</PanelTitle>
        <PanelMeta>Only your wallet signs them; no agent key can</PanelMeta>
      </PanelHeader>
      <PanelBody className="gap-2 p-4">
        {all.map((l) => (
          <p key={l.id} className="type-body-sm text-text-2">{l.what}</p>
        ))}
        <p className="type-body text-text-1">Your wallet signs each one in your browser. Signing sends no transaction and costs nothing. Until you sign, nobody else can find these routes.</p>
        <div>
          {sent && sent.asked > 0 ? (
            <p className="type-body-sm text-text-2">{sent.opened ? "Sign them in the page that opened in your browser." : `Open ${sent.url} to sign them.`}</p>
          ) : (
            <Button size="sm" pending={act.busy === "sign"} onClick={async () => setSent((await act.run<ListingsSign>("sign", "listings_sign")) ?? null)}>Sign in my browser</Button>
          )}
        </div>
      </PanelBody>
    </Panel>
  );
}

/**
 * One wallet owning several nodes (spec §76.1): the owner's wallet, its deposit, and every agent key it granted, on this
 * node and its others, each spending from that one deposit up to its own cap. While the wallet hasn't granted this
 * node's keys, the calls it sends to do so: the node can't send them, since a grant is the wallet's own.
 */
function WalletNodes() {
  const link = useLive<OwnerLink>("link_status");
  const signedIn = !!link.data?.owner;
  const nodes = useLive<OwnerNodes>("owner_nodes", undefined, 60000);
  const grant = useLive<WalletGrant>("wallet_grant", undefined, 60000);
  const act = useAction();
  if (!signedIn) return null;
  const n = nodes.data;
  const g = grant.data;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Pay from your account</PanelTitle>
        {n && <PanelMeta>{amount(n.deposit_usdc)} USDC in your account's deposit</PanelMeta>}
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        {n && n.keys.length > 0 && (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Key</TableHead>
                <TableHead>Node</TableHead>
                <TableHead className="text-end">Today</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {n.keys.map((k) => (
                <TableRow key={k.agent}>
                  <TableCell className="data">{short(k.agent)}</TableCell>
                  <TableCell>{k.this_node ? `This node (${k.name ?? "agent"})` : "Another node"}</TableCell>
                  <TableCell className="text-end data">{k.revoked ? "Revoked" : `${amount(k.spent_usdc)} of ${amount(k.cap_usdc)} USDC`}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
        {g && g.calls.length > 0 && (
          <div className="flex flex-col gap-2">
            <p className="type-body text-text-1">Allow this node's agents to pay from {short(g.wallet)}, in your browser or by sending these yourself. They can only pay, up to their limits: your wallet signs every listing itself, so a stolen agent key can't put a bond at stake.</p>
            <div>
              <Button size="sm" pending={act.busy === "grant"} onClick={() => act.run("grant", "wallet_renew")}>Allow in my browser</Button>
            </div>
            {g.calls.map((c) => (
              <div key={c.data} className="flex flex-col gap-1 rounded-md bg-well p-3">
                <span className="type-body-sm text-text-2">{c.what}</span>
                <span className="type-code-sm text-text-1 break-all">to {c.to}</span>
                <span className="type-code-sm text-text-1 break-all select-all">{c.data}</span>
                <CopyButton value={c.data} label="calldata" showLabel />
              </div>
            ))}
          </div>
        )}
        {(nodes.error || grant.error) && <p className="type-body text-fail-text">{nodes.error ?? grant.error}</p>}
      </PanelBody>
    </Panel>
  );
}

/**
 * An encrypted backup of the node's key (spec §76.1): the node's wallet with what is on it, under a passphrase the owner
 * types twice, saved as a keystore file that any wallet importing one also opens. Restoring takes such a file, here or
 * on a new machine. The passphrase stays in this component's state only while typed.
 */
export function KeyBackup({ onRestored }: { onRestored: () => void }) {
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  // The file, encrypted, kept while this is open: whether the window really saved it is not something it can tell.
  const [saved, setSaved] = useState<{ address: string; backup: string } | null>(null);
  const [restoring, setRestoring] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ok = pass.length >= 10 && pass === again;
  async function exportIt() {
    setBusy(true);
    setError(null);
    try {
      const b = await call<{ address: string; backup: string }>("wallet_export", { passphrase: pass });
      const url = URL.createObjectURL(new Blob([b.backup], { type: "application/json" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = `unbrowse-node-${b.address.slice(2, 10).toLowerCase()}.json`;
      a.click();
      URL.revokeObjectURL(url);
      setSaved(b);
      setPass("");
      setAgain("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Backup key as a file</PanelTitle>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-2">No one can recover a forgotten passphrase.</p>
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Passphrase" type="password" autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} hint={pass && pass.length < 10 ? "At least 10 characters" : undefined} />
          <Field label="The passphrase again" type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} hint={again && again !== pass ? "Not the same passphrase" : undefined} />
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" pending={busy} disabled={!ok} onClick={exportIt}>Export backup</Button>
          <Button size="sm" variant="ghost" onClick={() => setRestoring(true)}>Restore from a backup</Button>
        </div>
        {saved && (
          <div className="flex flex-col gap-2">
            <p className="type-body text-text-1">
              A backup of {saved.address} was sent to your downloads. This window can't see whether it got there: check that the file is there before you rely on it. If it isn't, copy it and keep it as a file.
            </p>
            <div><CopyButton value={saved.backup} label="backup" showLabel /></div>
          </div>
        )}
        {error && <p className="type-body text-fail-text">{error}</p>}
      </PanelBody>
      {restoring && <ImportDialog onClose={(done) => { setRestoring(false); if (done) onRestored(); }} />}
    </Panel>
  );
}

function ImportDialog({ onClose }: { onClose: (restored: boolean) => void }) {
  const [backup, setBackup] = useState<string | null>(null);
  const [pass, setPass] = useState("");
  const [done, setDone] = useState<Restored | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function restore() {
    setBusy(true);
    setError(null);
    try {
      setDone(await call<Restored>("wallet_import", { backup, passphrase: pass }));
      setPass("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && !busy && onClose(done != null)}
      title="Restore from a backup"
      description="It replaces this node's key; the current one is kept. Link your wallet again after, if you linked one."
      footer={
        done ? (
          <Button onClick={() => onClose(true)}>Done</Button>
        ) : (
          <>
            {/* The node may be waiting on the owner's yes: left now, the key could still change behind this window. */}
            <Button variant="secondary" disabled={busy} onClick={() => onClose(false)}>Cancel</Button>
            <Button pending={busy} onClick={restore} disabled={!backup || !pass}>Restore this key</Button>
          </>
        )
      }
    >
      {!done && (
        <>
          <Field label="Or paste the backup" autoComplete="off" spellCheck={false} value={backup ?? ""} onChange={(e) => setBackup(e.target.value || null)} />
          <input type="file" accept="application/json,.json" className="type-body" onChange={async (e) => setBackup((await e.target.files?.[0]?.text()) ?? null)} />
          <Field label="The backup's passphrase" type="password" autoComplete="off" value={pass} onChange={(e) => setPass(e.target.value)} />
        </>
      )}
      {done && <p className="type-body text-text-1">{done.previous ? `Restored ${done.address}. The key for ${done.previous} is kept beside it.` : `Restored ${done.address}.`}</p>}
      {error && <p className="type-body text-fail-text">{error}</p>}
    </Dialog>
  );
}

function RestoreDialog({ onClose }: { onClose: (restored: boolean) => void }) {
  const [words, setWords] = useState("");
  const [done, setDone] = useState<Restored | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const n = words.trim() ? words.trim().split(/\s+/).length : 0;
  async function restore() {
    setBusy(true);
    setError(null);
    try {
      setDone(await call<Restored>("wallet_restore", { words }));
      setWords("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && !busy && onClose(done != null)}
      title="Restore from your words"
      description="It replaces this node's key; the current one is kept."
      footer={
        done ? (
          <Button onClick={() => onClose(true)}>Done</Button>
        ) : (
          <>
            {/* The node may be waiting on the owner's yes: left now, the key could still change behind this window. */}
            <Button variant="secondary" disabled={busy} onClick={() => onClose(false)}>Cancel</Button>
            <Button pending={busy} onClick={restore} disabled={n !== 12 && n !== 24}>Restore this key</Button>
          </>
        )
      }
    >
      {!done && <Field label="Your 12 or 24 words" autoComplete="off" spellCheck={false} value={words} onChange={(e) => setWords(e.target.value)} hint={`${n} words`} />}
      {done && (
        <p className="type-body text-text-1">
          {done.previous ? `Restored ${done.address}. The key for ${done.previous} is kept in your Keychain.` : `That's this node's key already: ${done.address}.`}
        </p>
      )}
      {error && <p className="type-body text-fail-text">{error}</p>}
    </Dialog>
  );
}
