import { useRef, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { CardLimit, Login, VaultImport } from "../core";
import { said } from "../core";
import { useAction, useLive, type Live } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Field";
import { amount, ago, count } from "../lib/format";
import { limitArgs, removeArgs, spentToday } from "../lib/cardLimits";
import { Fail } from "../parts/Fail";

export function Vault() {
  const logins = useLive("vault_list");
  const [adding, setAdding] = useState(false);
  const [importing, setImporting] = useState(false);

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Vault</PageHeaderTitle>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button variant="secondary" onClick={() => setImporting(true)}>Import passwords</Button>
            <Button onClick={() => setAdding(true)}>Add login</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <LoginsTable logins={logins} />
      <CardLimitsTable />
      <SessionsTable />

      {adding && <AddLogin onClose={() => { setAdding(false); logins.reload(); }} />}
      {importing && <ImportLogins onClose={() => { setImporting(false); logins.reload(); }} />}
    </>
  );
}

/** The vault's logins, and what can be done to each: show, rotate, its code key, remove. A failure shows under it. */
function LoginsTable({ logins }: { logins: Live<Login[]> }) {
  const act = useAction();
  const [shown, setShown] = useState<{ key: string; value: string } | null>(null);
  const [removing, setRemoving] = useState<Login | null>(null);
  const [rotating, setRotating] = useState<Login | null>(null);
  const [coding, setCoding] = useState<Login | null>(null);

  async function reveal(l: Login) {
    const key = `${l.site}|${l.account}`;
    if (shown?.key === key) return setShown(null);
    const value = await act.run("reveal", "vault_reveal", { site: l.site, account: l.account });
    if (value !== undefined) setShown({ key, value });
  }

  return (
    <>
      <Table title="Logins" count={count(logins.data?.length ?? 0)}>
        <TableHeader>
          <TableRow>
            <TableHead className="w-[30%]">Site</TableHead>
            <TableHead>Account</TableHead>
            <TableHead>Kind</TableHead>
            <TableHead>Password</TableHead>
            <TableHead className="text-end"><span className="sr-only">Actions</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {(logins.data ?? []).length === 0 ? (
            <TableRow><TableCell colSpan={5} className="type-body text-text-2">No logins yet.</TableCell></TableRow>
          ) : (
            (logins.data ?? []).map((l) => {
              const key = `${l.site}|${l.account}`;
              return (
                <TableRow key={key}>
                  <TableCell className="type-label text-text-1">{l.site}</TableCell>
                  <TableCell className="type-label text-text-2">{l.account}</TableCell>
                  <TableCell className="type-label text-text-2">
                    {l.kind === "derived" ? `Derived, version ${l.counter + 1}` : "Stored in Keychain"}
                    {l.code && <span className="block type-body-sm text-text-3">Two-step code</span>}
                  </TableCell>
                  <TableCell>{shown?.key === key ? <code className="type-code-sm text-text-1 select-all">{shown.value}</code> : <span className="type-label text-text-3">Hidden</span>}</TableCell>
                  <TableCell className="text-end">
                    <div className="flex justify-end gap-1.5">
                      <Button size="xs" variant="secondary" aria-label={`${shown?.key === key ? "Hide" : "Show"} the password for ${l.account} on ${l.site}`} onClick={() => reveal(l)}>{shown?.key === key ? "Hide" : "Show"}</Button>
                      {l.kind === "derived" && <Button size="xs" variant="ghost" aria-label={`Rotate the password for ${l.account} on ${l.site}`} onClick={() => setRotating(l)}>Rotate</Button>}
                      <Button size="xs" variant="ghost" aria-label={`${l.code ? "Replace code key" : "Add code key"} for ${l.account} on ${l.site}`} onClick={() => setCoding(l)}>{l.code ? "Replace code key" : "Add code key"}</Button>
                      <Button size="xs" variant="ghost" aria-label={`Remove ${l.account} on ${l.site}`} onClick={() => setRemoving(l)}>Remove</Button>
                    </div>
                  </TableCell>
                </TableRow>
              );
            })
          )}
        </TableBody>
      </Table>

      <Fail error={logins.error ?? act.error} />

      {coding && <CodeKey login={coding} onClose={() => { setCoding(null); logins.reload(); }} />}
      <Dialog
        open={rotating != null}
        onOpenChange={(o) => !o && setRotating(null)}
        title={`Rotate the password for ${rotating?.account} on ${rotating?.site}?`}
        description="The vault makes a new password for this login. The site isn't told: it keeps the old one until you change it there, and agents signing in fail until you do. The old password can't be brought back, so show it and keep it until the site has the new one."
        footer={
          <>
            <Button variant="secondary" onClick={() => setRotating(null)}>Keep this password</Button>
            <Button
              variant="destructive"
              pending={act.busy === "rotate"}
              onClick={async () => {
                if ((await act.run("rotate", "vault_rotate", { site: rotating!.site, account: rotating!.account })) === undefined) return;
                setShown(null);
                setRotating(null);
                logins.reload();
              }}
            >
              Rotate password
            </Button>
          </>
        }
      >
        <Fail error={act.error} />
      </Dialog>
      <Dialog
        open={removing != null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={`Remove ${removing?.account} on ${removing?.site}?`}
        description={removing?.kind === "stored" ? "The password is deleted from your Keychain." : undefined}
        footer={
          <>
            <Button variant="secondary" onClick={() => setRemoving(null)}>Keep it</Button>
            <Button variant="destructive" pending={act.busy === "remove"} onClick={async () => { if ((await act.run("remove", "vault_remove", { site: removing!.site, account: removing!.account })) === undefined) return; setRemoving(null); logins.reload(); }}>
              Remove login
            </Button>
          </>
        }
      >
        <Fail error={act.error} />
      </Dialog>
    </>
  );
}

/** Card limits: what a card may pay on a site without asking. A failure shows under it. */
function CardLimitsTable() {
  const limits = useLive("card_limits");
  const act = useAction();
  const [limiting, setLimiting] = useState<Partial<CardLimit> | null>(null);
  const [unlimiting, setUnlimiting] = useState<CardLimit | null>(null);
  return (
    <>
      <Table
        title="Card limits"
        count={count(limits.data?.length ?? 0)}
        status={limits.error ? "fail" : undefined}
        actions={<Button size="xs" variant="secondary" onClick={() => setLimiting({})}>Set a limit</Button>}
      >
        <TableHeader>
          <TableRow>
            <TableHead className="w-[24%]">Card</TableHead>
            <TableHead>Site</TableHead>
            <TableHead className="text-end">A payment</TableHead>
            <TableHead className="text-end">A day</TableHead>
            <TableHead className="text-end">Paid today</TableHead>
            <TableHead className="text-end"><span className="sr-only">Actions</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {(limits.data ?? []).length === 0 ? (
            <TableRow><TableCell colSpan={6} className="type-body text-text-2">No limits: every card payment asks you first.</TableCell></TableRow>
          ) : (
            (limits.data ?? []).map((l) => (
              <TableRow key={`${l.card}|${l.site}`}>
                <TableCell className="type-label text-text-1">{l.card}</TableCell>
                <TableCell className="type-label text-text-2">{l.site}</TableCell>
                <TableCell className="text-end data">{amount(l.per_payment)}</TableCell>
                <TableCell className="text-end data">{amount(l.per_day)}</TableCell>
                <TableCell className="text-end data">{amount(spentToday(l))}</TableCell>
                <TableCell className="text-end">
                  <div className="flex justify-end gap-1.5">
                    <Button size="xs" variant="ghost" aria-label={`Change the limit for ${l.card} on ${l.site}`} onClick={() => setLimiting(l)}>Change</Button>
                    <Button size="xs" variant="ghost" aria-label={`Remove the limit for ${l.card} on ${l.site}`} onClick={() => setUnlimiting(l)}>Remove</Button>
                  </div>
                </TableCell>
              </TableRow>
            ))
          )}
        </TableBody>
      </Table>

      <Fail error={limits.error ?? act.error} />

      {limiting && <SetLimit from={limiting} onClose={() => { setLimiting(null); limits.reload(); }} />}
      <Dialog
        open={unlimiting != null}
        onOpenChange={(o) => !o && setUnlimiting(null)}
        title={`Remove the limit for ${unlimiting?.card} on ${unlimiting?.site}?`}
        description="Every payment with this card on this site asks you first again."
        footer={
          <>
            <Button variant="secondary" onClick={() => setUnlimiting(null)}>Keep the limit</Button>
            <Button
              variant="destructive"
              pending={act.busy === "unlimit"}
              onClick={async () => {
                // A limit taken away answers null: there is nothing left to show, and it did run.
                if ((await act.run("unlimit", "card_limit", removeArgs(unlimiting!))) === undefined) return;
                setUnlimiting(null);
                limits.reload();
              }}
            >
              Remove limit
            </Button>
          </>
        }
      >
        <Fail error={act.error} />
      </Dialog>
    </>
  );
}

/** The sites this node holds a live session on, each with Sign out. A failure shows under it. */
function SessionsTable() {
  const sessions = useLive("sessions");
  const act = useAction();
  const [signOutHost, setSignOutHost] = useState<string | null>(null);
  return (
    <>
      <Table title="Live sessions on this node" count={count(sessions.data?.length ?? 0)} status={sessions.error ? "fail" : undefined}>
        <TableHeader>
          <TableRow>
            <TableHead className="w-[40%]">Site</TableHead>
            <TableHead className="text-end">Cookies</TableHead>
            <TableHead className="text-end">Last refreshed</TableHead>
            <TableHead className="text-end"><span className="sr-only">Action</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {(sessions.data ?? []).length === 0 ? (
            <TableRow><TableCell colSpan={4} className="type-body text-text-2">No live sessions.</TableCell></TableRow>
          ) : (
            (sessions.data ?? []).map((s) => (
              <TableRow key={s.host}>
                <TableCell className="type-label text-text-1">{s.host}</TableCell>
                <TableCell className="text-end data">{count(s.cookies)}</TableCell>
                <TableCell className="text-end data">{ago(s.updated)}</TableCell>
                <TableCell className="text-end">
                  <Button size="xs" variant="secondary" aria-label={`Sign out of ${s.host}`} onClick={() => setSignOutHost(s.host)}>Sign out</Button>
                </TableCell>
              </TableRow>
            ))
          )}
        </TableBody>
      </Table>
      <Fail error={sessions.error ?? act.error} />

      <Dialog
        open={signOutHost != null}
        onOpenChange={(o) => !o && setSignOutHost(null)}
        title={`Sign out of ${signOutHost}?`}
        description="Agents sign in again on their next call."
        footer={
          <>
            <Button variant="secondary" onClick={() => setSignOutHost(null)}>Keep session</Button>
            <Button variant="destructive" pending={act.busy === "forget"} onClick={async () => { if (signOutHost === null || (await act.run("forget", "forget_session", { host: signOutHost })) === undefined) return; setSignOutHost(null); sessions.reload(); }}>
              Sign out of {signOutHost}
            </Button>
          </>
        }
      >
        <Fail error={act.error} />
      </Dialog>
    </>
  );
}

function AddLogin({ onClose }: { onClose: () => void }) {
  const [site, setSite] = useState("");
  const [account, setAccount] = useState("");
  const [kind, setKind] = useState<"derived" | "stored">("derived");
  const [password, setPassword] = useState("");
  const act = useAction();
  async function add() {
    if ((await act.run("add", "vault_add", { site, account, kind, password: kind === "stored" ? password : null })) !== undefined) onClose();
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="Add a login"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button pending={act.busy !== null} onClick={add} disabled={!site.trim() || !account.trim() || (kind === "stored" && !password)}>Add login</Button>
        </>
      }
    >
      <SegmentedControl aria-label="Kind of login" value={kind} onValueChange={(v) => setKind(v as "derived" | "stored")}>
        <SegmentedControlItem value="derived">New password</SegmentedControlItem>
        <SegmentedControlItem value="stored">Existing password</SegmentedControlItem>
      </SegmentedControl>
      <Field label="Site" placeholder="github.com" value={site} onChange={(e) => setSite(e.target.value)} />
      <Field label="Account" placeholder="lewis@unbrowse.ai" value={account} onChange={(e) => setAccount(e.target.value)} />
      {kind === "stored" && <Field label="Password" type="password" value={password} onChange={(e) => setPassword(e.target.value)} />}
      <Fail error={act.error} />
    </Dialog>
  );
}

