import { useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { Chart } from "@/components/quartz/ui/chart";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { type OwnerLink } from "../core";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Progress } from "@/components/quartz/ui/progress";
import { Status } from "@/components/quartz/ui/status";
import { Switch } from "@/components/quartz/ui/switch";
import { Stat, StatDescription, StatGroup, StatLabel, StatUnit, StatValue } from "@/components/quartz/ui/stat";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { Agent, AgentSpend, Earnings, EarningsLine, OwnerNodes, Restored, WalletGrant, WalletRenew, Wallet as WalletData } from "../core";
import { call } from "../core";
import { useAction, useLive, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { Advanced } from "../parts/Advanced";
import { amount, count, date, duration, short } from "../lib/money";
import { isDevnet, payments } from "../lib/payments";

type Move = "faucet" | "deposit" | "withdraw" | "bond" | "unbond" | null;

/** The node's own address (the key that signs its writes and pays their gas) and the owner's wallet linked to it, both
 *  read apart from the chain's wallet reply, so they show while Settlement isn't deployed: when the owner needs the
 *  address to fund it. Settlement's address, once there is one. */
function IdentityPanel({ settlement, meta }: { settlement: string | null; meta: string | null }) {
  const node = useNode();
  const link = useLive<OwnerLink>("link_status");
  const me = node.identity.data?.address;
  const owner = link.data?.owner;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Identity</PanelTitle>
        {meta && <PanelMeta>{meta}</PanelMeta>}
      </PanelHeader>
      <PanelBody>
        <ItemGroup>
          <Item>
            <ItemContent>
              <ItemTitle>This node's address</ItemTitle>
              <ItemDescription className="font-mono break-all">{me ?? node.identity.error ?? "Reading the key"}</ItemDescription>
              <ItemDescription>Signs the node's writes and pays their gas: send gas here.</ItemDescription>
            </ItemContent>
            <ItemActions>{me && <CopyButton value={me} label="node address" />}</ItemActions>
          </Item>
          <Item>
            <ItemContent>
              <ItemTitle>Your wallet</ItemTitle>
              <ItemDescription className="font-mono break-all">{owner ?? "Not linked: sign in with Privy in Settings"}</ItemDescription>
            </ItemContent>
            <ItemActions>{owner && <CopyButton value={owner} label="owner wallet" />}</ItemActions>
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

export function Wallet() {
  const node = useNode();
  const w = useLive<WalletData>("wallet", undefined, 10000);
  const agents = useLive<Agent[]>("agents_list");
  const spend = useLive<AgentSpend[]>("agents_spend", undefined, 10000);
  const act = useAction();
  const [move, setMove] = useState<Move>(null);
  const [pricing, setPricing] = useState(false);
  const [newKey, setNewKey] = useState(false);
  const [revoking, setRevoking] = useState<Agent | null>(null);
  const d = w.data;

  if (!node.chain.data?.up) {
    return (
      <>
        <Header />
        <p className="type-body text-text-2">{notUp(node.chain.data)}</p>
        <Advanced description="Your node's key, identity and recovery phrase">
          <IdentityPanel settlement={null} meta={null} />
          <RecoveryPhrase onRestored={() => w.reload()} />
          <KeyBackup onRestored={() => w.reload()} />
        </Advanced>
      </>
    );
  }

  const withdrawReady = d && d.pending_withdrawal > 0 && d.epoch >= d.withdraw_epoch;
  const unbondReady = d && d.bond_unbonding > 0 && d.epoch >= d.bond_unbond_epoch;
  const above = d ? Math.max(0, d.bond_filled - d.bond_target) : 0;
  const days = (d?.earned.by_day ?? []).map(([day, v]) => ({ day: new Date(day * 86400 * 1000).toLocaleDateString("en-GB", { day: "numeric", month: "short" }), earned: Math.round(v * 1000) / 1000 }));

  return (
    <>
      <Header
        actions={
          <>
            {isDevnet(node.chain.data) && <Button variant="secondary" onClick={() => setMove("faucet")}>Get test USDC and UNB</Button>}
            <Button onClick={() => setMove("deposit")}>Add to deposit</Button>
          </>
        }
      />
      {w.error && <p className="type-body text-fail-text">{w.error}</p>}
      <RenewBanner />

      <div className="grid gap-4 lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <StatGroup>
          <Stat size="lg" kind="run">
            <StatLabel>Deposit for your agents</StatLabel>
            <StatValue>
              {amount(d?.deposit ?? 0)}
              <StatUnit>USDC</StatUnit>
            </StatValue>
            <StatDescription>
              {d?.pending_withdrawal ? `${amount(d.pending_withdrawal)} USDC leaving${withdrawReady ? ", ready now" : ` from epoch ${d.withdraw_epoch}`}` : "Agents pay detail fees from here"}
            </StatDescription>
          </Stat>
        </StatGroup>
        <StatGroup>
          <Stat>
            <StatLabel>In your wallet</StatLabel>
            <StatValue>
              {amount(d?.held ?? 0)}
              <StatUnit>USDC</StatUnit>
            </StatValue>
            <StatDescription>Vested earnings withdraw to here; {amount(d?.unb_held ?? 0)} UNB held for the bond</StatDescription>
          </Stat>
          <Stat>
            <StatLabel>Earned, all time</StatLabel>
            <StatValue>
              {amount((d?.earned.entries ?? 0) + (d?.earned.holding ?? 0))}
              <StatUnit>USDC</StatUnit>
            </StatValue>
            <StatDescription>{count(d?.earned.lines ?? 0)} paid fetches claimed</StatDescription>
          </Stat>
          <Stat>
            <StatLabel>Epoch</StatLabel>
            <StatValue>{d?.epoch ?? 0}</StatValue>
            <StatDescription>Ends in {duration(d?.epoch_ends_in ?? 0)}</StatDescription>
          </Stat>
        </StatGroup>
      </div>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Earned by day</PanelTitle>
            <PanelMeta>From the chain's claims and collections</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            {days.length ? (
              <Chart type="bar" frame="none" label="USDC earned per day from claimed receipts" data={days} xKey="day" config={{ earned: { label: "Earned (USDC)", kind: "run" } }} height={140} />
            ) : (
              <>
                <p className="type-body text-text-2">Nothing earned yet. Once you're signed in, the routes your node learns are shared by themselves; each paid fetch of one pays you 55% of its fee.</p>
                <p className="type-body text-text-2">Earning needs nothing up front: until your bond is full, up to half of each payout fills it in UNB, and the rest is paid in USDC.</p>
              </>
            )}
            <div className="flex flex-wrap items-center justify-between gap-3">
              <span className="type-body-sm text-text-2">The node claims once it's worth the gas, always before the lines' window closes.</span>
              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="secondary" pending={act.busy === "claim"} onClick={() => act.run("claim", "claim_now")}>Claim now</Button>
                <Button size="sm" disabled={!(d && d.vested > 0)} pending={act.busy === "vested"} onClick={() => act.run("vested", "withdraw_vested")}>Withdraw vested</Button>
              </div>
            </div>
          </PanelBody>
        </Panel>

      </div>

      <EarningsPanel />

      <Panel>
        <PanelHeader>
          <PanelTitle>Your price</PanelTitle>
          <PanelMeta>{d?.pricing.auto ? `Follows demand between ${amount(d.pricing.floor, { decimals: 4 })} and ${amount(d.pricing.ceiling, { decimals: 4 })} USDC` : "Set by you"}</PanelMeta>
        </PanelHeader>
        <PanelBody className="p-4">
          <div className="flex flex-wrap items-center justify-between gap-4">
            <div className="flex min-w-0 flex-col gap-0.5">
              <span className="type-label font-medium text-text-1 data">{d && d.fee > 0 ? `${amount(d.fee, { decimals: 3 })} USDC a fetch, for every route you list` : "No fee set on the chain: each listing carries its own price"}</span>
              <span className="type-body-sm text-text-2">
                {d?.pricing.auto
                  ? `Each new epoch the fee moves up a tenth if more paid fetches came than the epoch before, down if fewer or none. Last epoch: ${count(d.pricing.lines)} paid fetches.`
                  : "One write on the chain reprices every listed route at once."}
              </span>
            </div>
            <Button size="sm" variant="secondary" onClick={() => setPricing(true)} disabled={!d}>{d && d.fee > 0 ? "Change price" : "Set price"}</Button>
          </div>
        </PanelBody>
      </Panel>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Withdraw from the deposit</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            <p className="type-body text-text-2">A withdrawal completes two epochs after you ask, so no agent's payment can be left without funds. Once you're signed in, it and your vested earnings go straight to your wallet.</p>
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="secondary" onClick={() => setMove("withdraw")} disabled={!d?.deposit}>Ask to withdraw</Button>
              {withdrawReady && <Button size="sm" pending={act.busy === "withdraw"} onClick={() => act.run("withdraw", "withdraw")}>Complete withdrawal</Button>}
              {node.info.dev && <Button size="sm" variant="ghost" pending={act.busy === "day"} onClick={() => act.run("day", "advance_day").then(() => w.reload())}>Advance a day (devnet)</Button>}
            </div>
          </PanelBody>
        </Panel>
      </div>
      <Advanced description="Your node's key and identity, agent keys, the bond and the recovery phrase">
        <div className="grid gap-4 lg:grid-cols-2">
          <Panel>
            <PanelHeader>
              <PanelTitle>Your bond</PanelTitle>
              <PanelMeta>Join price now {amount(d?.join_price ?? 0, { decimals: 0 })} UNB</PanelMeta>
            </PanelHeader>
            <PanelBody className="gap-3 p-4">
              <Progress mode="meter" value={d?.bond_filled ?? 0} max={Math.max(d?.bond_target ?? 0, 1)} warnAt={null} failAt={null} aria-label="UNB bonded against the bond's target" />
              <p className="type-body text-text-1 data">
                {amount(d?.bond_filled ?? 0, { decimals: 0 })} of {amount(d?.bond_target ?? 0, { decimals: 0 })} UNB bonded{d && d.bond_assigned > 0 ? `, ${amount(d.bond_assigned, { decimals: 0 })} of it staked on routes` : ""}.
              </p>
              <BondExplained />
              {d && d.bond_unbonding > 0 && (
                <p className="type-body-sm text-text-2">
                  {amount(d.bond_unbonding)} UNB unbonding{unbondReady ? ", ready now." : `, free from epoch ${d.bond_unbond_epoch}.`}
                </p>
              )}

              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="secondary" onClick={() => setMove("bond")}>Post bond</Button>
                <Button size="sm" variant="secondary" onClick={() => setMove("unbond")} disabled={!(above > 0)}>Unbond</Button>
                {unbondReady && <Button size="sm" pending={act.busy === "unbonded"} onClick={() => act.run("unbonded", "unbond")}>Withdraw unbonded UNB</Button>}
              </div>
            </PanelBody>
          </Panel>
          <IdentityPanel settlement={d?.settlement ?? null} meta={d ? `Chain ${d.chain_id}, block ${count(d.block)}` : null} />
        </div>
      <Table
          title="Agent keys"
          count={count((agents.data ?? []).filter((a) => !a.revoked).length)}
          actions={<Button size="xs" variant="secondary" onClick={() => setNewKey(true)}>New agent key</Button>}
        >
          <TableHeader>
            <TableRow>
              <TableHead className="w-[30%]">Agent</TableHead>
              <TableHead className="text-end">Spent this epoch</TableHead>
              <TableHead className="text-end">Cap an epoch</TableHead>
              <TableHead className="text-end">Expires</TableHead>
              <TableHead className="text-end"><span className="sr-only">Revoke</span></TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {(agents.data ?? []).length === 0 ? (
              <TableRow><TableCell colSpan={5} className="type-body text-text-2">No agent keys yet. Give each agent its own, with a cap and an expiry.</TableCell></TableRow>
            ) : (
              (agents.data ?? []).map((a) => {
                const s = spend.data?.find((x) => x.index === a.index);
                return (
                  <TableRow key={a.index}>
                    <TableCell>
                      <div className="type-label text-text-1">{a.name}</div>
                      <div className="type-code-sm text-text-3">{short(a.address)}</div>
                    </TableCell>
                    <TableCell className="text-end data">{s ? `${amount(s.spent)} USDC` : <span className="text-text-3">None</span>}</TableCell>
                    <TableCell className="text-end data">{amount(a.cap_usdc, { decimals: 0 })} USDC</TableCell>
                    <TableCell className="text-end data">{a.revoked ? <Badge status="warn">Revoked</Badge> : date(a.expires)}</TableCell>
                    <TableCell className="text-end">{!a.revoked && <Button size="xs" variant="ghost" onClick={() => setRevoking(a)}>Revoke</Button>}</TableCell>
                  </TableRow>
                );
              })
            )}
          </TableBody>
        </Table>

        <DelegationPanel />
        <WalletNodes />
        <RecoveryPhrase onRestored={() => w.reload()} />
        <KeyBackup onRestored={() => w.reload()} />
      </Advanced>
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}

      {move && <MoveDialog move={move} wallet={d} onClose={() => setMove(null)} />}
      {pricing && d && <PricingDialog wallet={d} onClose={() => setPricing(false)} />}
      {newKey && <NewKeyDialog onClose={() => { setNewKey(false); agents.reload(); spend.reload(); }} />}
      <Dialog
        open={revoking != null}
        onOpenChange={(o) => !o && setRevoking(null)}
        title={`Revoke ${revoking?.name}'s key?`}
        description="Revoking is an on-chain write. What the key signed before still pays; nothing it signs after does, from the next epoch."
        footer={
          <>
            <Button variant="secondary" onClick={() => setRevoking(null)}>Keep the key</Button>
            <Button variant="destructive" pending={act.busy === "revoke"} onClick={async () => { await act.run("revoke", "agent_revoke", { index: revoking!.index }); setRevoking(null); agents.reload(); }}>
              Revoke {revoking?.name}'s key
            </Button>
          </>
        }
      />
    </>
  );
}

