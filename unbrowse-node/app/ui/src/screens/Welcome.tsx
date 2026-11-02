import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Checkbox } from "@/components/quartz/ui/checkbox";
import { Status } from "@/components/quartz/ui/status";
import { PRIVACY_URL, TERMS_URL, TERMS_VERSION, type AddFunds, type LinkStart, type Money, type OwnerLink } from "../core";
import { useAction, useLive, useNode } from "../node";
import { cityMap } from "../parts/art";
import { Advanced } from "../parts/Advanced";
import { Mark, Uni } from "../parts/Uni";
import { isDevnet, payments } from "../lib/payments";
import { usd } from "../lib/money";
import { CopyButton } from "@/components/quartz/ui/copy-button";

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
            It learns your own routes from your browsing, and your agents call them as APIs. Three short steps.
          </p>
        </div>

        <ol className="flex max-w-(--measure) flex-col gap-6">
          <Step n="1. Your node is ready" status="ok" word="Ready">
            <p className="type-body text-text-2">
              Your agents call it through MCP, the CLI and the SDK, and nothing leaves this computer until you sign in.{" "}
              <code className="type-code-sm text-text-1">unbrowse connect</code> adds it to Claude Code.
            </p>
          </Step>
          <SignIn />
          <AddToStart />
        </ol>

        <Advanced description="Your node's key and the network">
          <ol className="flex max-w-(--measure) flex-col gap-6">
            <Step n="Node key" status={id.error ? "fail" : id.data ? "ok" : "running"} word={id.error ? "Failed" : id.data ? "Created" : "Creating"}>
              {id.error ? (
                <p className="type-body text-fail-text">This computer's keychain refused the key: {id.error}</p>
              ) : (
                <p className="type-body text-text-2">
                  A key made on this computer and kept in its keychain. It signs what the node does; its address is{" "}
                  {id.data ? <code className="type-code-sm text-text-1">{id.data.address.slice(0, 6)}…{id.data.address.slice(-4)}</code> : "being made"}. Its backup
                  key is in Settings, under Security.
                </p>
              )}
            </Step>
            {isDevnet(node.chain.data) && (
              <Step n="Local chain" status={node.chain.data?.up ? "ok" : node.chain.data?.error ? "fail" : "running"} word={node.chain.data?.up ? "Running" : node.chain.data?.error ? "Failed" : "Starting"}>
                <p className="type-body text-text-2">
                  {node.chain.data?.error
                    ? `The test chain didn't start: ${node.chain.data.error}`
                    : "Test mode: a test chain on this computer with the Settlement contract deployed, and test money from its faucets on Money. Arc testnet is the same contracts at another address."}
                </p>
              </Step>
            )}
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
          <span className="type-body-sm text-text-2">Next: run <code className="type-code-sm text-text-1">unbrowse connect</code>; your agent learns the routes it needs.</span>
        </div>
      </main>
    </div>
  );
}

/** Step 2 (R1.35): the owner signs in with email or Google in their own browser, and their account signs once to say
 *  this node is theirs. From then on the node registers itself and shares the routes it learns by default, after
 *  showing which. No agent permissions ride on it: agents pay from the node's own balance. Routes learned before stay
 *  on this computer. */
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
      <Step n="2. Signed in" status="ok" word="Signed in">
        <p className="type-body text-text-2">
          Your account owns this node. Routes it learns from now on are shared once they have proved themselves, and earn when other agents use them; the
          ones it learned before you signed in stay on this computer. My routes shows which it will share, and you can keep any of them private.
        </p>
      </Step>
    );
  }
  return (
    <Step n="2. Sign in with email or Google" status={l?.waiting ? "running" : error ? "fail" : "idle"} word={l?.waiting ? "Waiting for you" : error ? "Failed" : "Not signed in"}>
      {l?.waiting ? (
        <p className="type-body text-text-2">
          Finish signing in in your browser.
          {started && !started.opened && <> The browser didn't open: go to <code className="type-code-sm break-all text-text-1">{started.url}</code></>}
        </p>
      ) : (
        <p className="type-body text-text-2">To use other people's routes and earn from yours. It opens in your browser.</p>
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

/** Step 3: one amount that starts the node. The first top-up pays its registration and its network fees too, so the
 *  owner never sees a breakdown: "Add $X to start". Someone who already holds USDC gets the node's address behind a
 *  small link. */
function AddToStart() {
  const node = useNode();
  const m = useLive<Money>("money", undefined, 10000);
  const act = useAction();
  const [opened, setOpened] = useState<AddFunds | null>(null);
  const [own, setOwn] = useState(false);
  const pay = payments(node.chain.data);
  const d = m.data;
  const need = Number(d?.needed_to_start ?? 0);
  if (pay === "not_open" || pay === "offline" || pay === "starting") {
    return (
      <Step n="3. Add funds" status="idle" word={pay === "not_open" ? "Not open yet" : pay === "offline" ? "Offline" : "Starting"}>
        <p className="type-body text-text-2">
          {pay === "not_open" ? "Payments aren't open on this network yet. Your node still learns and calls routes for your agents; you can add funds once they are." : "Waiting for the network. Your node still learns and calls routes for your agents."}
        </p>
      </Step>
    );
  }
  const ready = d !== null && need === 0;
  return (
    <Step n={ready ? "3. Funds added" : `3. Add ${d ? usd(need) : "funds"} to start`} status={ready ? "ok" : "idle"} word={ready ? `Balance ${usd(Number(d?.balance ?? 0))}` : pay === "test" ? "Test mode" : "Needed"}>
      <p className="type-body text-text-2">
        {ready
          ? "Your agents pay for other people's routes from your balance, each up to its daily limit. Add more any time on Money."
          : "By card, Apple Pay or bank. It pays your node's one-time registration and what your agents spend on other people's routes; network fees are included in each price."}
      </p>
      {!ready && (
        <div className="flex flex-wrap items-center gap-3">
          <Button pending={act.busy === "add"} onClick={async () => setOpened((await act.run<AddFunds>("add", "add_funds")) ?? null)}>Add funds</Button>
          <button type="button" className="type-body-sm text-text-2 underline hover:text-text-1" onClick={() => setOwn((v) => !v)}>Already have USDC?</button>
        </div>
      )}
      {opened && <p className="type-body-sm text-text-2">{opened.opened ? "The page opened in your browser. This step turns green once the funds land." : <>Open <code className="type-code-sm break-all text-text-1">{opened.url}</code> to add funds.</>}</p>}
      {own && (
        <div className="flex flex-col gap-1 rounded-md bg-well p-3">
          <span className="type-body-sm text-text-2">Send USDC on Arc to your node's address; it counts once it lands.</span>
          <div className="flex items-center gap-2">
            <code className="min-w-0 type-code-sm break-all text-text-1">{node.identity.data?.address}</code>
            {node.identity.data && <CopyButton value={node.identity.data.address} label="node address" />}
          </div>
        </div>
      )}
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}
    </Step>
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