/**
 * What agents may pay with a card on a site without asking. The node asks you in its own dialog before it keeps a limit,
 * since a limit lets agents spend without asking; past either amount, or when an agent states none, the node asks again.
 */
function SetLimit({ from, onClose }: { from: Partial<CardLimit>; onClose: () => void }) {
  const [card, setCard] = useState(from.card ?? "");
  const [site, setSite] = useState(from.site ?? "");
  const [perPayment, setPerPayment] = useState(from.per_payment != null ? String(from.per_payment) : "");
  const [perDay, setPerDay] = useState(from.per_day != null ? String(from.per_day) : "");
  // What the window itself refuses before anything is sent: amounts it can't read.
  const [invalid, setInvalid] = useState<string | null>(null);
  const act = useAction();
  async function keep() {
    const got = limitArgs({ card, site, perPayment, perDay });
    if ("error" in got) return setInvalid(got.error);
    setInvalid(null);
    if ((await act.run("limit", "card_limit", got.args)) !== undefined) onClose();
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={from.card ? `Limit for ${from.card} on ${from.site}` : "Set a card limit"}
      description="Agents pay up to these amounts with this card on this site without asking you. Past either, or when an agent doesn't say the amount, the node asks. The node can't see what a checkout really charges, so it goes by the amount the agent states."
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button pending={act.busy !== null} onClick={keep} disabled={!card.trim() || !site.trim() || !perPayment.trim()}>Keep limit</Button>
        </>
      }
    >
      <Field label="Card" placeholder="visa" hint="The card's label in the vault." value={card} disabled={!!from.card} onChange={(e) => setCard(e.target.value)} />
      <Field label="Site" placeholder="shop.example" value={site} disabled={!!from.site} onChange={(e) => setSite(e.target.value)} />
      <Field label="A payment" inputMode="decimal" placeholder="25.00" value={perPayment} onChange={(e) => setPerPayment(e.target.value)} />
      <Field label="A day" inputMode="decimal" placeholder="Same as a payment" value={perDay} onChange={(e) => setPerDay(e.target.value)} />
      <Fail error={invalid ?? act.error} />
    </Dialog>
  );
}

