"use client";

import { Provider, createStore } from "jotai";

/** The page's one store, so a chat can read the model outside React. */
export const dashboardStore = createStore();

export function JotaiProvider({ children }: { children: React.ReactNode }) {
  return <Provider store={dashboardStore}>{children}</Provider>;
}
