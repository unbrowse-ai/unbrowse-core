import { useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { Chart } from "@/components/quartz/ui/chart";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Progress } from "@/components/quartz/ui/progress";
import { Stat, StatDescription, StatGroup, StatLabel, StatUnit, StatValue } from "@/components/quartz/ui/stat";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { Agent, AgentSpend, Restored, Wallet as WalletData } from "../core";
import { call } from "../core";
import { useAction, useLive, useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { count, date, duration, short, unb } from "../lib/money";

type Move = "faucet" | "deposit" | "withdraw" | "pledge" | "unpledge" | null;

export function Wallet() {
  const node = useNode();
  const w = useLive<WalletData>("wallet", undefined, 10000);
  const agents = useLive<Agent[]>("agents_list");
  const spend = useLive<AgentSpend[]>("agents_spend", undefined, 10000);
  const act = useAction();
  const [move, setMove] = useState<Move>(null);
  const [newKey, setNewKey] = useState(false);
  const [revoking, setRevoking] = useState<Agent | null>(null);
  const d = w.data;

  if (!node.chain.data?.up) {
    return (
      <>
        <Header />
        <p className="type-body text-text-2">{node.chain.data?.error ? `The local chain didn't start: ${node.chain.data.error}` : "Starting the local chain…"}</p>
        <RecoveryPhrase onRestored={() => w.reload()} />
      </>
    );
  }

  const withdrawReady = d && d.pending_withdrawal > 0 && d.epoch >= d.withdraw_epoch;
  const unpledgeReady = d && d.unpledging > 0 && d.epoch >= d.unpledge_epoch;
  const days = (d?.earned.by_day ?? []).map(([day, v]) => ({ day: new Date(day * 86400 * 1000).toLocaleDateString("en-GB", { day: "numeric", month: "short" }), earned: Math.round(v * 1000) / 1000 }));

  return (
    <>
      <Header
        actions={
          <>
            <Button variant="secondary" onClick={() => setMove("faucet")}>Get test UNB</Button>
            <Button onClick={() => setMove("deposit")}>Add to deposit</Button>
          </>
        }
      />
      {w.error && <p className="type-body text-fail-text">{w.error}</p>}

      <div className="grid gap-4 lg:grid-cols-[minmax(0,2fr)_minmax(0,3fr)]">
        <StatGroup>
          <Stat size="lg" kind="run">
            <StatLabel>Deposit for your agents</StatLabel>
            <StatValue>
              {unb(d?.deposit ?? 0)}
              <StatUnit>UNB</StatUnit>
            </StatValue>
            <StatDescription>
              {d?.pending_withdrawal ? `${unb(d.pending_withdrawal)} leaving${withdrawReady ? ", ready now" : ` from epoch ${d.withdraw_epoch}`}` : "Agents pay detail fees from here"}
            </StatDescription>
          </Stat>
        </StatGroup>
        <StatGroup>
          <Stat>
            <StatLabel>In your wallet</StatLabel>
            <StatValue>
              {unb(d?.held ?? 0)}
              <StatUnit>UNB</StatUnit>
            </StatValue>
            <StatDescription>Earnings land here when claimed</StatDescription>
          </Stat>
          <Stat>
            <StatLabel>Earned, all time</StatLabel>
            <StatValue>
              {unb((d?.earned.entries ?? 0) + (d?.earned.holding ?? 0))}
              <StatUnit>UNB</StatUnit>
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
            <PanelMeta>From the chain's claims</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            {days.length ? (
              <Chart type="bar" frame="none" label="UNB earned per day from claimed receipts" data={days} xKey="day" config={{ earned: { label: "Earned (UNB)", kind: "run" } }} height={140} />
            ) : (
              <p className="type-body text-text-2">Nothing earned yet. List a route on My routes; each paid fetch an agent makes pays you 60% of its fee.</p>
            )}
            <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1.5 type-label">
              <dt className="text-text-2">As contributor (60% of each fee)</dt>
              <dd className="text-end text-text-1 data">{unb(d?.earned.entries ?? 0, { decimals: 3 })}</dd>
              <dt className="text-text-2">As holder (your share of 10%)</dt>
              <dd className="text-end text-text-1 data">{unb(d?.earned.holding ?? 0, { decimals: 3 })}</dd>
            </dl>
            <div className="flex items-center justify-between gap-3">
              <span className="type-body-sm text-text-2">The node claims passed receipts every minute.</span>
              <Button size="sm" variant="secondary" pending={act.busy === "claim"} onClick={() => act.run("claim", "claim_now")}>Claim now</Button>
            </div>
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>Pledges</PanelTitle>
            <PanelMeta>{unb(d?.p_list ?? 1000, { decimals: 0 })} a listing, {unb(d?.p_hold ?? 100, { decimals: 0 })} a held route</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            <Progress mode="meter" value={d?.locked ?? 0} max={Math.max(d?.pledged ?? 0, 1)} warnAt={0.9} aria-label="Pledged UNB in use" />
            <p className="type-body text-text-1 data">
              {unb(d?.locked ?? 0, { decimals: 0 })} of {unb(d?.pledged ?? 0, { decimals: 0 })} UNB in use. Room for {Math.floor((d?.free ?? 0) / (d?.p_list ?? 1000))} more listings or {Math.floor((d?.free ?? 0) / (d?.p_hold ?? 100))} held routes.
            </p>
            {d && d.unpledging > 0 && (
              <p className="type-body-sm text-text-2">
                {unb(d.unpledging)} UNB unpledging{unpledgeReady ? ", ready now." : `, free from epoch ${d.unpledge_epoch}.`}
              </p>
            )}
            <p className="type-body-sm text-text-2">Pledges let your node list and hold. They never raise what it earns or where it ranks; calling routes needs none.</p>
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="secondary" onClick={() => setMove("pledge")}>Pledge</Button>
              <Button size="sm" variant="secondary" onClick={() => setMove("unpledge")} disabled={!d?.free}>Unpledge</Button>
              {unpledgeReady && <Button size="sm" pending={act.busy === "unpledged"} onClick={() => act.run("unpledged", "unpledge")}>Release unpledged UNB</Button>}
            </div>
          </PanelBody>
        </Panel>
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
            <TableHead>Asks you above</TableHead>
            <TableHead className="text-end">Expires</TableHead>
            <TableHead className="text-end"><span className="sr-only">Revoke</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {(agents.data ?? []).length === 0 ? (
            <TableRow><TableCell colSpan={6} className="type-body text-text-2">No agent keys yet. Give each agent its own, with a cap and an expiry.</TableCell></TableRow>
          ) : (
            (agents.data ?? []).map((a) => {
              const s = spend.data?.find((x) => x.index === a.index);
              return (
                <TableRow key={a.index}>
                  <TableCell>
                    <div className="type-label text-text-1">{a.name}</div>
                    <div className="type-code-sm text-text-3">{short(a.address)}</div>
                  </TableCell>
                  <TableCell className="text-end data">{s ? `${unb(s.spent)} UNB` : <span className="text-text-3">None</span>}</TableCell>
                  <TableCell className="text-end data">{unb(a.cap_unb, { decimals: 0 })} UNB</TableCell>
                  <TableCell className="type-label text-text-2">{a.approval_usd > 0 ? `$${a.approval_usd} a payment` : "Every payment"}</TableCell>
                  <TableCell className="text-end data">{a.revoked ? <Badge status="warn">Revoked</Badge> : date(a.expires)}</TableCell>
                  <TableCell className="text-end">{!a.revoked && <Button size="xs" variant="ghost" onClick={() => setRevoking(a)}>Revoke</Button>}</TableCell>
                </TableRow>
              );
            })
          )}
        </TableBody>
      </Table>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Withdraw from the deposit</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            <p className="type-body text-text-2">A withdrawal completes two epochs after you ask, so no agent's payment can be left without funds.</p>
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="secondary" onClick={() => setMove("withdraw")} disabled={!d?.deposit}>Ask to withdraw</Button>
              {withdrawReady && <Button size="sm" pending={act.busy === "withdraw"} onClick={() => act.run("withdraw", "withdraw")}>Complete withdrawal</Button>}
              {node.info.dev && <Button size="sm" variant="ghost" pending={act.busy === "day"} onClick={() => act.run("day", "advance_day").then(() => w.reload())}>Advance a day (devnet)</Button>}
            </div>
          </PanelBody>
        </Panel>
        <Panel>
          <PanelHeader>
            <PanelTitle>Identity</PanelTitle>
            <PanelMeta>Chain {d?.chain_id}, block {count(d?.block ?? 0)}</PanelMeta>
          </PanelHeader>
          <PanelBody>
            <ItemGroup>
              <Item>
                <ItemContent>
                  <ItemTitle>Your wallet</ItemTitle>
                  <ItemDescription className="font-mono">{d?.address}</ItemDescription>
                </ItemContent>
                <ItemActions>{d && <CopyButton value={d.address} label="wallet address" />}</ItemActions>
              </Item>
              <Item>
                <ItemContent>
                  <ItemTitle>Settlement contract</ItemTitle>
                  <ItemDescription className="font-mono">{d?.settlement}</ItemDescription>
                </ItemContent>
              </Item>
            </ItemGroup>
          </PanelBody>
        </Panel>
      </div>
      <RecoveryPhrase onRestored={() => w.reload()} />
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}

      {move && <MoveDialog move={move} wallet={d} onClose={() => setMove(null)} />}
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

