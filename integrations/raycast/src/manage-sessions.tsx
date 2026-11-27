import {
  Action,
  ActionPanel,
  Alert,
  Color,
  Form,
  Icon,
  List,
  Toast,
  confirmAlert,
  openExtensionPreferences,
  showToast,
  useNavigation,
} from "@raycast/api";
import { useEffect, useState } from "react";
import { createNodeClient } from "./lib/client";
import type { SessionInfo } from "./lib/node";

function normalizeHost(input: string): string {
  const trimmed = input.trim();
  if (!trimmed) return "";
  try {
    if (trimmed.includes("://")) {
      return new URL(trimmed).hostname.toLowerCase();
    }
    return trimmed.replace(/^\/+|\/.*$/g, "").toLowerCase();
  } catch {
    return trimmed.toLowerCase();
  }
}

function ImportSessionForm({ onImported }: { onImported: () => Promise<void> }) {
  const { pop } = useNavigation();
  const [host, setHost] = useState("");
  const [isLoading, setIsLoading] = useState(false);

  async function handleSubmit(values: { host: string }) {
    const cleanHost = normalizeHost(values.host);
    if (!cleanHost) {
      await showToast({ style: Toast.Style.Failure, title: "Enter a domain or URL" });
      return;
    }

    setIsLoading(true);
    const toast = await showToast({
      style: Toast.Style.Animated,
      title: `Importing session for ${cleanHost}…`,
    });

    try {
      const { client } = createNodeClient();
      const res = await client.importSession(cleanHost);
      toast.style = Toast.Style.Success;
      toast.title = `Imported ${cleanHost}`;
      toast.message = `${res.cookies ?? 0} cookies synced`;
      await onImported();
      pop();
    } catch (error) {
      toast.style = Toast.Style.Failure;
      toast.title = "Import failed";
      toast.message = error instanceof Error ? error.message : String(error);
    } finally {
      setIsLoading(false);
    }
  }

  return (
    <Form
      isLoading={isLoading}
      navigationTitle="Import Signed-In Session"
      actions={
        <ActionPanel>
          <Action.SubmitForm title="Import Session" icon={Icon.Download} onSubmit={handleSubmit} />
        </ActionPanel>
      }
    >
      <Form.TextField
        id="host"
        title="Website Domain or URL"
        placeholder="github.com or https://github.com/..."
        value={host}
        onChange={setHost}
        info="Imports your signed-in browser session for this site into your local Unbrowse node."
      />
    </Form>
  );
}

export default function ManageSessionsCommand() {
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [errorText, setErrorText] = useState<string | null>(null);

  async function refreshSessions() {
    setIsLoading(true);
    setErrorText(null);
    try {
      const { client } = createNodeClient();
      const list = await client.sessions();
      setSessions(list);
    } catch (error) {
      setErrorText(error instanceof Error ? error.message : String(error));
      setSessions([]);
    } finally {
      setIsLoading(false);
    }
  }

  useEffect(() => {
    void refreshSessions();
  }, []);

  async function handleForget(host: string) {
    const confirmed = await confirmAlert({
      title: `Forget session for ${host}?`,
      message: "Unbrowse will remove stored cookies for this site from your local node.",
      primaryAction: {
        title: "Forget Session",
        style: Alert.ActionStyle.Destructive,
      },
    });
    if (!confirmed) return;

    const toast = await showToast({ style: Toast.Style.Animated, title: `Forgetting ${host}…` });
    try {
      const { client } = createNodeClient();
      await client.forgetSession(host);
      toast.style = Toast.Style.Success;
      toast.title = `Removed ${host}`;
      await refreshSessions();
    } catch (error) {
      toast.style = Toast.Style.Failure;
      toast.title = "Failed to forget session";
      toast.message = error instanceof Error ? error.message : String(error);
    }
  }

  return (
    <List
      isLoading={isLoading}
      searchBarPlaceholder="Filter signed-in site sessions…"
      actions={
        <ActionPanel>
          <Action.Push
            title="Import Session from Browser"
            icon={Icon.Download}
            target={<ImportSessionForm onImported={refreshSessions} />}
          />
          <Action title="Refresh" icon={Icon.ArrowClockwise} onAction={() => void refreshSessions()} />
          <Action title="Open Extension Preferences" icon={Icon.Gear} onAction={openExtensionPreferences} />
        </ActionPanel>
      }
    >
      {errorText ? (
        <List.EmptyView
          icon={Icon.Key}
          title="Could not load sessions"
          description={errorText}
          actions={
            <ActionPanel>
              <Action title="Retry" icon={Icon.ArrowClockwise} onAction={() => void refreshSessions()} />
              <Action title="Open Extension Preferences" icon={Icon.Gear} onAction={openExtensionPreferences} />
            </ActionPanel>
          }
        />
      ) : sessions.length === 0 && !isLoading ? (
        <List.EmptyView
          icon={Icon.Globe}
          title="No shared sessions yet"
          description="Import a signed-in site session from your browser so Unbrowse routes can authenticate without logging in again."
          actions={
            <ActionPanel>
              <Action.Push
                title="Import Session from Browser"
                icon={Icon.Download}
                target={<ImportSessionForm onImported={refreshSessions} />}
              />
            </ActionPanel>
          }
        />
      ) : (
        sessions.map((session) => (
          <List.Item
            key={session.host}
            icon={Icon.Key}
            title={session.host}
            accessories={[
              {
                tag: {
                  value: `${session.cookies} cookie${session.cookies === 1 ? "" : "s"}`,
                  color: Color.Green,
                },
              },
              ...(session.updated_at ? [{ text: session.updated_at }] : []),
            ]}
            actions={
              <ActionPanel>
                <Action.Push
                  title="Import Session from Browser"
                  icon={Icon.Download}
                  shortcut={{ modifiers: ["cmd"], key: "n" }}
                  target={<ImportSessionForm onImported={refreshSessions} />}
                />
                <Action
                  title="Re-import Session"
                  icon={Icon.ArrowClockwise}
                  onAction={async () => {
                    const toast = await showToast({
                      style: Toast.Style.Animated,
                      title: `Re-importing ${session.host}…`,
                    });
                    try {
                      const { client } = createNodeClient();
                      const res = await client.importSession(session.host);
                      toast.style = Toast.Style.Success;
                      toast.title = `Updated ${session.host}`;
                      toast.message = `${res.cookies ?? 0} cookies synced`;
                      await refreshSessions();
                    } catch (error) {
                      toast.style = Toast.Style.Failure;
                      toast.title = "Re-import failed";
                      toast.message = error instanceof Error ? error.message : String(error);
                    }
                  }}
                />
                <Action
                  title="Forget Session"
                  icon={Icon.Trash}
                  style={Action.Style.Destructive}
                  shortcut={{ modifiers: ["ctrl"], key: "x" }}
                  onAction={() => void handleForget(session.host)}
                />
                <Action
                  title="Refresh Sessions"
                  icon={Icon.ArrowClockwise}
                  shortcut={{ modifiers: ["cmd"], key: "r" }}
                  onAction={() => void refreshSessions()}
                />
              </ActionPanel>
            }
          />
        ))
      )}
    </List>
  );
}
