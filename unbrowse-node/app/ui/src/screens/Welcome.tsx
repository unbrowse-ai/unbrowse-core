import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Checkbox } from "@/components/quartz/ui/checkbox";
import { Status } from "@/components/quartz/ui/status";
import { PRIVACY_URL, TERMS_URL, TERMS_VERSION, type Funding, type LinkStart, type OwnerLink } from "../core";
import { useAction, useLive, useNode } from "../node";
import { cityMap } from "../parts/art";
import { Address } from "../parts/Address";
import { Advanced } from "../parts/Advanced";
import { Mark, Uni } from "../parts/Uni";

/**
 * First run (US-001, US-028). The left half is the film's city from above at night: every building's side door with
 * Uni's chalk U, the routes linking them. The right half is the setup, on the paper the rest of the app sits on.
 */
export function Welcome({ onDone }: { onDone: () => void }) {
  const node = useNode();
  const id = node.identity;
  const settings = node.settings.data;
  const acknowledged = settings?.terms_accepted === TERMS_VERSION;
  const [stayOff, setStayOff] = useState(settings?.peer_network === false);
  const [saving, setSaving] = useState<string | null>(null);

  // The node joins the peer network unless the owner keeps it off here (or later in Settings); opening the node records
  // which version of the terms it was shown, so a new version is shown once.
  const open = async () => {
    if (settings && (!acknowledged || (settings.peer_network !== false) === stayOff)) {
      setSaving("");
      try {
        await node.saveSettings({ ...settings, terms_accepted: TERMS_VERSION, peer_network: !stayOff });
      } catch (e) {
        setSaving(String(e));
        return;
      }
    }
    onDone();
  };

  return (
    <div className="app-frame grid min-h-dvh md:grid-cols-[minmax(0,5fr)_minmax(0,6fr)]">
      <section data-theme="dark" className="relative flex min-h-80 flex-col justify-end overflow-hidden bg-page p-6 md:p-10">
        <img src={cityMap} alt="The city at night from above: each building's side door marked with a chalk U, routes of light between them" className="absolute inset-0 size-full object-cover" />
        <div className="relative flex items-end gap-4">
          <Uni mood="determined" className="w-24 shrink-0 md:w-32" />
          <p className="max-w-80 rounded-xl bg-page/90 p-4 type-heading-sm text-text-1">Every site, as an API your agent can call.</p>
        </div>
      </section>

      <main className="flex flex-col gap-8 px-(--gutter-sm) py-8 sm:px-(--gutter) md:px-12 md:py-14">
        <div className="flex items-center gap-2">
          <Mark className="w-7" />
          <span className="type-heading-sm text-text-1">Unbrowse</span>
        </div>
        <div className="flex flex-col gap-2">
          <h1 className="type-heading-lg tracking-heading text-text-1 max-sm:type-heading">Your node is ready</h1>
          <p className="max-w-(--measure) type-body-lg text-text-2">
            It learns your own routes from your browsing, and your agents call them as APIs. Three steps, each only when you want it.
          </p>
        </div>

        <ol className="flex max-w-(--measure) flex-col gap-6">
          <Step n="1. On this Mac" status="ok" word="Ready">
            <p className="type-body text-text-2">
              Your agents call the routes your node learns through the CLI, the SDK and MCP. Nothing leaves this machine, and no wallet, USDC or account is
              needed. Your first agent key is made: <code className="type-code-sm text-text-1">unb connect</code> adds this node to Claude Code.
            </p>
          </Step>
          <SignIn />
          <Step n="3. Verify routes, earn their fees" status={settings?.auto_stake_unb ? "ok" : "idle"} word={settings?.auto_stake_unb ? "On" : "Off"}>
            <p className="type-body text-text-2">
              One switch in Settings, "Earn from routes I use": your node backs the routes your agents rely on and earns a share of their fees. It puts part of
              your bond at risk, which Settings spells out before you turn it on.
            </p>
          </Step>
        </ol>

        <Advanced description="Your node's key, chain and sponsored start">
          <ol className="flex max-w-(--measure) flex-col gap-6">
            <Step n="Node key" status={id.error ? "fail" : id.data ? "ok" : "running"} word={id.error ? "Failed" : id.data ? "Created" : "Creating"}>
              {id.error ? (
                <p className="type-body text-fail-text">The Keychain refused the key: {id.error}</p>
              ) : (
                <p className="type-body text-text-2">
                  A key made on this Mac and kept in its Keychain. It signs what the node does and pays its gas; its address is{" "}
                  {id.data ? <code className="type-code-sm text-text-1">{id.data.address.slice(0, 6)}…{id.data.address.slice(-4)}</code> : "being made"}.
                </p>
              )}
            </Step>
            <StartFunds />
            <Step n="Backup key" status="idle" word="Not built yet">
              <p className="type-body text-text-2">Your root key lives in this Mac's Keychain. Exporting it as a backup key, shown once in a system dialog, comes next; until then, keep this Mac's Keychain backed up.</p>
            </Step>
            <Step n="Local chain" status={node.chain.data?.up ? "ok" : node.chain.data?.error ? "fail" : "running"} word={node.chain.data?.up ? "Running" : node.chain.data?.error ? "Failed" : "Starting"}>
              <p className="type-body text-text-2">
                {node.chain.data?.error
                  ? `The test chain didn't start: ${node.chain.data.error}`
                  : "A test chain on this Mac with the Settlement contract deployed. Get test USDC and UNB from its faucets on Wallet; Arc testnet is the same contracts at another address."}
              </p>
            </Step>
          </ol>
        </Advanced>

        <div className="flex max-w-(--measure) flex-col gap-3">
          <p className="type-body text-text-2">
            Once you sign in, your node joins the network, under the{" "}
            <a className="text-text-1 underline" href={TERMS_URL} target="_blank" rel="noreferrer">Terms of Service</a> and{" "}
            <a className="text-text-1 underline" href={PRIVACY_URL} target="_blank" rel="noreferrer">Privacy Policy</a>. Routes go
            straight between nodes run by other people; what your node shares, serves and calls is your responsibility, not
            Unbrowse's.
          </p>
          <label className="flex items-start gap-3 type-body text-text-2">
            <Checkbox className="mt-1" checked={stayOff} onCheckedChange={(v) => setStayOff(v === true)} />
            <span>Keep my node off the network even after I sign in. It still learns and calls routes for your agents; you can join later in Settings.</span>
          </label>
        </div>
        {saving ? <p className="type-body-sm text-fail-text">Saving failed: {saving}</p> : null}

        <div className="flex flex-wrap items-center gap-3">
          <Button size="lg" disabled={saving === "" || !settings} onClick={open}>Open my node</Button>
          <span className="type-body-sm text-text-2">Next: run <code className="type-code-sm text-text-1">unb connect</code>; your agent learns the routes it needs.</span>
        </div>
      </main>
    </div>
  );
}

