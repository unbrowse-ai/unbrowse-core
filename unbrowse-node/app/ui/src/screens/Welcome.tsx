import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Checkbox } from "@/components/quartz/ui/checkbox";
import { Status } from "@/components/quartz/ui/status";
import { PRIVACY_URL, TERMS_URL, TERMS_VERSION } from "../core";
import { useNode } from "../node";
import { cityMap } from "../parts/art";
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
            It learns routes while your agents browse, pays for the ones other nodes learned, and keeps your logins on this Mac.
          </p>
        </div>

        <ol className="flex max-w-(--measure) flex-col gap-6">
          <Step n="Identity" status={id.error ? "fail" : id.data ? "ok" : "running"} word={id.error ? "Failed" : id.data ? "Created" : "Creating"}>
            {id.error ? (
              <p className="type-body text-fail-text">The Keychain refused the key: {id.error}</p>
            ) : (
              <p className="type-body text-text-2">
                A key made on this Mac and kept in its Keychain, unlocked by Touch ID. Your wallet is{" "}
                {id.data ? <code className="type-code-sm text-text-1">{id.data.address.slice(0, 6)}…{id.data.address.slice(-4)}</code> : "being made"}.
                Registering it on Arc is paid for by the network.
              </p>
            )}
          </Step>
          <Step n="Backup key" status="idle" word="Not built yet">
            <p className="type-body text-text-2">Your root key lives in this Mac's Keychain. Exporting it as a backup key, shown once in a system dialog, comes next; until then, keep this Mac's Keychain backed up.</p>
          </Step>
          <Step n="Local chain" status={node.chain.data?.up ? "ok" : node.chain.data?.error ? "fail" : "running"} word={node.chain.data?.up ? "Running" : node.chain.data?.error ? "Failed" : "Starting"}>
            <p className="type-body text-text-2">
              {node.chain.data?.error
                ? `The test chain didn't start: ${node.chain.data.error}`
                : "A test chain on this Mac with the Settlement contract deployed. Get test UNB from its faucet on Wallet; Arc testnet is the same contracts at another address."}
            </p>
          </Step>
        </ol>

        <div className="flex max-w-(--measure) flex-col gap-3">
          <p className="type-body text-text-2">
            Your node joins the network, under the{" "}
            <a className="text-text-1 underline" href={TERMS_URL} target="_blank" rel="noreferrer">Terms of Service</a> and{" "}
            <a className="text-text-1 underline" href={PRIVACY_URL} target="_blank" rel="noreferrer">Privacy Policy</a>. Routes go
            straight between nodes run by other people; what your node shares, serves and calls is your responsibility, not
            Unbrowse's.
          </p>
          <label className="flex items-start gap-3 type-body text-text-2">
            <Checkbox className="mt-1" checked={stayOff} onCheckedChange={(v) => setStayOff(v === true)} />
            <span>Keep my node off the network. It still learns and calls routes for your agents; you can join later in Settings.</span>
          </label>
        </div>
        {saving ? <p className="type-body-sm text-fail-text">Saving failed: {saving}</p> : null}

        <div className="flex flex-wrap items-center gap-3">
          <Button size="lg" disabled={saving === "" || !settings} onClick={open}>Open my node</Button>
          <span className="type-body-sm text-text-2">Next: give your first agent a key on Wallet and add it to your agent; it learns the routes it needs.</span>
        </div>
      </main>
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
