import { useState } from "react";
import { Button } from "@/components/quartz/ui/button";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { Panel, PanelBody, PanelHeader, PanelTitle } from "@/components/quartz/ui/panel";
import type { Restored } from "../core";
import { download } from "../lib/download";
import { useAction } from "../node";
import { Dialog } from "./Dialog";
import { Field } from "./Field";
import { Fail } from "./Fail";

// The node's backup key, as Settings shows it: the recovery phrase and an encrypted file of the key, each with its
// restore. Secrets live in a component's state only while shown or typed.

/**
 * The node's recovery phrase: 12 seed words for a node made from them, which open its wallet in any wallet app, or
 * 24 words for an older node, which bring back this node only. The word count says which. The words live in this
 * component's state only while shown: hiding them or leaving the screen drops them, and nothing caches them.
 */
export function RecoveryPhrase({ onRestored }: { onRestored: () => void }) {
  const [words, setWords] = useState<string[] | null>(null);
  const [restoring, setRestoring] = useState(false);
  const act = useAction();
  async function show() {
    if (words) return setWords(null);
    const phrase = await act.run("phrase", "wallet_phrase");
    if (phrase !== undefined) setWords(phrase.split(" "));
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
          <Button size="sm" variant="secondary" pending={act.busy === "phrase"} onClick={show}>{words ? "Hide the words" : "Show the words"}</Button>
          <Button size="sm" variant="ghost" onClick={() => { setWords(null); setRestoring(true); }}>Restore from the words</Button>
        </div>
        <Fail error={act.error} />
      </PanelBody>
      {restoring && <RestoreFromWordsDialog onClose={(done) => { setRestoring(false); if (done) onRestored(); }} />}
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
  const act = useAction();
  const ok = pass.length >= 10 && pass === again;
  async function exportIt() {
    const b = await act.run("export", "wallet_export", { passphrase: pass });
    if (b === undefined) return;
    download(`unbrowse-node-${b.address.slice(2, 10).toLowerCase()}.json`, b.backup, "application/json");
    setSaved(b);
    setPass("");
    setAgain("");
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
          <Button size="sm" variant="secondary" pending={act.busy === "export"} disabled={!ok} onClick={exportIt}>Export backup</Button>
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
        <Fail error={act.error} />
      </PanelBody>
      {restoring && <RestoreFromBackupDialog onClose={(done) => { setRestoring(false); if (done) onRestored(); }} />}
    </Panel>
  );
}

function RestoreFromBackupDialog({ onClose }: { onClose: (restored: boolean) => void }) {
  const [backup, setBackup] = useState<string | null>(null);
  const [pass, setPass] = useState("");
  const [done, setDone] = useState<Restored | null>(null);
  const act = useAction();
  const busy = act.busy !== null;
  async function restore() {
    if (!backup) return;
    const r = await act.run("import", "wallet_import", { backup, passphrase: pass });
    if (r === undefined) return;
    setDone(r);
    setPass("");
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
      <Fail error={act.error} />
    </Dialog>
  );
}

function RestoreFromWordsDialog({ onClose }: { onClose: (restored: boolean) => void }) {
  const [words, setWords] = useState("");
  const [done, setDone] = useState<Restored | null>(null);
  const act = useAction();
  const busy = act.busy !== null;
  const n = words.trim() ? words.trim().split(/\s+/).length : 0;
  async function restore() {
    const r = await act.run("restore", "wallet_restore", { words });
    if (r === undefined) return;
    setDone(r);
    setWords("");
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
      <Fail error={act.error} />
    </Dialog>
  );
}
