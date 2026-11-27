import { Icon, LaunchType, MenuBarExtra, launchCommand, openExtensionPreferences } from "@raycast/api";
import { useEffect, useState } from "react";
import { createNodeClient } from "./lib/client";

interface StatusSnapshot {
  online: boolean;
  routeCount: number | null;
  nodeUrl: string;
  tokenSource: string;
}

export default function NodeStatusCommand() {
  const [status, setStatus] = useState<StatusSnapshot>({
    online: false,
    routeCount: null,
    nodeUrl: "http://127.0.0.1:7788",
    tokenSource: "missing",
  });
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    let active = true;
    (async () => {
      const { client, config } = createNodeClient();
      const health = await client.health();
      let routeCount: number | null = null;
      if (health.ok && config.agentToken) {
        try {
          const routes = await client.searchRoutes("");
          routeCount = routes.length;
        } catch {
          routeCount = null;
        }
      }
      if (active) {
        setStatus({
          online: health.ok,
          routeCount,
          nodeUrl: config.nodeUrl,
          tokenSource: config.agentTokenSource,
        });
        setIsLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  const title = status.online ? (status.routeCount !== null ? `${status.routeCount}` : "On") : "Off";

  return (
    <MenuBarExtra
      icon={status.online ? Icon.Bolt : Icon.BoltDisabled}
      title={title}
      tooltip={
        status.online ? `Unbrowse node connected (${status.nodeUrl})` : `Unbrowse node offline (${status.nodeUrl})`
      }
      isLoading={isLoading}
    >
      <MenuBarExtra.Section title="Local Unbrowse Node">
        <MenuBarExtra.Item
          icon={status.online ? Icon.CheckCircle : Icon.XMarkCircle}
          title={status.online ? "Connected" : "Offline"}
          subtitle={status.nodeUrl}
        />
        {status.routeCount !== null ? (
          <MenuBarExtra.Item
            icon={Icon.List}
            title={`${status.routeCount} learned route${status.routeCount === 1 ? "" : "s"}`}
          />
        ) : null}
        <MenuBarExtra.Item icon={Icon.Key} title={`Token: ${status.tokenSource}`} />
      </MenuBarExtra.Section>

      <MenuBarExtra.Section title="Quick Actions">
        <MenuBarExtra.Item
          icon={Icon.MagnifyingGlass}
          title="Ask Unbrowse…"
          onAction={() => void launchCommand({ name: "ask-unbrowse", type: LaunchType.UserInitiated })}
        />
        <MenuBarExtra.Item
          icon={Icon.Bolt}
          title="Search Routes…"
          onAction={() => void launchCommand({ name: "search-routes", type: LaunchType.UserInitiated })}
        />
        <MenuBarExtra.Item
          icon={Icon.Globe}
          title="Walk & Learn Site…"
          onAction={() => void launchCommand({ name: "walk-site", type: LaunchType.UserInitiated })}
        />
        <MenuBarExtra.Item
          icon={Icon.Key}
          title="Manage Site Sessions…"
          onAction={() => void launchCommand({ name: "manage-sessions", type: LaunchType.UserInitiated })}
        />
      </MenuBarExtra.Section>

      <MenuBarExtra.Section>
        <MenuBarExtra.Item icon={Icon.Gear} title="Extension Preferences…" onAction={openExtensionPreferences} />
      </MenuBarExtra.Section>
    </MenuBarExtra>
  );
}
