import {
  Action,
  ActionPanel,
  Clipboard,
  Color,
  Detail,
  Form,
  Icon,
  LaunchProps,
  Toast,
  openExtensionPreferences,
  showToast,
} from "@raycast/api";
import { useState } from "react";
import { createNodeClient } from "./lib/client";
import { formatResultMarkdown, indicatesResponseFailure } from "./lib/node";

interface WalkArguments {
  url?: string;
}

export default function WalkSiteCommand(props: LaunchProps<{ arguments: WalkArguments }>) {
  const [url, setUrl] = useState(props.arguments?.url?.trim() ?? "");
  const [goal, setGoal] = useState("");
  const [isLoading, setIsLoading] = useState(false);
  const [result, setResult] = useState<Record<string, unknown> | null>(null);

  async function runWalk(targetUrl: string, targetGoal?: string) {
    const cleanUrl = targetUrl.trim();
    if (!cleanUrl || (!cleanUrl.startsWith("http://") && !cleanUrl.startsWith("https://"))) {
      await showToast({
        style: Toast.Style.Failure,
        title: "Enter a valid http:// or https:// URL",
      });
      return;
    }

    setIsLoading(true);
    const toast = await showToast({
      style: Toast.Style.Animated,
      title: "Walking site…",
      message: cleanUrl,
    });

    try {
      const { client } = createNodeClient();
      const res = await client.walkPage(cleanUrl, targetGoal?.trim() || undefined);
      setResult(res);
      if (indicatesResponseFailure(res)) {
        toast.style = Toast.Style.Failure;
        toast.title = "Walk finished with an error";
      } else {
        toast.style = Toast.Style.Success;
        toast.title = "Site walked";
      }
    } catch (error) {
      toast.style = Toast.Style.Failure;
      toast.title = "Walk failed";
      toast.message = error instanceof Error ? error.message : String(error);
    } finally {
      setIsLoading(false);
    }
  }

  if (result) {
    const markdown = formatResultMarkdown(`Walked ${url}`, result);
    const prettyJson = JSON.stringify(result, null, 2);
    const failed = indicatesResponseFailure(result);

    return (
      <Detail
        markdown={markdown}
        metadata={
          <Detail.Metadata>
            <Detail.Metadata.TagList title="Status">
              <Detail.Metadata.TagList.Item
                text={failed ? "Error" : "Learned"}
                color={failed ? Color.Red : Color.Green}
              />
            </Detail.Metadata.TagList>
            <Detail.Metadata.Link title="URL" target={url} text={url} />
          </Detail.Metadata>
        }
        actions={
          <ActionPanel>
            <Action.CopyToClipboard title="Copy Raw JSON" content={prettyJson} />
            <Action
              title="Walk Another Site"
              icon={Icon.Globe}
              onAction={() => {
                setResult(null);
              }}
            />
            <Action title="Open Extension Preferences" icon={Icon.Gear} onAction={openExtensionPreferences} />
          </ActionPanel>
        }
      />
    );
  }

  return (
    <Form
      isLoading={isLoading}
      actions={
        <ActionPanel>
          <Action.SubmitForm
            title="Walk & Learn Site"
            icon={Icon.Globe}
            onSubmit={(values: { url: string; goal: string }) => {
              setUrl(values.url);
              setGoal(values.goal);
              void runWalk(values.url, values.goal);
            }}
          />
          <Action
            title="Paste URL from Clipboard"
            icon={Icon.Link}
            shortcut={{ modifiers: ["cmd", "shift"], key: "v" }}
            onAction={async () => {
              const text = (await Clipboard.readText())?.trim() ?? "";
              if (text.startsWith("http://") || text.startsWith("https://")) {
                setUrl(text);
              } else {
                await showToast({ style: Toast.Style.Failure, title: "Clipboard does not contain an HTTP(S) URL" });
              }
            }}
          />
          <Action title="Open Extension Preferences" icon={Icon.Gear} onAction={openExtensionPreferences} />
        </ActionPanel>
      }
    >
      <Form.TextField id="url" title="Website URL" placeholder="https://example.com" value={url} onChange={setUrl} />
      <Form.TextField
        id="goal"
        title="Goal (Optional)"
        placeholder="e.g. Search catalog items"
        value={goal}
        onChange={setGoal}
        info="Optional hint to help Unbrowse focus on the specific API calls you care about."
      />
    </Form>
  );
}
