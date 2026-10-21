import { useState } from "react";
import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { Truncate } from "@/components/quartz/ui/truncate";
import { useNode } from "../node";
import { Dialog } from "../parts/Dialog";
import { ago, count } from "../lib/money";
import { backup, loginWord, logins } from "../sample";

export function Vault() {
  const node = useNode();
  const [leaving, setLeaving] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const sessions = node.sessions.data ?? [];
  const upgradable = logins.filter((l) => l.upgrade);

  async function signOut(host: string) {
    setBusy(true);
    setError(null);
    try {
      await node.forget(host);
      setLeaving(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Vault</PageHeaderTitle>
            <PageHeaderDescription>Your agents get a reference to a login, never its value. Sessions stay on the node where you signed in.</PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button variant="secondary">Import from Chrome</Button>
            <Button>Add login</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <Table
        title="Live sessions on this node"
        count={node.live ? count(sessions.length) : <Badge>Demo snapshot</Badge>}
        status={node.sessions.error ? "fail" : undefined}
      >
        <TableHeader>
          <TableRow>
            <TableHead className="w-[40%]">Site</TableHead>
            <TableHead className="text-end">Cookies</TableHead>
            <TableHead className="text-end">Last refreshed</TableHead>
            <TableHead className="text-end"><span className="sr-only">Action</span></TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {node.sessions.error ? (
            <TableRow>
              <TableCell colSpan={4} className="type-body text-fail-text">Couldn't read the jar: {node.sessions.error}</TableCell>
            </TableRow>
          ) : sessions.length === 0 ? (
            <TableRow>
              <TableCell colSpan={4} className="type-body text-text-2">No live sessions. The first call your agents make to a site walks it once and keeps the session here.</TableCell>
            </TableRow>
          ) : (
            sessions.map((s) => (
              <TableRow key={s.host}>
                <TableCell className="type-label text-text-1">{s.host}</TableCell>
                <TableCell className="text-end data">{count(s.cookies)}</TableCell>
                <TableCell className="text-end data">{ago(s.updated)}</TableCell>
                <TableCell className="text-end">
                  <Button size="xs" variant="secondary" onClick={() => setLeaving(s.host)}>Sign out of {s.host}</Button>
                </TableCell>
              </TableRow>
            ))
          )}
        </TableBody>
      </Table>

      <div className="grid gap-4 lg:grid-cols-3">
        <Table title="Logins" count={<Badge>Sample</Badge>} frameClassName="lg:col-span-2">
          <TableHeader>
            <TableRow>
              <TableHead className="w-[40%]">Site</TableHead>
              <TableHead>Account</TableHead>
              <TableHead>Kind</TableHead>
              <TableHead>Session</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {logins.map((l) => {
              const live = sessions.some((s) => s.host === l.site);
              return (
                <TableRow key={l.site}>
                  <TableCell className="type-label text-text-1">{l.site}</TableCell>
                  <TableCell className="type-label text-text-2">{l.account}</TableCell>
                  <TableCell className="type-label text-text-2">{loginWord[l.kind]}</TableCell>
                  <TableCell className="type-label text-text-2">{live ? "Live on this node" : "Signs in when needed"}</TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>

        <div className="flex flex-col gap-4">
          <Panel>
            <PanelHeader>
              <PanelTitle>Encrypted backup</PanelTitle>
              <PanelMeta>Sample</PanelMeta>
            </PanelHeader>
            <PanelBody>
              <ItemGroup>
                <Item>
                  <ItemContent>
                    <ItemTitle>Version {backup.version} in {backup.where}</ItemTitle>
                    <ItemDescription>Backed up {backup.at}; live sessions are left out</ItemDescription>
                  </ItemContent>
                </Item>
                <Item>
                  <ItemContent>
                    <ItemTitle>Hash recorded on Arc</ItemTitle>
                    <ItemDescription className="font-mono"><Truncate position="middle" tail={6}>{backup.hash}</Truncate></ItemDescription>
                  </ItemContent>
                  <ItemActions><Badge>Matches</Badge></ItemActions>
                </Item>
              </ItemGroup>
            </PanelBody>
          </Panel>

          <Panel>
            <PanelHeader>
              <PanelTitle>Safer logins</PanelTitle>
              <PanelMeta>{upgradable.length}</PanelMeta>
            </PanelHeader>
            <PanelBody>
              <ItemGroup>
                {upgradable.map((l) => (
                  <Item key={l.site}>
                    <ItemContent>
                      <ItemTitle>{l.site}</ItemTitle>
                      <ItemDescription>Supports passkeys; you use a stored password</ItemDescription>
                    </ItemContent>
                    <ItemActions>
                      <Button size="sm" variant="secondary">Upgrade</Button>
                    </ItemActions>
                  </Item>
                ))}
              </ItemGroup>
            </PanelBody>
          </Panel>
        </div>
      </div>

      <Dialog
        open={leaving != null}
        onOpenChange={(o) => !o && setLeaving(null)}
        title={`Sign out of ${leaving}?`}
        description="The node drops this site's session. The next call your agents make walks the site in the browser once to sign in again."
        footer={
          <>
            <Button variant="secondary" onClick={() => setLeaving(null)}>Keep session</Button>
            <Button variant="destructive" pending={busy} pendingLabel="Signing out" onClick={() => leaving && signOut(leaving)}>
              Sign out of {leaving}
            </Button>
          </>
        }
      >
        {error && <p className="type-body text-fail-text">{error}</p>}
      </Dialog>
    </>
  );
}
