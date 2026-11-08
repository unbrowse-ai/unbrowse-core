"use client";

import { atom } from "jotai";
import { useAtom } from "jotai/react";
import { useCallback, useEffect, useState } from "react";
import { runCli } from "@/lib/cli-output";
import {
  type SessionSettings,
  type SettingsBook,
  confirmSetting,
  settingsFor,
  settingsKey,
  withSetting,
} from "@/lib/session-settings";

/** Outlives the panels, which unmount with their tab and change with the session. */
export const sessionSettingsAtom = atom<SettingsBook>({});

/**
 * A session's settings, and `apply`, which runs a command and records its change
 * only once it took. `error` says why the last one didn't, until the session changes.
 */
export function useSessionSetting(session: string, port: number) {
  const [book, setBook] = useAtom(sessionSettingsAtom);
  const [error, setError] = useState("");
  const key = settingsKey(session, port);

  useEffect(() => setError(""), [key]);

  const apply = useCallback(
    async (args: string[], change: Partial<SessionSettings>) => {
      setError(
        await confirmSetting(
          () => runCli(args),
          () => setBook((prev) => withSetting(prev, key, change)),
        ),
      );
    },
    [key, setBook],
  );

  return { settings: settingsFor(book, key), apply, error };
}
