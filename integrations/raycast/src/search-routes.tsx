import {
  Action,
  ActionPanel,
  Alert,
  Color,
  Detail,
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
import { formatResultMarkdown, indicatesResponseFailure, type RouteItem } from "./lib/node";

type ScopeFilter = "all" | "local" | "network" | "write";

function RouteResultView({ route, payload }: { route: RouteItem; payload: Record<string, unknown> }) {
  const markdown = formatResultMarkdown(`${route.site || route.id} — ${route.what}`, payload);
  const prettyJson = JSON.stringify(payload, null, 2);
  const failed = indicatesResponseFailure(payload);

  return (
    <Detail
      markdown={markdown}
      metadata={
        <Detail.Metadata>
          <Detail.Metadata.TagList title="Status">
            <Detail.Metadata.TagList.Item
              text={failed ? "Error" : "Success"}
              color={failed ? Color.Red : Color.Green}
            />
            {route.write ? <Detail.Metadata.TagList.Item text="Write" color={Color.Orange} /> : null}
          </Detail.Metadata.TagList>
          <Detail.Metadata.Label title="Route ID" text={route.id} />
          {route.site ? <Detail.Metadata.Label title="Site" text={route.site} /> : null}
          <Detail.Metadata.Label title="Method" text={route.method} />
        </Detail.Metadata>
      }
      actions={
        <ActionPanel>
          <Action.CopyToClipboard title="Copy Markdown" content={markdown} />
          <Action.CopyToClipboard
            title="Copy Raw JSON"
            content={prettyJson}
            shortcut={{ modifiers: ["cmd", "shift"], key: "c" }}
          />
        </ActionPanel>
      }
    />
  );
}

function RunRouteForm({ route }: { route: RouteItem }) {
  const { push } = useNavigation();
  const [fullRoute, setFullRoute] = useState<RouteItem>(route);
  const [isLoading, setIsLoading] = useState(true);
  const [extraJson, setExtraJson] = useState("{}");

  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const { client } = createNodeClient();
        const inspected = await client.inspectRoute(route.id);
        if (active) setFullRoute(inspected);
      } catch {
        // Network routes or partial metadata may not be locally inspectable; fall back to summary.
      } finally {
        if (active) setIsLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, [route.id]);

  async function handleSubmit(values: Record<string, string>) {
    const inputs: Record<string, unknown> = {};

    if (fullRoute.inputs.length > 0) {
      for (const field of fullRoute.inputs) {
        const val = values[`input:${field.name}`];
        if (val !== undefined && val !== "") {
          inputs[field.name] = val;
        }
      }
    } else if (extraJson.trim() && extraJson.trim() !== "{}") {
      try {
        const parsed = JSON.parse(extraJson);
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
          await showToast({ style: Toast.Style.Failure, title: "Inputs must be a JSON object" });
          return;
        }
        Object.assign(inputs, parsed);
      } catch {
        await showToast({ style: Toast.Style.Failure, title: "Invalid JSON in inputs" });
        return;
      }
    }

    if (fullRoute.write) {
      const ok = await confirmAlert({
        title: `Run write route on ${fullRoute.site || fullRoute.id}?`,
        message: `"${fullRoute.what}" is a write route and may modify state on the site.`,
        primaryAction: {
          title: "Run Write Route",
          style: Alert.ActionStyle.Destructive,
        },
      });
      if (!ok) return;
    }

    setIsLoading(true);
    const toast = await showToast({
      style: Toast.Style.Animated,
      title: `Calling ${fullRoute.site || fullRoute.id}…`,
    });

    try {
      const { client } = createNodeClient();
      const payload = await client.callRoute(fullRoute.id, inputs);
      if (indicatesResponseFailure(payload)) {
        toast.style = Toast.Style.Failure;
        toast.title = "Route returned an error";
      } else {
        toast.style = Toast.Style.Success;
        toast.title = "Route completed";
      }
      push(<RouteResultView route={fullRoute} payload={payload} />);
    } catch (error) {
      toast.style = Toast.Style.Failure;
      toast.title = "Route call failed";
      toast.message = error instanceof Error ? error.message : String(error);
    } finally {
      setIsLoading(false);
    }
  }

  return (
    <Form
      isLoading={isLoading}
      navigationTitle={`Run: ${fullRoute.what}`}
      actions={
        <ActionPanel>
          <Action.SubmitForm
            title={fullRoute.write ? "Run Write Route" : "Run Route"}
            icon={Icon.Play}
            onSubmit={handleSubmit}
          />
        </ActionPanel>
      }
    >
      <Form.Description
        title="Route"
        text={`${fullRoute.method} ${fullRoute.site}${fullRoute.path ? ` (${fullRoute.path})` : ""}`}
      />
      <Form.Description title="Description" text={fullRoute.what} />
      {fullRoute.write ? (
        <Form.Description
          title="Warning"
          text="This is a write route. You will be asked to confirm before execution."
        />
      ) : null}
      <Form.Separator />
      {fullRoute.inputs.length > 0 ? (
        fullRoute.inputs.map((field) =>
          field.secret ? (
            <Form.PasswordField
              key={field.name}
              id={`input:${field.name}`}
              title={field.name}
              placeholder={field.description || `Enter ${field.name}`}
            />
          ) : (
            <Form.TextField
              key={field.name}
              id={`input:${field.name}`}
              title={field.name}
              defaultValue={field.default ?? ""}
              placeholder={field.description || `Enter ${field.name}`}
            />
          ),
        )
      ) : (
        <Form.TextArea
          id="extraJson"
          title="Inputs (JSON)"
          value={extraJson}
          onChange={setExtraJson}
          placeholder='{"query": "swift"}'
          info="Optional JSON object of route inputs."
        />
      )}
    </Form>
  );
}

