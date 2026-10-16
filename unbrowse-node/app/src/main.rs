#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::Serialize;
use tauri::Manager;
use unbrowse_core::{load_or_create, KeychainStore};

/// Dev builds keep their key under a separate Keychain item, so testing never touches a
/// real identity.
const KEYCHAIN_SERVICE: &str =
    if cfg!(debug_assertions) { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };
const KEYCHAIN_ACCOUNT: &str = "root-key";

/// What the window may know about the identity: public values only.
#[derive(Clone, Serialize)]
struct IdentityView {
    address: String,
    created: bool,
}

struct Core {
    identity: Result<IdentityView, String>,
}

fn open_identity() -> Result<IdentityView, String> {
    let store = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?;
    let id = load_or_create(&store).map_err(|e| e.to_string())?;
    Ok(IdentityView { address: id.address.to_checksum(), created: id.created })
}

#[tauri::command]
fn identity(core: tauri::State<'_, Core>) -> Result<IdentityView, String> {
    core.identity.clone()
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            app.manage(Core { identity: open_identity() });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![identity])
        .run(tauri::generate_context!())
        .expect("error while running Unbrowse");
}