/** Why the money isn't up, in the chain's own terms: the devnet's local chain, or a live network's payments. */
function notUp(c: Parameters<typeof payments>[0]): string {
  if (isDevnet(c)) return c?.error ? `The local chain didn't start: ${c.error}` : "Starting the local chain…";
  switch (payments(c)) {
    case "not_open":
      return "Payments aren't open on this network yet. Your node still learns and calls routes for your agents; paid routes and earnings start once they are.";
    case "offline":
      return `Payments offline: ${c?.error ?? "the network doesn't answer"}. The node tries again by itself.`;
    default:
      return "Connecting to the network…";
  }
}

function Header({ actions }: { actions?: React.ReactNode }) {
  return (
    <PageHeader size="sm">
      <PageHeaderRow>
        <PageHeaderContent>
          <PageHeaderTitle className="max-sm:type-heading">Wallet</PageHeaderTitle>
          <PageHeaderDescription>Your agents pay detail fees in USDC from the deposit; what your routes earn is claimed, vests, and withdraws to your wallet in USDC. The bond is UNB.</PageHeaderDescription>
        </PageHeaderContent>
        {actions && <PageHeaderActions>{actions}</PageHeaderActions>}
      </PageHeaderRow>
    </PageHeader>
  );
}

/** Each move, the currency it moves and the command that makes it. */
const MOVES: Record<Exclude<Move, null>, { title: string; description: string; cmd: string; button: string; unit: "USDC" | "UNB" }> = {
  faucet: { title: "Get test USDC and UNB", description: "The local chain's faucets mint this much test USDC and test UNB into your wallet. On a live network, USDC comes from its faucet and UNB through the pool.", cmd: "faucet", button: "Mint test tokens", unit: "USDC" },
  deposit: { title: "Add to your agents' deposit", description: "Moves USDC from your wallet into the Settlement contract, where your agents' payments are drawn.", cmd: "deposit", button: "Add to deposit", unit: "USDC" },
  withdraw: { title: "Ask to withdraw", description: "The amount leaves the deposit two epochs from now. Until then it still backs what your agents signed.", cmd: "request_withdraw", button: "Ask to withdraw", unit: "USDC" },
  bond: { title: "Post UNB to the bond", description: "One bond per wallet stands behind every entry you list and route you serve. It is refundable and earns nothing by itself; a full bond stops claims being withheld into it.", cmd: "post_bond", button: "Post bond", unit: "UNB" },
  unbond: { title: "Unbond UNB", description: "Only bond above the target can leave; it comes back after the unbonding period of 30 epochs.", cmd: "request_unbond", button: "Unbond", unit: "UNB" },
};

