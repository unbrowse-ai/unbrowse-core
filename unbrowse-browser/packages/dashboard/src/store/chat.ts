"use client";

import { atom } from "jotai";
import { useEffect } from "react";
import { useAtomCallback } from "jotai/utils";
import { useCallback } from "react";

function getChatStatusUrl(): string {
  return "/api/chat/status";
}

export function getChatApiUrl(): string {
  return "/api/chat";
}

export function getModelsApiUrl(): string {
  return "/api/models";
}

export interface ModelInfo {
  id: string;
  name?: string;
  owned_by?: string;
  context_window?: number;
}

const DEFAULT_MODEL = "anthropic/claude-sonnet-4.6";

export const chatEnabledAtom = atom(false);
/** The server's default model. */
export const chatModelAtom = atom<string | undefined>(undefined);
const pickedModelAtom = atom<string | undefined>(undefined);
/** The model every chat sends: the one picked, else the server's default. */
export const selectedModelAtom = atom(
  (get) => get(pickedModelAtom) ?? get(chatModelAtom) ?? DEFAULT_MODEL,
  (_get, set, model: string) => set(pickedModelAtom, model),
);
export const availableModelsAtom = atom<ModelInfo[]>([]);

export function useChatStatusSync() {
  const fetchStatus = useAtomCallback(
    useCallback(async (_get, set) => {
      try {
        const resp = await fetch(getChatStatusUrl());
        if (resp.ok) {
          const data = await resp.json();
          set(chatEnabledAtom, !!data.enabled);
          if (data.model) set(chatModelAtom, data.model);
        }
      } catch {
        set(chatEnabledAtom, false);
      }
      try {
        const resp = await fetch(getModelsApiUrl());
        if (resp.ok) {
          const data = await resp.json();
          if (Array.isArray(data?.data)) {
            const models: ModelInfo[] = data.data.map((m: Record<string, unknown>) => ({
              id: m.id as string,
              name: (m.name as string) || undefined,
              owned_by: (m.owned_by as string) || undefined,
              context_window: typeof m.context_window === "number" ? m.context_window : undefined,
            }));
            models.sort((a, b) => a.id.localeCompare(b.id));
            set(availableModelsAtom, models);
          }
        }
      } catch {
        // models fetch failed, leave empty
      }
    }, []),
  );

  useEffect(() => {
    fetchStatus();
  }, [fetchStatus]);
}