/** Step 2 (R1.35): the owner signs in with Privy in their own browser, or with a wallet of their own; the wallet signs once
 *  to say this node is theirs. From then on the node registers its identity and grants its agents' keys by itself, and
 *  lists the routes it learns by default, after showing which. Routes learned before stay on this Mac. */
function SignIn() {
  const link = useLive<OwnerLink>("link_status");
  const act = useAction();
  const [started, setStarted] = useState<LinkStart | null>(null);
  const l = link.data;
  const start = async () => {
    const r = await act.run<LinkStart>("start", "link_start");
    if (r) setStarted(r);
    link.reload();
  };
  const error = act.error ?? l?.error;

  if (l?.owner) {
    return (
      <Step n="2. On the network" status="ok" word="Signed in">
        <p className="type-body text-text-2">
          Your wallet owns this node. Routes it learns from now on are shared once they have proved themselves, and earn USDC when other agents use them;
          the ones it learned before you signed in stay on this Mac. My routes shows which it will share, and you can keep any of them private.
        </p>
        <p className="type-body text-text-2">
          Earning needs nothing up front: until your bond is full, up to half of each payout fills it in UNB, and the rest is paid in USDC to this wallet.
        </p>
        <Address address={l.owner} label="owner wallet" full />
      </Step>
    );
  }
  return (
    <Step n="2. Sign in to the network" status={l?.waiting ? "running" : error ? "fail" : "idle"} word={l?.waiting ? "Waiting for you" : error ? "Failed" : "Not signed in"}>
      {l?.waiting ? (
        <p className="type-body text-text-2">
          Finish signing in in your browser, then sign the message that names this node.
          {started && !started.opened && <> The browser didn't open: go to <code className="type-code-sm break-all text-text-1">{started.url}</code></>}
        </p>
      ) : (
        <p className="type-body text-text-2">
          To use other people's routes and earn from yours, sign in with email or Google in your browser. Privy makes you a wallet only you control, and it
          signs once to say this node is yours; your node sets up the rest. Prices are in dollars, paid in USDC. To use a wallet of your own instead, run{" "}
          <code className="type-code-sm text-text-1">unbrowse-node sign-in --wallet &lt;address&gt;</code>.
        </p>
      )}
      {error && <p className="type-body text-fail-text">{error}</p>}
      <div>
        <Button variant="secondary" onClick={start} pending={act.busy !== null}>
          {l?.waiting ? "Open the sign-in again" : "Sign in"}
        </Button>
      </div>
    </Step>
  );
}

/** On a live chain where the node's key can't pay its gas: the same sign-in, signing the owner up with the site's
 *  sponsor. The sponsor pays the gas of the node's first three writes (its identity, its metadata, its first deposit,
 *  made from USDC the owner sends it). Everything after the three writes is the node's own gas. No USDC is sent to the
 *  owner. */
function StartFunds() {
  const funding = useLive<Funding>("funding", undefined, 10000);
  const link = useLive<OwnerLink>("link_status");
  const act = useAction();
  const [started, setStarted] = useState<LinkStart | null>(null);
  const f = funding.data;
  const funds = link.data?.funds;
  const on = funds === "arrived" || f?.sponsor?.delegated === true;
  if (!f?.live || (!f.short && !on)) return null;
  const start = async () => {
    const r = await act.run<LinkStart>("funds", "link_start");
    if (r) setStarted(r);
    link.reload();
  };
  if (on || !f.short) {
    const s = f.sponsor;
    const send = s?.fund_usdc ?? 0;
    return (
      <Step n="Sponsored start" status="ok" word="On">
        <p className="type-body text-text-2">
          The network pays the gas of your node's first three writes: registering its identity, setting its metadata, and its first deposit.
          {s && <> {s.writes_left} of {s.writes} left.</>} After those your node pays its own gas, from USDC you send it.
        </p>
        {send > 0 && (
          <p className="type-body text-text-2">
            Send about {send.toFixed(2)} USDC of your own to this node's address on {f.live}. The node deposits {s?.deposit_floor_usdc} USDC of it by itself as
            the deposit your agents' calls are paid from, and keeps the rest for gas. It is your money and stays yours; you can withdraw it.
          </p>
        )}
        <NodeAddress />
      </Step>
    );
  }
  return (
    <Step n="Sponsored start" status={funds === "waiting" || link.data?.waiting ? "running" : funds === "timed_out" ? "fail" : "idle"} word={funds === "waiting" ? "Setting up" : link.data?.waiting ? "Waiting for you" : funds === "timed_out" ? "Not set up" : "Needed"}>
      <p className="type-body text-text-2">
        Your node runs on {f.live} and needs gas to register its identity, which it doesn't have. Sign up with Privy in your browser and the network pays the
        gas of its first three writes: registering it, setting its metadata, and its first deposit, made from USDC of your own that you send it and
        kept as your call deposit. No USDC is sent to you. One sign-up per person and per node.
      </p>
      <NodeAddress />
      {funds === "timed_out" && <p className="type-body text-fail-text">{link.data?.error ?? "Sponsored actions weren't set up in 10 minutes. The sign-in page said why."}</p>}
      {started && !started.opened && <p className="type-body text-text-2">The browser didn't open: go to <code className="type-code-sm break-all text-text-1">{started.url}</code></p>}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
      <div>
        <Button variant="secondary" onClick={start} pending={act.busy !== null}>Get started: sign up for sponsored actions</Button>
      </div>
    </Step>
  );
}

/** The node's own address, the one that signs and pays gas: what to send gas to, or name to the sponsor. */
function NodeAddress() {
  const node = useNode();
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <span className="type-label text-text-1">This node's address</span>
      <Address address={node.identity.data?.address} label="node address" full />
    </div>
  );
}

function Step({ n, status, word, children }: { n: string; status: "ok" | "warn" | "fail" | "running" | "waiting" | "idle"; word: string; children: React.ReactNode }) {
  return (
    <li className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-4">
        <h2 className="type-heading-xs text-text-1">{n}</h2>
        <Status status={status}>{word}</Status>
      </div>
      {children}
    </li>
  );
}