/** What a move can take at most: the wallet's USDC for a deposit, its UNB for the bond, the deposit, the bond above target. */
function maxOf(move: Exclude<Move, null>, w: WalletData | null): number | undefined {
  if (!w) return undefined;
  switch (move) {
    case "deposit":
      return w.held;
    case "bond":
      return w.unb_held;
    case "withdraw":
      return w.deposit;
    case "unbond":
      return Math.max(0, w.bond_filled - w.bond_target);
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
      <Field label="Amount" suffix={move === "faucet" ? "of each" : m.unit} inputMode="decimal" value={value} onChange={(e) => setValue(e.target.value)} hint={max != null ? `${amount(max)} ${m.unit} available.` : undefined} />
      {tooMuch && <p className="type-body text-fail-text">That's more than you have.</p>}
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
      description="Agents pay this fee per detail fetch that passes, on every route your node lists. 55% comes to you, 30% to the site, 5% to the nodes that serve it, 5% to the platform and 5% is burned."
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={!(n > 0) || badBounds} pending={act.busy === "price"} onClick={save}>Save price</Button>
        </>
      }
    >
      <Field label="Detail fee per fetch" suffix="USDC" inputMode="decimal" value={fee} onChange={(e) => setFee(e.target.value)} hint={n > 0 ? `You earn ${amount(n * 0.55, { decimals: 4 })} USDC each time an agent's fetch passes. A failed call is never charged.` : "Set a fee above zero."} />
      <div className="flex items-start justify-between gap-4">
        <div className="flex flex-col gap-0.5">
          <span className="type-label font-medium text-text-1">Adjust with demand</span>
          <span className="type-body-sm text-text-2">Once an epoch: up a tenth when more paid fetches came than the epoch before, down when fewer or none, never past your bounds.</span>
        </div>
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

/** US-004: a key per agent, its cap and expiry set on the chain. The setup string is shown once. */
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
      <Dialog open onOpenChange={(o) => !o && onClose()} title={`${name}'s key is ready`} description="Give the agent this setup once. It won't be shown again; a lost one means a new key." footer={<Button onClick={onClose}>Done</Button>}>
        <pre className="overflow-x-auto rounded-md bg-well p-3 type-code text-text-1 whitespace-pre-wrap break-all">{setup}</pre>
        <CopyButton value={setup} label="setup string" showLabel />
        <p className="type-body-sm text-text-2">The agent then says what it wants and the node does it, learning routes as it goes: tools unbrowse_do, unbrowse_browse, unbrowse_search and unbrowse_call.</p>
      </Dialog>
    );
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="New agent key"
      description="Derived from your root key; the agent never sees the root key. Its cap and expiry are set on the chain, which enforces them too."
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button disabled={!name.trim()} pending={act.busy === "create"} onClick={create}>Create key</Button>
        </>
      }
    >
      <Field label="Agent name" placeholder="Claude Code" value={name} onChange={(e) => setName(e.target.value)} />
      <Field label="Cap an epoch" suffix="USDC" inputMode="decimal" value={cap} onChange={(e) => setCap(e.target.value)} hint="Spending past it is refused before signing and again by the contract." />
      <Field label="Expires after" suffix="days" inputMode="numeric" value={days} onChange={(e) => setDays(e.target.value)} />
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/**
 * The root key as 24 words. The words live in this component's state only while shown: hiding them or leaving the
 * screen drops them, and nothing caches them.
 */
