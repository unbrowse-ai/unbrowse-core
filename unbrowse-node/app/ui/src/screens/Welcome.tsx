import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { Status } from "@/components/quartz/ui/status";
import { useNode } from "../node";
import { cityMap } from "../parts/art";
import { Mark, Uni } from "../parts/Uni";
import { unb } from "../lib/money";
import { wallet } from "../sample";

/**
 * First run (US-001, US-028). The left half is the film's city from above at night: every building's side door with
 * Uni's chalk U, the routes linking them. The right half is the setup, on the paper the rest of the app sits on.
 */
export function Welcome({ onDone }: { onDone: () => void }) {
  const node = useNode();
  const [saved, setSaved] = useState<"yes" | "skipped" | null>(null);
  const id = node.identity;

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
          <Step n="Backup key" status={saved === "yes" ? "ok" : saved === "skipped" ? "warn" : "waiting"} word={saved === "yes" ? "Saved" : saved === "skipped" ? "Not set" : "Waiting on you"}>
            <p className="type-body text-text-2">One key that restores everything on a Mac without your passkey. It's shown once; store it somewhere that isn't this Mac.</p>
            {saved == null && (
              <div className="flex flex-wrap gap-2">
                <Button variant="secondary" onClick={() => setSaved("yes")}>I've saved it</Button>
                <Button variant="ghost" onClick={() => setSaved("skipped")}>Skip for now</Button>
              </div>
            )}
          </Step>
          <Step n="Trial credits" status="ok" word="Ready">
            <p className="type-body text-text-2">
              {unb(wallet.trial.granted, { decimals: 0 })} test UNB, about 1,000 calls, to see the network work before you fund anything. A call paid with credits pays only the route's holders, never its contributor or the site.
            </p>
          </Step>
        </ol>

        <div className="flex flex-wrap items-center gap-3">
          <Button size="lg" onClick={onDone}>Open my node</Button>
          <span className="type-body-sm text-text-2">Next: give your first agent a key in Wallet.</span>
        </div>
      </main>
    </div>
  );
}

function Step({ n, status, word, children }: { n: string; status: "ok" | "warn" | "fail" | "running" | "waiting"; word: string; children: React.ReactNode }) {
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
