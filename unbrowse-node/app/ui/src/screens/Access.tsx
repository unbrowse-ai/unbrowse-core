import { Button } from "@/components/quartz/ui/button";
import { CopyButton } from "@/components/quartz/ui/copy-button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderContent, PageHeaderDescription, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import type { Agent } from "../core";
import { useLive, useNode } from "../node";
import { date, usd } from "../lib/money";

export function Access({ onReview }: { onReview: () => void }) {
  const node = useNode();
  const agents = useLive<Agent[]>("agents_list");
  const waiting = node.approvals.data ?? [];
  const port = node.info.api_port;
  const example = `# Claude Code, with the token from the agent's key:
claude mcp add --transport http unbrowse http://127.0.0.1:${port}/mcp --header "Authorization: Bearer $UNBROWSE_AGENT_TOKEN"

# Any agent, or a script:
unb do search Hacker News stories --url "https://hn.algolia.com/?q=rust"
unb do search Hacker News stories q=tauri
unb search hn stories`;
  const live = (agents.data ?? []).filter((a) => !a.revoked && a.expires > Date.now() / 1000);

  return (
    <>
      <PageHeader size="sm">
        <PageHeaderRow>
          <PageHeaderContent>
            <PageHeaderTitle className="max-sm:type-heading">Agent access</PageHeaderTitle>
            <PageHeaderDescription>Agents reach this node on this machine with their own key. A payment over a key's threshold stops here for you first.</PageHeaderDescription>
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <Panel>
        <PanelHeader>
          <PanelTitle>Waiting on you</PanelTitle>
          <PanelMeta>{waiting.length}</PanelMeta>
        </PanelHeader>
        <PanelBody>
          {waiting.length ? (
            <ItemGroup>
              {waiting.map((p) => (
                <Item key={p.id}>
                  <ItemContent>
                    <ItemTitle>
                      {p.agent} wants to pay {p.amount_usd != null ? usd(p.amount_usd) : "an unknown amount"} on {p.site}
                    </ItemTitle>
                    <ItemDescription>{p.what}</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Button size="sm" onClick={onReview}>Review</Button>
                  </ItemActions>
                </Item>
              ))}
            </ItemGroup>
          ) : (
            <p className="p-4 type-body text-text-2">Nothing waiting. When an agent's call pays more than its key's threshold, or can't say how much, it waits here for up to five minutes.</p>
          )}
        </PanelBody>
      </Panel>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Agents that can reach this node</PanelTitle>
            <PanelMeta>{live.length}</PanelMeta>
          </PanelHeader>
          <PanelBody>
            {live.length ? (
              <ItemGroup>
                {live.map((a) => (
                  <Item key={a.index}>
                    <ItemContent>
                      <ItemTitle>{a.name}</ItemTitle>
                      <ItemDescription>
                        Asks above {a.approval_usd > 0 ? usd(a.approval_usd) : "every payment"}, key expires {date(a.expires)}
                      </ItemDescription>
                    </ItemContent>
                  </Item>
                ))}
              </ItemGroup>
            ) : (
              <p className="p-4 type-body text-text-2">No agent keys yet. Create one on Wallet; it comes with the setup an agent needs.</p>
            )}
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>How an agent connects</PanelTitle>
            <PanelMeta>127.0.0.1:{port}</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            <p className="type-body text-text-2">The node listens on this machine only. An agent searches for a route, has the node learn one when none fits, and calls it; a listed route's fee goes on the agent's voucher only if the call passes.</p>
            <pre className="overflow-x-auto rounded-md bg-well p-3 type-code text-text-1">{example}</pre>
            <div><CopyButton value={example} label="example requests" showLabel /></div>
          </PanelBody>
        </Panel>
      </div>
    </>
  );
}