function RecoveryPhrase({ onRestored }: { onRestored: () => void }) {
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
        <p className="type-body text-text-2">
          These 24 words are this node's root key. Your wallet, every agent key and every derived password are made from it, and your Keychain holds the only copy. Write them down and keep them off this machine: anyone with them has all of it. They bring back this node's key; another wallet reading them shows a different address.
        </p>
        {words && (
          <ol className="grid grid-cols-2 gap-x-4 gap-y-1 rounded-lg bg-well p-3 sm:grid-cols-4">
            {words.map((w, i) => (
              <li key={i} className="type-code-sm text-text-1 select-all"><span className="text-text-3">{i + 1}.</span> {w}</li>
            ))}
          </ol>
        )}
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" pending={busy} onClick={show}>{words ? "Hide recovery phrase" : "Show recovery phrase"}</Button>
          <Button size="sm" variant="ghost" onClick={() => { setWords(null); setRestoring(true); }}>Restore from phrase</Button>
        </div>
        {error && <p className="type-body text-fail-text">{error}</p>}
      </PanelBody>
      {restoring && <RestoreDialog onClose={(done) => { setRestoring(false); if (done) onRestored(); }} />}
    </Panel>
  );
}

/** The bond, said plainly (spec §74.3: the bond is the UNB a listing wallet locks behind its identity). */
export function BondExplained() {
  return (
    <ul className="flex list-disc flex-col gap-1 ps-5 type-body-sm text-text-2">
      <li>Your bond is UNB locked behind your identity. It is what a fraud proof takes, and the only thing it takes.</li>
      <li>You post nothing up front. Until the bond is full, up to half of each payout buys UNB for it; after that you're paid in full.</li>
      <li>It comes back 30 days after you stop listing. Its value moves with UNB's price.</li>
      <li>Wrong data, downtime or a broken route never cost your bond. They cost you picks and ratings.</li>
    </ul>
  );
}