function Header({ actions }: { actions?: React.ReactNode }) {
  return (
    <PageHeader size="sm">
      <PageHeaderRow>
        <PageHeaderContent>
          <PageHeaderTitle className="max-sm:type-heading">Wallet</PageHeaderTitle>
          <PageHeaderDescription>Your agents pay detail fees from the deposit; what your routes earn is claimed into your wallet. All in test UNB on the local chain.</PageHeaderDescription>
        </PageHeaderContent>
        {actions && <PageHeaderActions>{actions}</PageHeaderActions>}
      </PageHeaderRow>
    </PageHeader>
  );
}

const MOVES: Record<Exclude<Move, null>, { title: string; description: string; cmd: string; button: string }> = {
  faucet: { title: "Get test UNB", description: "The local chain's faucet mints test UNB into your wallet. On Arc, the node buys UNB through the pool from your dollar balance instead.", cmd: "faucet", button: "Mint test UNB" },
  deposit: { title: "Add to your agents' deposit", description: "Moves UNB from your wallet into the Settlement contract, where your agents' payments are drawn.", cmd: "deposit", button: "Add to deposit" },
  withdraw: { title: "Ask to withdraw", description: "The amount leaves the deposit two epochs from now. Until then it still backs what your agents signed.", cmd: "request_withdraw", button: "Ask to withdraw" },
  pledge: { title: "Pledge UNB", description: "Pledged UNB backs listings (1,000 each) and held routes (100 each). It is refundable and earns nothing by itself.", cmd: "pledge", button: "Pledge" },
  unpledge: { title: "Unpledge UNB", description: "Only free pledged UNB can leave; it comes back after the unbonding period.", cmd: "request_unpledge", button: "Unpledge" },
};