/** A login's one-time code key, from the page where the site turned on two-step sign-in. */
function CodeKey({ login, onClose }: { login: Login; onClose: () => void }) {
  const [key, setKey] = useState("");
  const act = useAction();
  async function keep() {
    if ((await act.run("code", "vault_code", { site: login.site, account: login.account, key })) !== undefined) onClose();
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={`Two-step code for ${login.account} on ${login.site}`}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button pending={act.busy !== null} onClick={keep} disabled={!key.trim()}>{login.code ? "Replace code key" : "Keep code key"}</Button>
        </>
      }
    >
      <Field label="Code key" type="password" autoComplete="off" placeholder="otpauth://totp/… or JBSW Y3DP EHPK 3PXP" value={key} onChange={(e) => setKey(e.target.value)} />
      <Fail error={act.error} />
    </Dialog>
  );
}

/** Where each exporter keeps its export. Any CSV with the site's address, the username and the password works. */
const SOURCES: [string, string][] = [
  ["Chrome, Edge, Brave, Arc", "Settings, then Passwords (or Password Manager), then Export passwords"],
  ["Firefox", "about:logins, then the menu, then Export passwords"],
  ["Safari", "File, then Export, then Passwords"],
  ["1Password, Bitwarden, LastPass, Dashlane, KeePass", "Export your vault or items as CSV"],
];

