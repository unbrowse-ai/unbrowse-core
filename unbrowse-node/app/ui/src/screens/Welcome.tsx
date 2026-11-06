import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Checkbox } from "@/components/quartz/ui/checkbox";
import { Status } from "@/components/quartz/ui/status";
import { PRIVACY_URL, TERMS_URL, type AddFunds, type Money } from "../core";
import { useAction, useLive, useNode } from "../node";
import { cityMap } from "../parts/art";
import { Advanced } from "../parts/Advanced";
import { Mark, Uni } from "../parts/Uni";
import { isDevnet, payments } from "../lib/payments";
import { hasAnswer, keepsOff, termsDue } from "../lib/terms";
import { usd } from "../lib/money";
import { CopyButton } from "@/components/quartz/ui/copy-button";

/**
 * First run (US-001, US-028). The left half is the film's city from above at night: every building's side door with
 * Uni's chalk U, the routes linking them. The right half is the setup: connect an agent, add funds, open the node.
 */
export function Welcome({ onDone }: { onDone: () => void }) {
  const node = useNode();
  const id = node.identity;
  const settings = node.settings.data;
  // None until the owner touches it: settings may not have arrived when this first draws, and a guess from then must
  // not be saved as their answer.
  const [choice, setChoice] = useState<boolean | null>(null);
  const stayOff = keepsOff(choice, settings?.peer_network);
  const [saving, setSaving] = useState<string | null>(null);

  // The node holds off the peer network until the owner answers here (or from a shell): opening the node records that
  // they were shown the terms it carries, and whether they keep it off. Looking at this screen records nothing.
  const open = async () => {
    if (settings && hasAnswer(termsDue(settings.terms_accepted, node.info.terms_version), choice)) {
      setSaving("");
      try {
        await node.acceptTerms(stayOff);
      } catch (e) {
        setSaving(String(e));
        return;
      }
      setSaving(null);
    }
    onDone();
  };

  return (
    <div className="app-frame grid min-h-dvh md:grid-cols-[minmax(0,5fr)_minmax(0,6fr)]">
      <section data-theme="dark" className="relative flex min-h-80 flex-col justify-end overflow-hidden bg-page p-6 md:p-10">
        <img src={cityMap} alt="The city at night from above: each building's side door marked with a chalk U, routes of light between them" className="absolute inset-0 size-full object-cover" />
        <Uni mood="determined" className="relative w-24 shrink-0 md:w-32" />
      </section>

      <main className="flex flex-col gap-8 px-(--gutter-sm) py-8 sm:px-(--gutter) md:px-12 md:py-14">
        <div className="flex items-center gap-2">
          <Mark className="w-7" />
          <span className="type-heading-sm text-text-1">Unbrowse</span>
        </div>
        <h1 className="type-heading-lg tracking-heading text-text-1 max-sm:type-heading">Your node is ready</h1>

        <ol className="flex max-w-(--measure) flex-col gap-6">
          <Step n="1. Connect your agent">
            <div className="flex items-center gap-2 rounded-md bg-well p-3">
              <code className="min-w-0 flex-1 type-code text-text-1">unbrowse connect</code>
              <CopyButton value="unbrowse connect" label="unbrowse connect" />
            </div>
          </Step>
          <AddToStart />
        </ol>

        <Advanced>
          <ol className="flex max-w-(--measure) flex-col gap-6">
            <Step n="Node key" status={id.error ? "fail" : id.data ? "ok" : "running"} word={id.error ? "Failed" : id.data ? "Created" : "Creating"}>
              {id.error ? (
                <p className="type-body text-fail-text">This computer's keychain refused the key: {id.error}</p>
              ) : (
                id.data && <code className="type-code-sm break-all text-text-1">{id.data.address}</code>
              )}
            </Step>
            {isDevnet(node.chain.data) && (
              <Step n="Local chain" status={node.chain.data?.up ? "ok" : node.chain.data?.error ? "fail" : "running"} word={node.chain.data?.up ? "Running" : node.chain.data?.error ? "Failed" : "Starting"}>
                {node.chain.data?.error && <p className="type-body text-fail-text">{node.chain.data.error}</p>}
              </Step>
            )}
          </ol>
        </Advanced>

        <div className="flex max-w-(--measure) flex-col gap-3">
          <p className="type-body text-text-2">
            When you open it, your node joins the network, under the{" "}
            <a className="text-text-1 underline" href={TERMS_URL} target="_blank" rel="noreferrer">Terms of Service</a> and{" "}
            <a className="text-text-1 underline" href={PRIVACY_URL} target="_blank" rel="noreferrer">Privacy Policy</a>. Routes go
            straight between nodes run by other people; what your node shares, serves and calls is your responsibility, not
            Unbrowse's.
          </p>
          <label className="flex items-start gap-3 type-body text-text-2">
            <Checkbox className="mt-1" checked={stayOff} onCheckedChange={(v) => setChoice(v === true)} />
            <span>Keep my node off the network</span>
          </label>
        </div>
        {saving ? <p className="type-body-sm text-fail-text">Saving failed: {saving}</p> : null}

        <div>
          <Button size="lg" disabled={saving === "" || !settings} onClick={open}>Open my node</Button>
        </div>
      </main>
    </div>
  );
}

/** Step 2: one amount that starts the node, sent to its own wallet; there is no sign-in step (spec §86). The first top-up pays its registration and its network fees too, so the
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
      <Step n="2. Add funds" status="idle" word={pay === "not_open" ? "Not open yet" : pay === "offline" ? "Offline" : "Starting"}>
      </Step>
    );
  }
  const ready = d !== null && need === 0;
  return (
    <Step n={ready ? "2. Funds added" : `2. Add ${d ? usd(need) : "funds"} to start`} status={ready ? "ok" : "idle"} word={ready ? `Balance ${usd(Number(d?.balance ?? 0))}` : pay === "test" ? "Test mode" : "Needed"}>
      {!ready && (
        <div className="flex flex-wrap items-center gap-3">
          <Button pending={act.busy === "add"} onClick={async () => setOpened((await act.run<AddFunds>("add", "add_funds")) ?? null)}>Add funds</Button>
          <button type="button" className="type-body-sm text-text-2 underline hover:text-text-1" onClick={() => setOwn((v) => !v)}>Already have USDC?</button>
        </div>
      )}
      {opened && <p className="type-body-sm text-text-2">{opened.opened ? "Opened in your browser." : <>Open <code className="type-code-sm break-all text-text-1">{opened.url}</code> to add funds.</>}</p>}
      {own && (
        <div className="flex flex-col gap-1 rounded-md bg-well p-3">
          <span className="type-body-sm text-text-2">Send USDC on Arc to</span>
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

function Step({ n, status, word, children }: { n: string; status?: "ok" | "warn" | "fail" | "running" | "waiting" | "idle"; word?: string; children?: React.ReactNode }) {
  return (
    <li className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-4">
        <h2 className="type-heading-xs text-text-1">{n}</h2>
        {status && <Status status={status}>{word}</Status>}
      </div>
      {children}
    </li>
  );
}
