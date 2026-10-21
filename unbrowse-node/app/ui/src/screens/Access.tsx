import { Badge } from "@/components/quartz/ui/badge";
import { Button } from "@/components/quartz/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderActions, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelTitle } from "@/components/quartz/ui/panel";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/quartz/ui/table";
import { useNode } from "../node";
import { usd } from "../lib/money";
import { approval, grants } from "../sample";

export function Access({ waiting, onReview }: { waiting: boolean; onReview: () => void }) {
  const node = useNode();
  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Agent access</PageHeaderTitle>
            <PageHeaderDescription>Which agents may use which of your logins, and for what. Public routes stay open to all your agents.</PageHeaderDescription>
          </PageHeaderContent>
          <PageHeaderActions>
            <Button>Authorise an agent</Button>
          </PageHeaderActions>
        </PageHeaderRow>
      </PageHeader>

      <Panel>
        <PanelHeader>
          <PanelTitle>Waiting on you</PanelTitle>
        </PanelHeader>
        <PanelBody>
          {waiting ? (
            <ItemGroup>
              <Item>
                <ItemContent>
                  <ItemTitle>{approval.agent} wants to pay {usd(approval.amountUsd)} on {approval.site}</ItemTitle>
                  <ItemDescription>{approval.action}</ItemDescription>
                </ItemContent>
                <ItemActions>
                  <Button size="sm" onClick={onReview}>Review</Button>
                </ItemActions>
              </Item>
            </ItemGroup>
          ) : (
            <p className="p-4 type-body text-text-2">Nothing waiting. Payments over a key's threshold and signed-in data moving to another site stop here first.</p>
          )}
        </PanelBody>
      </Panel>

      <Table title="Authorisations" count={<Badge>Sample</Badge>}>
        <TableHeader>
          <TableRow>
            <TableHead>Agent</TableHead>
            <TableHead>Site</TableHead>
            <TableHead className="w-[32%]">May</TableHead>
            <TableHead className="text-end">Cap per action</TableHead>
            <TableHead className="text-end">Expires</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {grants.map((g) => (
            <TableRow key={g.agent + g.site}>
              <TableCell className="type-label text-text-1">{g.agent}</TableCell>
              <TableCell className="type-label text-text-1">{g.site}</TableCell>
              <TableCell className="type-label text-text-2">{g.may}</TableCell>
              <TableCell className="text-end data">{g.capUsd == null ? "No payments" : usd(g.capUsd)}</TableCell>
              <TableCell className="text-end data">{g.expires}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>When a remote agent asks</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-2 p-4 type-body text-text-1">
            <p>Its request reaches your nodes peer to peer, encrypted, and goes to the node holding a live session for that site.</p>
            <p>That node checks the authorisation, adds the session, makes the call and sends back only the result. The agent's machine never sees a cookie, token or password.</p>
          </PanelBody>
        </Panel>
        <Panel>
          <PanelHeader>
            <PanelTitle>When this node is offline</PanelTitle>
          </PanelHeader>
          <PanelBody className="gap-2 p-4 type-body text-text-1">
            <p>Another of your nodes that holds the login signs in and serves the request. You run one node, {node.info.name}, so agents get "home node offline" until it's back.</p>
          </PanelBody>
        </Panel>
      </div>
    </>
  );
}
