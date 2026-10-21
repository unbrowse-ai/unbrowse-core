//! The vault (PRD US-011, US-012, FR-14, FR-18c): logins kept on this machine. A stored password lives in the
//! Keychain; a derived one is computed from the vault key, the site and a counter and never stored. `vault.json`
//! is the index (site, account, kind, counter) and holds no secret. Agents only ever get a reference.

use serde::{Deserialize, Serialize};
use unbrowse_core::{KeyStore, RootKey};

use crate::store::{self, Activity};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Login {
    pub site: String,
    pub account: String,
    /// "derived" or "stored" (website passkeys arrive with the browser's WebAuthn hook).
    pub kind: String,
    #[serde(default)]
    pub counter: u32,
    pub created: u64,
}

fn path() -> std::path::PathBuf {
    store::home().join("vault.json")
}

pub fn list() -> Vec<Login> {
    store::read_json(&path())
}

fn service(dev: bool) -> &'static str {
    if dev { "network.unbrowse.node.dev.vault" } else { "network.unbrowse.node.vault" }
}

fn entry(dev: bool, site: &str, account: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(service(dev), &format!("{site}|{account}")).map_err(|e| e.to_string())
}

fn clean_site(site: &str) -> Result<String, String> {
    let s = site.trim().trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or_default().to_ascii_lowercase();
    if s.is_empty() || !s.contains('.') {
        return Err("enter the site's address, like github.com".into());
    }
    Ok(s)
}

pub fn add(dev: bool, site: &str, account: &str, kind: &str, password: Option<&str>) -> Result<Login, String> {
    let site = clean_site(site)?;
    let account = account.trim().to_string();
    if account.is_empty() {
        return Err("enter the account name".into());
    }
    let mut all = list();
    if all.iter().any(|l| l.site == site && l.account == account) {
        return Err(format!("{account} on {site} is already in the vault"));
    }
    match kind {
        "stored" => {
            let pw = password.filter(|p| !p.is_empty()).ok_or("enter the password to store")?;
            entry(dev, &site, &account)?.set_password(pw).map_err(|e| e.to_string())?;
        }
        "derived" => {}
        _ => return Err("a login is derived or stored".into()),
    }
    let login = Login { site: site.clone(), account, kind: kind.to_string(), counter: 0, created: store::now() };
    all.push(login.clone());
    store::write_json(&path(), &all)?;
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site,
        what: format!("Added a {} login", if kind == "derived" { "derived-password" } else { "stored-password" }),
        kind: "vault".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    Ok(login)
}

pub fn remove(dev: bool, site: &str, account: &str) -> Result<(), String> {
    let mut all = list();
    let before = all.len();
    all.retain(|l| !(l.site == site && l.account == account));
    if all.len() == before {
        return Err("no such login".into());
    }
    let _ = entry(dev, site, account).and_then(|e| e.delete_credential().map_err(|e| e.to_string()));
    store::write_json(&path(), &all)
}

/// The password, for the owner who asked to see it. Never sent to an agent.
pub fn reveal(dev: bool, keys: &dyn KeyStore, site: &str, account: &str) -> Result<String, String> {
    let l = list().into_iter().find(|l| l.site == site && l.account == account).ok_or("no such login")?;
    if l.kind == "derived" {
        let root = RootKey::load(keys).map_err(|e| e.to_string())?;
        return Ok(root.password(&l.site, l.counter, 20).to_string());
    }
    entry(dev, site, account)?.get_password().map_err(|e| e.to_string())
}

/// Rotates a derived password: the counter goes up, so the next one is new and the old one is gone.
pub fn rotate(site: &str, account: &str) -> Result<Login, String> {
    let mut all = list();
    let l = all.iter_mut().find(|l| l.site == site && l.account == account).ok_or("no such login")?;
    if l.kind != "derived" {
        return Err("only derived passwords rotate here".into());
    }
    l.counter += 1;
    let out = l.clone();
    store::write_json(&path(), &all)?;
    Ok(out)
}
