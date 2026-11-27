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
  getSelectedText,
  openExtensionPreferences,
  showToast,
} from "@raycast/api";
import { useEffect, useState } from "react";
import { createNodeClient } from "./lib/client";
import { formatResultMarkdown, indicatesResponseFailure } from "./lib/node";

interface AskArguments {
  goal?: string;
  url?: string;
}

export default function AskUnbrowseCommand(props: LaunchProps<{ arguments: AskArguments }>) {
  const initialGoal = props.arguments?.goal?.trim() ?? "";
  const initialUrl = props.arguments?.url?.trim() ?? "";

  const [goal, setGoal] = useState(initialGoal);
  const [url, setUrl] = useState(initialUrl);
  const [isLoading, setIsLoading] = useState(false);
  const [result, setResult] = useState<Record<string, unknown> | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [submittedGoal, setSubmittedGoal] = useState<string>(initialGoal);

  async function runGoal(nextGoal: string, nextUrl?: string) {
    const cleanGoal = nextGoal.trim();
    if (!cleanGoal) {
      await showToast({ style: Toast.Style.Failure, title: "Enter a goal first" });
      return;
    }

    setSubmittedGoal(cleanGoal);
    setErrorText(null);
    setIsLoading(true);
    const toast = await showToast({
      style: Toast.Style.Animated,
      title: "Asking Unbrowse…",
      message: cleanGoal,
    });

    try {
      const { client } = createNodeClient();
      const res = await client.doGoal(cleanGoal, nextUrl?.trim() || undefined);
      setResult(res);
      if (indicatesResponseFailure(res)) {
        const msg =
          (typeof res.error === "string" && res.error) ||
          (res.result &&
          typeof res.result === "object" &&
          typeof (res.result as Record<string, unknown>).error === "string"
            ? String((res.result as Record<string, unknown>).error)
            : "Unbrowse returned an error");
        toast.style = Toast.Style.Failure;
        toast.title = "Unbrowse reported an error";
        toast.message = msg;
      } else {
        toast.style = Toast.Style.Success;
        toast.title = "Done";
        toast.message = typeof res.how === "string" ? `Completed via ${res.how}` : "Completed";
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setErrorText(message);
      setResult(null);
      toast.style = Toast.Style.Failure;
      toast.title = "Unbrowse request failed";
      toast.message = message;
    } finally {
      setIsLoading(false);
    }
  }

  useEffect(() => {
    if (initialGoal) {
      void runGoal(initialGoal, initialUrl);
    }
  }, []);

  if (result || errorText || (isLoading && submittedGoal)) {
    const markdown = errorText
      ? `# Request Failed\n\n> ${errorText}\n\nCheck that your local Unbrowse node is running (\`unbrowse start\`) or verify your settings in **Extension Preferences**.`
      : result
        ? formatResultMarkdown(submittedGoal || "Unbrowse Answer", result)
        : `# Asking Unbrowse…\n\n> ${submittedGoal}\n\nRunning via your local Unbrowse node without launching a full browser…`;

    const prettyJson = result ? JSON.stringify(result, null, 2) : "";
    const routeId = typeof result?.route_id === "string" ? result.route_id : undefined;
    const how = typeof result?.how === "string" ? result.how : undefined;
    const outcome = typeof result?.outcome === "string" ? result.outcome : undefined;
    const failed = result ? indicatesResponseFailure(result) : Boolean(errorText);

    return (
      <Detail
        isLoading={isLoading}
        markdown={markdown}
        metadata={
          result ? (
            <Detail.Metadata>
              <Detail.Metadata.TagList title="Status">
                <Detail.Metadata.TagList.Item
                  text={failed ? "Error" : "Success"}
                  color={failed ? Color.Red : Color.Green}
                />
                {result.possible_commit ? (
                  <Detail.Metadata.TagList.Item text="Possible Commit" color={Color.Orange} />
                ) : null}
              </Detail.Metadata.TagList>
              {how ? <Detail.Metadata.Label title="Method" text={how} /> : null}
              {outcome ? <Detail.Metadata.Label title="Outcome" text={outcome} /> : null}
              {routeId ? <Detail.Metadata.Label title="Route ID" text={routeId} /> : null}
              {url ? <Detail.Metadata.Link title="Site" target={url} text={url} /> : null}
            </Detail.Metadata>
          ) : undefined
        }
        actions={
          <ActionPanel>
            {result ? (
              <>
                <Action.CopyToClipboard title="Copy Markdown" content={markdown} />
                <Action.CopyToClipboard
                  title="Copy Raw JSON"
                  content={prettyJson}
                  shortcut={{ modifiers: ["cmd", "shift"], key: "c" }}
                />
              </>
            ) : null}
            <Action
              title="Run Again"
              icon={Icon.ArrowClockwise}
              shortcut={{ modifiers: ["cmd"], key: "r" }}
              onAction={() => void runGoal(submittedGoal, url)}
            />
            <Action
              title="Ask Another Question"
              icon={Icon.Pencil}
              shortcut={{ modifiers: ["cmd"], key: "n" }}
              onAction={() => {
                setResult(null);
                setErrorText(null);
                setSubmittedGoal("");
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
            title="Ask Unbrowse"
            icon={Icon.MagnifyingGlass}
            onSubmit={(values: { goal: string; url: string }) => {
              setGoal(values.goal);
              setUrl(values.url);
              void runGoal(values.goal, values.url);
            }}
          />
          <Action
            title="Use Selected Text as Goal"
            icon={Icon.Text}
            shortcut={{ modifiers: ["cmd", "shift"], key: "s" }}
            onAction={async () => {
              try {
                const selected = await getSelectedText();
                if (selected.trim()) setGoal(selected.trim());
              } catch {
                await showToast({ style: Toast.Style.Failure, title: "No text selected" });
              }
            }}
          />
          <Action
            title="Paste URL from Clipboard"
            icon={Icon.Link}
            shortcut={{ modifiers: ["cmd", "shift"], key: "u" }}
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
      <Form.TextArea
        id="goal"
        title="Goal"
        placeholder="e.g. Find the top 5 stories about Rust on Hacker News"
        value={goal}
        onChange={setGoal}
      />
      <Form.TextField
        id="url"
        title="Site URL (Optional)"
        placeholder="https://news.ycombinator.com"
        value={url}
        onChange={setUrl}
        info="Leave empty to let Unbrowse pick the best matching learned or network route."
      />
    </Form>
  );
}
