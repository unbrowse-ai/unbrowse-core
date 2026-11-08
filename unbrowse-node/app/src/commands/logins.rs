//! The owner's commands over the vault, through the node's key.

use unbrowse_core::KeyStore;

use crate::node::St;
use crate::rootkey::vault_keep;
use crate::{applinks, owner_dialog, vault};

pub(crate) fn vault_list() -> Vec<vault::Login> {
    vault::list()
}

/// The vault's store for the window's commands, with the node's key once the Keychain has handed it over.
pub(crate) fn node_vault(node: St) -> Result<vault::Keep, String> {
    vault_keep(node.key().map(|k| k as &dyn KeyStore))
}

/// The window's import. A login saved in an app asks the web which site it belongs to, off the node's async threads.
pub(crate) async fn vault_import(node: St<'_>, text: String) -> Result<vault::Imported, String> {
    let keep = node_vault(node)?;
    let n = node.clone();
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut apps = applinks::AppSites::new();
        // The owner confirms which site each app's logins go to, in the node's own question.
        vault::import_confirming_apps(&keep, &text, "You", &mut |a| apps.site(a), &mut |q| rt.block_on(owner_dialog::ask(n.key().ok(), q)))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn vault_add(node: St, site: String, account: String, kind: String, password: Option<String>) -> Result<vault::Login, String> {
    vault::add(&node_vault(node)?, &site, &account, &kind, password.as_deref(), "You")
}

pub(crate) fn vault_remove(node: St, site: String, account: String) -> Result<(), String> {
    vault::remove(&node_vault(node)?, &site, &account)
}

pub(crate) fn vault_reveal(node: St, site: String, account: String) -> Result<String, String> {
    vault::reveal(&node_vault(node)?, node.key()?, &site, &account)
}

pub(crate) fn vault_rotate(site: String, account: String) -> Result<vault::Login, String> {
    vault::rotate(&site, &account)
}

// ---- the recovery phrase ----