function MoveDialog({ move, wallet, onClose }: { move: Exclude<Move, null>; wallet: WalletData | null; onClose: () => void }) {
  const m = MOVES[move];
  const max = move === "deposit" || move === "pledge" ? wallet?.held : move === "withdraw" ? wallet?.deposit : move === "unpledge" ? wallet?.free : undefined;
  const [amount, setAmount] = useState(move === "faucet" ? "50000" : max ? String(Math.floor(Math.min(max, move === "pledge" ? 2000 : max))) : "");
  const act = useAction();
  const n = Number(amount);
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
      <Field label="Amount" suffix="UNB" inputMode="decimal" value={amount} onChange={(e) => setAmount(e.target.value)} hint={max != null ? `${unb(max)} UNB available.` : undefined} />
      {tooMuch && <p className="type-body text-fail-text">That's more than you have.</p>}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Dialog>
  );
}

/** US-004: a key per agent, its cap and expiry set on the chain. The setup string is shown once. */
function NewKeyDialog({ onClose }: { onClose: () => void }) {
  const [name, setName] = useState("");
  const [cap, setCap] = useState("100");
  const [days, setDays] = useState("30");
  const [ask, setAsk] = useState("25");
  const [setup, setSetup] = useState<string | null>(null);
  const act = useAction();
  async function create() {
    const r = await act.run<{ agent: Agent; setup: string }>("create", "agent_create", { name, capUnb: Number(cap), days: Number(days), approvalUsd: Number(ask) });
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
      <Field label="Cap an epoch" suffix="UNB" inputMode="decimal" value={cap} onChange={(e) => setCap(e.target.value)} hint="Spending past it is refused before signing and again by the contract." />
      <Field label="Expires after" suffix="days" inputMode="numeric" value={days} onChange={(e) => setDays(e.target.value)} />
      <Field label="Ask me for payments above" suffix="USD" inputMode="decimal" value={ask} onChange={(e) => setAsk(e.target.value)} hint="Bigger payments wait up to five minutes for you in this window; no answer declines them." />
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
