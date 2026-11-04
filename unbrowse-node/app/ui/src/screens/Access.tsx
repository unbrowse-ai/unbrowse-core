import { CopyButton } from "@/components/quartz/ui/copy-button";
import { Item, ItemContent, ItemDescription, ItemGroup, ItemTitle } from "@/components/quartz/ui/item";
import { PageHeader, PageHeaderContent, PageHeaderRow, PageHeaderTitle } from "@/components/quartz/ui/page-header";
import { Panel, PanelBody, PanelHeader, PanelMeta, PanelTitle } from "@/components/quartz/ui/panel";
import type { Agent } from "../core";
import { useLive, useNode } from "../node";
import { date, usd } from "../lib/money";

export function Access() {
  const node = useNode();
  const agents = useLive<Agent[]>("agents_list");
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
          </PageHeaderContent>
        </PageHeaderRow>
      </PageHeader>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel>
          <PanelHeader>
            <PanelTitle>Agents</PanelTitle>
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
                        Daily limit {usd(a.cap_usdc)}, key expires {date(a.expires)}
                      </ItemDescription>
                    </ItemContent>
                  </Item>
                ))}
              </ItemGroup>
            ) : (
              <p className="p-4 type-body text-text-2">No agents yet. Add one on Money.</p>
            )}
          </PanelBody>
        </Panel>

        <Panel>
          <PanelHeader>
            <PanelTitle>Connect an agent</PanelTitle>
            <PanelMeta>127.0.0.1:{port}</PanelMeta>
          </PanelHeader>
          <PanelBody className="gap-3 p-4">
            <pre className="overflow-x-auto rounded-md bg-well p-3 type-code text-text-1">{example}</pre>
            <div><CopyButton value={example} label="example requests" showLabel /></div>
          </PanelBody>
        </Panel>
      </div>
    </>
  );
}