/** The four places earnings come from, each with what is vesting, withdrawable, held and still to collect. */
const SOURCES: { key: keyof Pick<Earnings, "routes" | "serving" | "verifying" | "delegating">; label: string; said: string; always?: boolean }[] = [
  { key: "routes", label: "From your routes", said: "55% of each paid fetch of a route you learned, less the 30% of that its verifiers share", always: true },
  { key: "verifying", label: "From verifying", said: "Your share of the routes' pools your stake checks, by stake", always: true },
  { key: "delegating", label: "From delegating", said: "What your delegations earned, after each verifier's commission" },
  { key: "serving", label: "From serving", said: "Your share of the 5% for serving a route's recipe" },
];

/**
 * Earnings by where they came from (the owner, 1 Nov 2026): your own routes, verifying and delegating, each apart, with
 * what is vesting, ready to withdraw, held with stake a fraud proof froze, and still to collect. Read from the chain
 * (`earnings`), exact to the unit.
 */
function EarningsPanel() {
  const e = useLive<Earnings>("earnings", undefined, 30000);
  const act = useAction();
  const d = e.data;
  const shown = SOURCES.filter((s) => s.always || (d && (d[s.key].earned > 0 || d[s.key].uncollected > 0)));
  const toCollect = d ? d.verifying.uncollected + d.delegating.uncollected : 0;
  const usdc = (v: number) => (v > 0 ? amount(v, { decimals: 5 }) : "0");
  const rows = (key: string, l: EarningsLine): [string, number][] => [
    ["Vesting", l.vesting],
    ["Ready to withdraw", l.withdrawable],
    ["Withdrawn", l.withdrawn],
    ["Into your bond", l.to_bond],
    ...(key === "verifying" || key === "delegating" ? ([["To collect", l.uncollected], ["Held", l.held]] as [string, number][]) : []),
  ];
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Earnings</PanelTitle>
        {d && <PanelMeta>{usdc(d.withdrawable)} USDC ready, {usdc(d.vesting)} vesting</PanelMeta>}
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <div className="grid gap-3 md:grid-cols-3">
          {shown.map(({ key, label, said }) => {
            const l = d?.[key];
            return (
              <div key={key} className="flex flex-col gap-2 rounded-md bg-well p-3">
                <div>
                  <div className="type-label font-medium text-text-1">{label}</div>
                  <div className="type-body-sm text-text-2">{said}</div>
                </div>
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
        <p className="type-body-sm text-text-2">
          In USDC. Every payout vests for 14 days before you can withdraw it, so a fraud proof can still reach a recent one. Until your bond is full, up to half
          goes into it as UNB. Verifying and delegating earnings wait in their pools until you collect them. Held is what your stake earned while a fraud vote
          runs on a route you back: paid back if the vote spares you.
        </p>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" disabled={!(toCollect > 0)} pending={act.busy === "collect"} onClick={() => act.run("collect", "collect_earnings").then(() => e.reload())}>
            {toCollect > 0 ? `Collect ${usdc(toCollect)} USDC` : "Nothing to collect"}
          </Button>
          <Button size="sm" disabled={!(d && d.withdrawable > 0)} pending={act.busy === "vested"} onClick={() => act.run("vested", "withdraw_vested").then(() => e.reload())}>Withdraw ready</Button>
        </div>
        {(e.error || act.error) && <p className="type-body text-fail-text">{e.error ?? act.error}</p>}
      </PanelBody>
    </Panel>
  );
}

/** Delegating, explained where it is done: UNB lent to a verifier counts in its bond and shares its route fees. */
function DelegationPanel() {
  const [open, setOpen] = useState(false);
  const [wallet, setWallet] = useState("");
  const [amt, setAmt] = useState("");
  const act = useAction();
  const ok = /^0x[0-9a-fA-F]{40}$/.test(wallet.trim()) && Number(amt) > 0;
  return (
    <Panel>
      <PanelHeader>
        <PanelTitle>Delegate to a verifier</PanelTitle>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <ul className="flex list-disc flex-col gap-1 ps-5 type-body-sm text-text-2">
          <li>Delegate UNB to a verifier and it counts in that verifier's bond, so it can stake more on the routes it checks.</li>
          <li>You share its route fees after its commission, the cut it keeps of its delegators' part. A change of commission waits 30 days.</li>
          <li>You share its risk too: a fraud proof that takes its stake takes delegated UNB with it, in proportion.</li>
          <li>Taking it back waits 30 days. Holding UNB alone earns nothing.</li>
        </ul>
        <div>
          <Button size="sm" variant="secondary" onClick={() => setOpen(true)}>Delegate</Button>
        </div>
      </PanelBody>
      <Dialog
        open={open}
        onOpenChange={(o) => !o && setOpen(false)}
        title="Delegate UNB to a verifier"
        description="The UNB leaves your bond for the verifier's. You earn its route fees after its commission, and share its risk."
        footer={
          <>
            <Button variant="secondary" onClick={() => setOpen(false)}>Cancel</Button>
            <Button disabled={!ok} pending={act.busy === "delegate"} onClick={async () => { if (await act.run("delegate", "delegate", { wallet: wallet.trim(), amount: Number(amt) })) setOpen(false); }}>Delegate</Button>
          </>
        }
      >
        <Field label="The verifier's wallet" autoComplete="off" spellCheck={false} value={wallet} onChange={(e) => setWallet(e.target.value)} />
        <Field label="Amount" suffix="UNB" inputMode="numeric" value={amt} onChange={(e) => setAmt(e.target.value)} />
        {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      </Dialog>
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
  if (!by) return null;
  return (
    <Status status="warn">
      Your wallet's grant to this node's agents runs out on {date(by)}. After that they pay from this node's own deposit.{" "}
      {sent ? (sent.opened ? "Renew it in the page that opened in your browser." : `Open ${sent.url} to renew it.`) : (
        <Button size="xs" pending={act.busy === "renew"} onClick={async () => setSent((await act.run<WalletRenew>("renew", "wallet_renew")) ?? null)}>Renew</Button>
      )}
    </Status>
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
        <PanelTitle>Your wallet's nodes</PanelTitle>
        {n && <PanelMeta>{amount(n.deposit_usdc)} USDC in your wallet's deposit</PanelMeta>}
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-2">
          Every node you sign in with this wallet can pay from your wallet's one deposit, each with its own key and cap, once your wallet grants that key. Each node still lists and earns under its own identity.
        </p>
        {n && n.keys.length > 0 && (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Key</TableHead>
                <TableHead>Node</TableHead>
                <TableHead className="text-end">This epoch</TableHead>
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
            <p className="type-body text-text-1">To pay from your wallet's deposit, grant this node's keys from your wallet {short(g.wallet)}: in one step in your browser, or send these yourself.</p>
            <div>
              <Button size="sm" pending={act.busy === "grant"} onClick={() => act.run("grant", "wallet_renew")}>Grant in my browser</Button>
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
function KeyBackup({ onRestored }: { onRestored: () => void }) {
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  const [saved, setSaved] = useState<string | null>(null);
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
      setSaved(b.address);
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
        <PanelTitle>Back up this node's key</PanelTitle>
      </PanelHeader>
      <PanelBody className="gap-3 p-4">
        <p className="type-body text-text-2">
          An encrypted file of this node's key: its wallet, with the identity, deposit, bond and earnings on it. Choose a passphrase of 10 characters or more; the file is no use without it, and nobody can recover a forgotten one. Keep the file off this machine. It opens in any wallet that imports a keystore file, and restores this node on a new machine.
        </p>
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Passphrase" type="password" autoComplete="new-password" value={pass} onChange={(e) => setPass(e.target.value)} hint={pass && pass.length < 10 ? "At least 10 characters" : undefined} />
          <Field label="The passphrase again" type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} hint={again && again !== pass ? "Not the same passphrase" : undefined} />
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" pending={busy} disabled={!ok} onClick={exportIt}>Export backup</Button>
          <Button size="sm" variant="ghost" onClick={() => setRestoring(true)}>Restore from a backup</Button>
        </div>
        {saved && <p className="type-body text-text-1">Saved a backup of {saved} to your downloads.</p>}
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
      onOpenChange={(o) => !o && onClose(done != null)}
      title="Restore from a backup"
      description="Restoring replaces this node's key with the one in the file. The current key is kept, not deleted. Sign in again after: a sign-in names the key it was made for."
      footer={
        done ? (
          <Button onClick={() => onClose(true)}>Done</Button>
        ) : (
          <>
            <Button variant="secondary" onClick={() => onClose(false)}>Cancel</Button>
            <Button pending={busy} onClick={restore} disabled={!backup || !pass}>Restore this key</Button>
          </>
        )
      }
    >
      {!done && (
        <>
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
      onOpenChange={(o) => !o && onClose(done != null)}
      title="Restore from a recovery phrase"
      description="Restoring replaces this node's key. The current key is kept in your Keychain, not deleted."
      footer={
        done ? (
          <Button onClick={() => onClose(true)}>Done</Button>
        ) : (
          <>
            <Button variant="secondary" onClick={() => onClose(false)}>Cancel</Button>
            <Button pending={busy} onClick={restore} disabled={n !== 24}>Restore this key</Button>
          </>
        )
      }
    >
      {!done && <Field label="Your 24 words" autoComplete="off" spellCheck={false} value={words} onChange={(e) => setWords(e.target.value)} hint={`${n} of 24 words`} />}
      {done && (
        <p className="type-body text-text-1">
          {done.previous ? `Restored ${done.address}. The key for ${done.previous} is kept in your Keychain.` : `That's this node's key already: ${done.address}.`}
        </p>
      )}
      {error && <p className="type-body text-fail-text">{error}</p>}
    </Dialog>
  );
}
