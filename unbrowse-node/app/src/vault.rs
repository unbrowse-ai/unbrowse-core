//! The vault (PRD US-011, US-012, FR-14, FR-18c): logins kept on this machine. A stored password lives in the
//! Keychain; a derived one is computed from the vault key, the site and a counter and never stored. `vault.json`
//! is the index (site, account, kind, counter) and holds no secret. Agents only ever get a reference.
//!
//! A reference is `vault:<site>:<account>`. An agent fills one into a page through the node's browser
//! (`fill @e3 vault:github.com:me`), and the node types the password itself, only into a page of the login's own
//! site; the walk record says the reference, never the password. A route learned from that typing keeps the
//! reference as its secret input, so every later call signs in again from the vault. `vault:new:<site>:<account>`
//! makes a login on the spot with a derived password, for signing up.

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

pub fn add(dev: bool, site: &str, account: &str, kind: &str, password: Option<&str>, who: &str) -> Result<Login, String> {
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
        who: who.into(),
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

/// A login as agents name it: `vault:<site>:<account>`, or `vault:new:<site>:<account>` for one the node makes.
#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    pub site: String,
    pub account: String,
    pub new: bool,
}

impl Ref {
    pub fn parse(s: &str) -> Option<Ref> {
        let rest = s.trim().strip_prefix("vault:")?;
        let (new, rest) = match rest.strip_prefix("new:") {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let (site, account) = rest.split_once(':')?;
        let site = clean_site(site).ok()?;
        let account = account.trim();
        (!account.is_empty()).then(|| Ref { site, account: account.to_string(), new })
    }

    /// The reference as the walk record and a route keep it.
    pub fn name(&self) -> String {
        format!("vault:{}:{}", self.site, self.account)
    }

    /// Whether this login may go to `host`: a page or a call on the login's own site.
    pub fn fits(&self, host: &str) -> bool {
        let site = unbrowse_learn::identity::site_of(&self.site);
        !site.is_empty() && unbrowse_learn::identity::site_of(host) == site
    }
}

/// The password `r` names, for the node to type or send itself. A `vault:new:` login that isn't in the vault yet
/// gets its derived password here, and is kept by [`keep_new`] once that password went in.
pub fn password_for(dev: bool, keys: &dyn KeyStore, r: &Ref) -> Result<String, String> {
    if list().iter().any(|l| l.site == r.site && l.account == r.account) {
        return reveal(dev, keys, &r.site, &r.account);
    }
    if !r.new {
        return Err(format!("{} isn't in the vault: the owner adds it in the Unbrowse app (Vault)", r.name()));
    }
    let root = RootKey::load(keys).map_err(|e| e.to_string())?;
    Ok(root.password(&r.site, 0, 20).to_string())
}

/// Keeps the login a `vault:new:` reference made, once its password was typed: a fill that failed leaves nothing.
pub fn keep_new(dev: bool, r: &Ref, who: &str) -> Result<(), String> {
    if r.new && !list().iter().any(|l| l.site == r.site && l.account == r.account) {
        add(dev, &r.site, &r.account, "derived", None, who)?;
    }
    Ok(())
}

/// The values a call sends, with every vault login filled in. A secret input bound to a login when the route was
/// learned (the login was typed from the vault then, into its own site) takes it again; a caller may name one for a
/// secret input too, if it is the route's own site's. Only a secret input takes a login: anything else a route sends,
/// the site may show to others.
pub fn fill_inputs(
    dev: bool,
    keys: &dyn KeyStore,
    route: &store::Route,
    given: &std::collections::HashMap<String, String>,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut out = given.clone();
    for (name, value) in given {
        if Ref::parse(value).is_some() && !route.inputs.iter().any(|i| &i.name == name) {
            return Err(format!("the route has no input {name} to fill a vault login into"));
        }
    }
    for i in &route.inputs {
        let (value, bound) = match (given.get(&i.name), &i.default) {
            (Some(v), _) => (v, false),
            (None, Some(d)) => (d, true),
            (None, None) => continue,
        };
        let Some(r) = Ref::parse(value) else { continue };
        if !i.secret {
            return Err(format!("{} isn't a secret input: a vault login goes only where the site checks it, never where it may show it", i.name));
        }
        if r.new {
            return Err("vault:new: makes a login while browsing a sign-up page; a call takes a login that exists".into());
        }
        if !bound && !r.fits(&route.site) {
            return Err(format!("{} is the login for {}, and this route calls {}: a login goes only to its own site", r.name(), r.site, route.site));
        }
        out.insert(i.name.clone(), password_for(dev, keys, &r)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_names_a_site_and_an_account() {
        assert_eq!(Ref::parse("vault:GitHub.com:me@x.com"), Some(Ref { site: "github.com".into(), account: "me@x.com".into(), new: false }));
        assert_eq!(Ref::parse("vault:new:shop.example:me").map(|r| (r.new, r.name())), Some((true, "vault:shop.example:me".into())));
        assert_eq!(Ref::parse("vault:github.com:"), None);
        assert_eq!(Ref::parse("vault:localhost:me"), None, "a site has a dot");
        assert_eq!(Ref::parse("hunter22"), None);
    }

    /// A login goes to its own site and its subdomains, never a lookalike.
    #[test]
    fn a_login_fits_only_its_own_site() {
        let r = Ref::parse("vault:github.com:me").unwrap();
        assert!(r.fits("github.com") && r.fits("api.github.com"));
        assert!(!r.fits("github.com.evil.example") && !r.fits("gitlab.com"));
    }
}
