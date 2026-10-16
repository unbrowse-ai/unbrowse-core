import { invoke } from "@tauri-apps/api/core";

/** What the Rust core lets the window see about the root key: public values only. */
export type Identity = { address: string; created: boolean };

export function getIdentity(): Promise<Identity> {
  return invoke<Identity>("identity");
}
