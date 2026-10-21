import { invoke } from "@tauri-apps/api/core";

/** What the Rust core lets the window see about the root key: public values only. */
export type Identity = { address: string; created: boolean };
export type NodeInfo = { name: string; version: string };
/** A site the node's browser has walked, with the time of its last walk in seconds. */
export type Site = { host: string; walked: number | null };
/** A live session the core holds. The window learns how many cookies, never what they are. */
export type Session = { host: string; cookies: number; updated: number | null };

/** True inside the desktop app; false in a plain browser, where the screens show the demo snapshot. */
export const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export function getIdentity(): Promise<Identity> {
  return invoke<Identity>("identity");
}

export function getNodeInfo(): Promise<NodeInfo> {
  return invoke<NodeInfo>("node_info");
}

export function getSites(): Promise<Site[]> {
  return invoke<Site[]>("sites");
}

export function getSessions(): Promise<Session[]> {
  return invoke<Session[]>("sessions");
}

export function forgetSession(host: string): Promise<void> {
  return invoke<void>("forget_session", { host });
}