function InspectRouteDetail({ route }: { route: RouteItem }) {
  const [markdown, setMarkdown] = useState("Loading route details…");
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const { client } = createNodeClient();
        const inspected = await client.inspectRoute(route.id);
        if (active) {
          setMarkdown(`# ${inspected.what}\n\n\`\`\`json\n${JSON.stringify(inspected.raw, null, 2)}\n\`\`\``);
        }
      } catch (error) {
        if (active) {
          setMarkdown(
            `# ${route.what}\n\n\`\`\`json\n${JSON.stringify(route, null, 2)}\n\`\`\`\n\n> Inspect note: ${error instanceof Error ? error.message : String(error)}`,
          );
        }
      } finally {
        if (active) setIsLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, [route]);

  return (
    <Detail
      isLoading={isLoading}
      markdown={markdown}
      actions={
        <ActionPanel>
          <Action.CopyToClipboard title="Copy Route Id" content={route.id} />
          <Action.CopyToClipboard title="Copy Route JSON" content={markdown} />
        </ActionPanel>
      }
    />
  );
}

export default function SearchRoutesCommand() {
  const [searchText, setSearchText] = useState("");
  const [filter, setFilter] = useState<ScopeFilter>("all");
  const [routes, setRoutes] = useState<RouteItem[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [errorText, setErrorText] = useState<string | null>(null);

  async function loadRoutes(query: string) {
    setIsLoading(true);
    setErrorText(null);
    try {
      const { client } = createNodeClient();
      const found = await client.searchRoutes(query);
      setRoutes(found);
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      setErrorText(msg);
      setRoutes([]);
    } finally {
      setIsLoading(false);
    }
  }

  useEffect(() => {
    const timer = setTimeout(() => {
      void loadRoutes(searchText);
    }, 150);
    return () => clearTimeout(timer);
  }, [searchText]);

  const filtered = routes.filter((r) => {
    if (filter === "local") return !r.remote;
    if (filter === "network") return r.remote;
    if (filter === "write") return r.write;
    return true;
  });

  return (
    <List
      isLoading={isLoading}
      searchText={searchText}
      onSearchTextChange={setSearchText}
      searchBarPlaceholder="Search local & network Unbrowse routes…"
      throttle
      searchBarAccessory={
        <List.Dropdown tooltip="Filter Routes" value={filter} onChange={(val) => setFilter(val as ScopeFilter)}>
          <List.Dropdown.Item title="All Routes" value="all" />
          <List.Dropdown.Item title="Local Only" value="local" />
          <List.Dropdown.Item title="Network Only" value="network" />
          <List.Dropdown.Item title="Write Routes" value="write" />
        </List.Dropdown>
      }
    >
      {errorText ? (
        <List.EmptyView
          icon={Icon.ExclamationMark}
          title="Could not reach local Unbrowse node"
          description={errorText}
          actions={
            <ActionPanel>
              <Action title="Retry" icon={Icon.ArrowClockwise} onAction={() => void loadRoutes(searchText)} />
              <Action title="Open Extension Preferences" icon={Icon.Gear} onAction={openExtensionPreferences} />
            </ActionPanel>
          }
        />
      ) : filtered.length === 0 && !isLoading ? (
        <List.EmptyView
          icon={Icon.MagnifyingGlass}
          title="No matching routes"
          description="Try a different search term or walk a website to learn new routes."
        />
      ) : (
        filtered.map((route) => {
          const accessories: List.Item.Accessory[] = [];
          if (route.write) {
            accessories.push({ tag: { value: "WRITE", color: Color.Orange } });
          }
          accessories.push({
            tag: {
              value: route.remote ? "Network" : route.method,
              color: route.remote ? Color.Blue : Color.Green,
            },
          });
          if (route.inputs.length > 0) {
            accessories.push({ text: `${route.inputs.length} input${route.inputs.length === 1 ? "" : "s"}` });
          }

          return (
            <List.Item
              key={route.id}
              icon={route.remote ? Icon.Globe : Icon.Bolt}
              title={route.what}
              subtitle={route.site || route.id}
              accessories={accessories}
              actions={
                <ActionPanel>
                  <Action.Push title="Run Route" icon={Icon.Play} target={<RunRouteForm route={route} />} />
                  <Action.Push
                    title="Inspect Route"
                    icon={Icon.Eye}
                    shortcut={{ modifiers: ["cmd"], key: "i" }}
                    target={<InspectRouteDetail route={route} />}
                  />
                  <Action.CopyToClipboard
                    title="Copy Route Id"
                    content={route.id}
                    shortcut={{ modifiers: ["cmd", "shift"], key: "c" }}
                  />
                  <Action
                    title="Refresh Routes"
                    icon={Icon.ArrowClockwise}
                    shortcut={{ modifiers: ["cmd"], key: "r" }}
                    onAction={() => void loadRoutes(searchText)}
                  />
                  <Action title="Open Extension Preferences" icon={Icon.Gear} onAction={openExtensionPreferences} />
                </ActionPanel>
              }
            />
          );
        })
      )}
    </List>
  );
}
