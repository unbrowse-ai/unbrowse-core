import { useRef, useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { SegmentedControl, SegmentedControlItem } from "@/components/quartz/ui/segmented-control";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import type { Login, Session, VaultImport } from "../core";
import { call } from "../core";
import { useAction, useLive } from "../node";
import { Dialog } from "../parts/Dialog";
import { Field } from "../parts/Input";
import { ago, count } from "../lib/money";

export function Vault() {
  const sessions = useLive<Session[]>("sessions");
  const logins = useLive<Login[]>("vault_list");
  const act = useAction();
  const [leaving, setLeaving] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [importing, setImporting] = useState(false);
  const [shown, setShown] = useState<{ key: string; value: string } | null>(null);
  const [removing, setRemoving] = useState<Login | null>(null);
  const [rotating, setRotating] = useState<Login | null>(null);
  const [coding, setCoding] = useState<Login | null>(null);

  async function reveal(l: Login) {
    const key = `${l.site}|${l.account}`;
    if (shown?.key === key) return setShown(null);
    const value = await act.run<string>("reveal", "vault_reveal", { site: l.site, account: l.account });
    if (value) setShown({ key, value });
  }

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
                  <Button size="xs" variant="secondary" aria-label={`Sign out of ${s.host}`} onClick={() => setLeaving(s.host)}>Sign out</Button>
                </TableCell>
              </TableRow>
            ))
          )}
        </TableBody>
      </Table>
      {act.error && <p className="type-body text-fail-text">{act.error}</p>}

      {adding && <AddLogin onClose={() => { setAdding(false); logins.reload(); }} />}
      {importing && <ImportLogins onClose={() => { setImporting(false); logins.reload(); }} />}
      {coding && <CodeKey login={coding} onClose={() => { setCoding(null); logins.reload(); }} />}
      <Dialog
        open={leaving != null}
        onOpenChange={(o) => !o && setLeaving(null)}
        title={`Sign out of ${leaving}?`}
        description="Agents sign in again on their next call."
        footer={
          <>
            <Button variant="secondary" onClick={() => setLeaving(null)}>Keep session</Button>
            <Button variant="destructive" pending={act.busy === "forget"} onClick={async () => { await act.run("forget", "forget_session", { host: leaving }); setLeaving(null); sessions.reload(); }}>
              Sign out of {leaving}
            </Button>
          </>
        }
      />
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
      />
      <Dialog
        open={removing != null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={`Remove ${removing?.account} on ${removing?.site}?`}
        description={removing?.kind === "stored" ? "The password is deleted from your Keychain." : undefined}
        footer={
          <>
            <Button variant="secondary" onClick={() => setRemoving(null)}>Keep it</Button>
            <Button variant="destructive" pending={act.busy === "remove"} onClick={async () => { await act.run("remove", "vault_remove", { site: removing!.site, account: removing!.account }); setRemoving(null); logins.reload(); }}>
              Remove login
            </Button>
          </>
        }
      />
    </>
  );
}

function AddLogin({ onClose }: { onClose: () => void }) {
  const [site, setSite] = useState("");
  const [account, setAccount] = useState("");
  const [kind, setKind] = useState<"derived" | "stored">("derived");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function add() {
    setBusy(true);
    setError(null);
    try {
      await call("vault_add", { site, account, kind, password: kind === "stored" ? password : null });
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title="Add a login"
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button pending={busy} onClick={add} disabled={!site.trim() || !account.trim() || (kind === "stored" && !password)}>Add login</Button>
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
      {error && <p className="type-body text-fail-text">{error}</p>}
    </Dialog>
  );
}

/** A login's one-time code key, from the page where the site turned on two-step sign-in. */
function CodeKey({ login, onClose }: { login: Login; onClose: () => void }) {
  const [key, setKey] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function keep() {
    setBusy(true);
    setError(null);
    try {
      await call("vault_code", { site: login.site, account: login.account, key });
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={`Two-step code for ${login.account} on ${login.site}`}
      footer={
        <>
          <Button variant="secondary" onClick={onClose}>Cancel</Button>
          <Button pending={busy} onClick={keep} disabled={!key.trim()}>{login.code ? "Replace code key" : "Keep code key"}</Button>
        </>
      }
    >
      <Field label="Code key" type="password" autoComplete="off" placeholder="otpauth://totp/… or JBSW Y3DP EHPK 3PXP" value={key} onChange={(e) => setKey(e.target.value)} />
      {error && <p className="type-body text-fail-text">{error}</p>}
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
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function read(f: File | undefined) {
    if (!f) return;
    setBusy(true);
    setError(null);
    setName(f.name);
    try {
      setDone(await call<VaultImport>("vault_import", { csv: await f.text() }));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      if (file.current) file.current.value = "";
    }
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
            <Button pending={busy} onClick={() => file.current?.click()}>Choose export file</Button>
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
      {error && <p className="type-body text-fail-text">{error}</p>}
    </Dialog>
  );
}