function ImportLogins({ onClose }: { onClose: () => void }) {
  const file = useRef<HTMLInputElement>(null);
  const [name, setName] = useState<string | null>(null);
  const [done, setDone] = useState<VaultImport | null>(null);
  const [unread, setUnread] = useState<string | null>(null);
  const act = useAction();
  async function read(f: File | undefined) {
    if (!f) return;
    setName(f.name);
    setUnread(null);
    const csv = await f.text().catch((e) => (setUnread(said(e)), null));
    // The file, once read, isn't kept picked: choosing it again reads it again.
    if (file.current) file.current.value = "";
    if (csv === null) return;
    const r = await act.run("import", "vault_import", { csv });
    if (r !== undefined) setDone(r);
  }
  const left = (done?.skipped ?? []).reduce((n, s) => n + s.count, 0);
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="Import passwords"
      description="Export your passwords as a CSV, then choose the file."
      footer={
        done ? (
          <Button onClick={onClose}>Done</Button>
        ) : (
          <>
            <Button variant="secondary" onClick={onClose}>Cancel</Button>
            <Button pending={act.busy !== null} onClick={() => file.current?.click()}>Choose export file</Button>
          </>
        )
      }
    >
      <input ref={file} type="file" accept=".csv,text/csv" className="sr-only" tabIndex={-1} aria-hidden onChange={(e) => read(e.target.files?.[0])} />
      {!done && (
        <ul className="flex flex-col gap-2">
          {SOURCES.map(([who, where]) => (
            <li key={who} className="flex flex-col">
              <span className="type-label text-text-1">{who}</span>
              <span className="type-body-sm text-text-2">{where}</span>
            </li>
          ))}
        </ul>
      )}
      {done && (
        <div className="flex flex-col gap-2">
          <p className="type-body text-text-1">
            Imported {count(done.added)} {done.added === 1 ? "login" : "logins"} from {name}.
            {(done.codes ?? 0) > 0 && ` ${count(done.codes!)} came with a two-step code key.`}
            {done.known > 0 && ` ${count(done.known)} already in the vault kept the vault's password.`}
          </p>
          {left > 0 && (
            <ul className="flex flex-col gap-1">
              {done.skipped.map((s) => (
                <li key={s.why} className="type-body-sm text-text-2">Left out {count(s.count)}: {s.why}</li>
              ))}
            </ul>
          )}
          <p className="type-body text-text-1">Delete {name} now: it holds every password in plain text.</p>
        </div>
      )}
      {!done && <p className="type-body text-text-2">If you export a file and stop here, delete it: it holds every password in plain text.</p>}
      <Fail error={unread ?? act.error} />
    </Dialog>
  );
}
