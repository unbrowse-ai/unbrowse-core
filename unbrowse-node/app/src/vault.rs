//! The vault (PRD US-011, US-012, FR-14, FR-18c): logins kept on this machine. A stored password lives in the
//! Keychain; a derived one is computed from the vault key, the site and a counter and never stored. `vault.json`
//! is the index (site, account, kind, counter) and holds no secret. Agents only ever get a reference.
//!
//! A reference is `vault:<site>:<account>`. An agent fills one into a page through the node's browser
//! (`fill @e3 vault:github.com:me`), and the node types the password itself, only into a page of the login's own
//! site; the walk record says the reference, never the password. A route learned from that typing keeps the
//! reference as its secret input, so every later call signs in again from the vault. `vault:new:<site>:<account>`
//! makes a login on the spot with a derived password, for signing up.
//!
//! A login can keep the key for its site's one-time codes too (two-step sign-in). `vault:code:<site>:<account>` names
//! the code: the node makes it from the key when it types it, so an agent gets past both steps holding neither the
//! key nor a code. A code an agent could read is one it could be talked into handing over.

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
    /// Whether the Keychain holds a one-time code key for this login.
    #[serde(default)]
    pub code: bool,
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

/// Where a login's one-time code key is kept: a Keychain item of its own, apart from the password.
fn code_entry(dev: bool, site: &str, account: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(&format!("{}.code", service(dev)), &format!("{site}|{account}")).map_err(|e| e.to_string())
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
    let login = Login { site: site.clone(), account, kind: kind.to_string(), counter: 0, created: store::now(), code: false };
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
    let _ = code_entry(dev, site, account).and_then(|e| e.delete_credential().map_err(|e| e.to_string()));
    store::write_json(&path(), &all)
}

/// Keeps the one-time code key for a login: the `otpauth://` address or the secret the site showed when two-step
/// sign-in was turned on. Read before it is kept, so a key that makes no codes is refused here, not at sign-in.
pub fn set_code(dev: bool, site: &str, account: &str, key: &str, who: &str) -> Result<Login, String> {
    unbrowse_core::CodeKey::parse(key).ok_or("that isn't a one-time code key: paste the otpauth:// address or the secret the site showed")?;
    let mut all = list();
    let l = all.iter_mut().find(|l| l.site == site && l.account == account).ok_or("no such login")?;
    code_entry(dev, site, account)?.set_password(key.trim()).map_err(|e| e.to_string())?;
    l.code = true;
    let out = l.clone();
    store::write_json(&path(), &all)?;
    store::log_activity(&Activity {
        at: store::now(),
        who: who.into(),
        site: site.to_string(),
        what: "Kept a one-time code key".into(),
        kind: "vault".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    Ok(out)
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

/// A login as agents name it: `vault:<site>:<account>`, `vault:new:<site>:<account>` for one the node makes, or
/// `vault:code:<site>:<account>` for its one-time code.
#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    pub site: String,
    pub account: String,
    pub new: bool,
    /// The login's one-time code, not its password.
    pub code: bool,
}

impl Ref {
    pub fn parse(s: &str) -> Option<Ref> {
        let rest = s.trim().strip_prefix("vault:")?;
        let (new, code, rest) = match (rest.strip_prefix("new:"), rest.strip_prefix("code:")) {
            (Some(r), _) => (true, false, r),
            (_, Some(r)) => (false, true, r),
            _ => (false, false, rest),
        };
        let (host, after) = rest.split_once(':')?;
        // A numeric segment right after the host is the site's port, not the account
        // (vault:example.org:2083:admin names the login on example.org:2083).
        let (site, account) = match after.split_once(':') {
            Some((port, acct)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => (format!("{host}:{port}"), acct),
            _ => (host.to_string(), after),
        };
        let site = clean_site(&site).ok()?;
        let account = account.trim();
        (!account.is_empty()).then(|| Ref { site, account: account.to_string(), new, code })
    }

    /// The reference as the walk record and a route keep it.
    pub fn name(&self) -> String {
        if self.code {
            return format!("vault:code:{}:{}", self.site, self.account);
        }
        format!("vault:{}:{}", self.site, self.account)
    }

    /// Whether this login may go to `host`: a page or a call on the login's own site. Port-blind; use
    /// [`fits_page`](Ref::fits_page) at fill time, where the page's full origin is known.
    pub fn fits(&self, host: &str) -> bool {
        let site = unbrowse_learn::identity::site_of(&self.site);
        !site.is_empty() && unbrowse_learn::identity::site_of(host) == site
    }

    /// The port a port-scoped reference names (`example.org:2083` -> 2083), if any.
    pub fn port(&self) -> Option<u16> {
        self.site.rsplit_once(':').and_then(|(_, p)| p.parse().ok())
    }

    /// Whether this login may be typed into the page at `page_url`: a page on the login's own site that came over
    /// https, since a cleartext page is anyone's on the way to write, its form's target included. A port-scoped login
    /// (`example.org:2083`) fills only that port as well. This is the fill-time check; the page's full address is
    /// known here, so the port and scheme are not dropped.
    pub fn fits_page(&self, page_url: &str) -> bool {
        let Ok(u) = url::Url::parse(page_url) else { return false };
        let Some(host) = u.host_str() else { return false };
        u.scheme() == "https" && self.fits(host) && self.port().is_none_or(|port| u.port() == Some(port))
    }
}

/// The secret `r` names, for the node to type or send itself: the login's password, or its one-time code as of now.
/// A `vault:new:` login that isn't in the vault yet gets its derived password here, and is kept by [`keep_new`] once
/// that password went in.
pub fn secret_for(dev: bool, keys: &dyn KeyStore, r: &Ref) -> Result<String, String> {
    if r.code {
        let l = list().into_iter().find(|l| l.site == r.site && l.account == r.account && l.code);
        l.ok_or(format!("{} has no one-time code key in the vault: the owner adds it in the Unbrowse app (Vault)", r.name()))?;
        let key = code_entry(dev, &r.site, &r.account)?.get_password().map_err(|e| e.to_string())?;
        let key = unbrowse_core::CodeKey::parse(&key).ok_or("the kept one-time code key no longer reads")?;
        return Ok(key.now().to_string());
    }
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

/// The values a call sends, and the secrets filled into them from the vault, each beside the reference that named
/// it: whatever the call hands back says the reference where the site said the secret.
#[derive(Clone, Debug, Default)]
pub struct Filled {
    pub values: std::collections::HashMap<String, String>,
    /// (the secret, the reference that named it)
    pub secrets: Vec<(String, String)>,
}

impl Filled {
    /// Values a caller sent with nothing filled from the vault.
    pub fn plain(values: std::collections::HashMap<String, String>) -> Self {
        Filled { values, secrets: Vec::new() }
    }
}

/// Every place a call of `route` sends input `name`, as an address: each request whose fields take it, or the socket
/// whose frame carries it.
fn destinations(route: &store::Route, name: &str) -> Vec<String> {
    if let Some(s) = &route.socket {
        let carries = s.frame.iter().any(|p| matches!(p, store::Piece::Input { name: n } if n == name));
        return if carries { vec![s.url.clone()] } else { Vec::new() };
    }
    route
        .graph
        .steps
        .iter()
        .filter(|s| s.fields.iter().any(|f| matches!(&f.class, unbrowse_learn::Class::Input { name: n, .. } if n == name)))
        .map(|s| s.url.clone())
        .collect()
}

/// Whether a login may be sent to `address`: over an encrypted connection, to a host on the login's own site.
fn may_carry(r: &Ref, address: &str) -> bool {
    let Ok(u) = url::Url::parse(&address.replace('{', "%7B").replace('}', "%7D")) else { return false };
    matches!(u.scheme(), "https" | "wss") && u.host_str().is_some_and(|h| r.fits(h))
}

/// The values a call sends, with every vault login filled in. A secret input bound to a login when the route was
/// learned (the login was typed from the vault then, into its own site) takes it again; a caller may name one for a
/// secret input too. Either way the login goes only where every request (or socket) that carries it is on the
/// login's own site, over an encrypted connection. Only a secret input takes a login: anything else a route sends,
/// the site may show to others.
pub fn fill_inputs(dev: bool, keys: &dyn KeyStore, route: &store::Route, given: &std::collections::HashMap<String, String>) -> Result<Filled, String> {
    let mut out = given.clone();
    let mut secrets = Vec::new();
    for (name, value) in given {
        if Ref::parse(value).is_some() && !route.inputs.iter().any(|i| &i.name == name) {
            return Err(format!("the route has no input {name} to fill a vault login into"));
        }
    }
    for i in &route.inputs {
        let Some(value) = given.get(&i.name).or(i.default.as_ref()) else { continue };
        let Some(r) = Ref::parse(value) else { continue };
        if !i.secret {
            return Err(format!("{} isn't a secret input: a vault login goes only where the site checks it, never where it may show it", i.name));
        }
        if r.new {
            return Err("vault:new: makes a login while browsing a sign-up page; a call takes a login that exists".into());
        }
        if !r.fits(&route.site) {
            return Err(format!("{} is the login for {}, and this route calls {}: a login goes only to its own site", r.name(), r.site, route.site));
        }
        if let Some(to) = destinations(route, &i.name).into_iter().find(|to| !may_carry(&r, to)) {
            return Err(format!("{} is the login for {}, and this route sends {} to {to}: a login goes only to its own site, encrypted", r.name(), r.site, i.name));
        }
        let secret = secret_for(dev, keys, &r)?;
        secrets.push((secret.clone(), r.name()));
        out.insert(i.name.clone(), secret);
    }
    Ok(Filled { values: out, secrets })
}

/// One login read from an export.
#[derive(Debug, PartialEq)]
pub struct Exported {
    pub site: String,
    pub account: String,
    pub password: String,
    /// The one-time code key the exporter kept with the login, if it kept one.
    pub code: Option<String>,
}

/// What an import did. Rows it left out are counted by why, never listed: a row is a password.
#[derive(Debug, Default, Serialize)]
pub struct Imported {
    pub added: usize,
    /// Of those, the logins that came with a one-time code key.
    pub codes: usize,
    /// Already in the vault, or in the file twice: the vault's own is kept.
    pub known: usize,
    pub skipped: Vec<Skipped>,
}

/// Rows an import left out, and why.
#[derive(Debug, Serialize)]
pub struct Skipped {
    pub why: String,
    pub count: usize,
}

/// The logins in a CSV a browser or a password manager exported. Every exporter writes one header row and one row
/// per login, and names its columns its own way (`url`, `login_uri`, `Web Site`; `username`, `login_username`,
/// `Login Name`), so the columns are found by what their names say: the page's address, the account, the password.
/// A row without an address on the web (an app's login, a note), an account or a password is left out and counted.
pub fn read_export(text: &str) -> Result<(Vec<Exported>, Vec<(String, usize)>), String> {
    let rows = csv_rows(text.trim_start_matches('\u{feff}'));
    let header = rows.first().ok_or("the file is empty")?;
    let names: Vec<String> = header.iter().map(|h| h.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()).collect();
    // Names in the order they say it most plainly: a column named `account` is a title in one export and the
    // username in another, so a `username` or `login name` column wins over it.
    let column = |exact: &[&str], part: &[&str], not: &[Option<usize>]| {
        let free = |i: &usize| !not.contains(&Some(*i));
        exact
            .iter()
            .find_map(|e| (0..names.len()).filter(free).find(|&i| names[i] == *e))
            .or_else(|| part.iter().find_map(|p| (0..names.len()).filter(free).find(|&i| names[i].contains(p))))
    };
    let password = column(&["password", "loginpassword", "pass", "passwd"], &["password"], &[]);
    let url = column(&["url", "loginuri", "uri", "website", "websiteurl", "site", "origin", "address"], &["url", "uri", "website"], &[password]);
    let account = column(&["username", "loginusername", "user", "login", "loginname", "email", "emailaddress", "account"], &["username", "user", "email", "login"], &[password, url]);
    // The one-time code key, where an exporter keeps one: `totp`, `login_totp`, `OTPAuth`, `otpSecret`.
    let code = column(&["totp", "logintotp", "otpauth", "otpsecret", "otp"], &["totp", "otp"], &[password, url, account]);
    let (Some(url), Some(account), Some(password)) = (url, account, password) else {
        return Err("this isn't a password export: it needs columns for the site's address, the username and the password".into());
    };
    let (mut out, mut skipped) = (Vec::new(), Vec::<(String, usize)>::new());
    let mut skip = |why: &str| match skipped.iter_mut().find(|(w, _)| w == why) {
        Some((_, n)) => *n += 1,
        None => skipped.push((why.to_string(), 1)),
    };
    for row in rows.iter().skip(1).filter(|r| r.iter().any(|c| !c.trim().is_empty())) {
        let cell = |i: usize| row.get(i).map(|c| c.trim()).unwrap_or_default();
        let Some(site) = web_site(cell(url)) else {
            skip("no address on the web (an app's login or a note)");
            continue;
        };
        if cell(account).is_empty() {
            skip("no username");
            continue;
        }
        let pw = row.get(password).map(String::as_str).unwrap_or_default();
        if pw.is_empty() {
            skip("no password");
            continue;
        }
        let code = code.map(cell).filter(|c| !c.is_empty()).map(String::from);
        out.push(Exported { site, account: cell(account).to_string(), password: pw.to_string(), code });
    }
    Ok((out, skipped))
}

/// The site a saved login's address names: its host, without `www.`, for an http(s) page only.
fn web_site(address: &str) -> Option<String> {
    let with_scheme = if address.contains("://") { address.to_string() } else { format!("https://{address}") };
    let u = url::Url::parse(&with_scheme).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    let host = u.host_str()?.trim_start_matches("www.");
    clean_site(host).ok()
}

/// The rows of a CSV: commas between cells, a cell in double quotes may hold commas, line breaks and `""` for a quote.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            ('"', true) => quoted = false,
            ('"', false) if cell.is_empty() => quoted = true,
            (',', false) => row.push(std::mem::take(&mut cell)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            (c, _) => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

/// Imports an export into the vault: each login's password goes into the Keychain, as a stored login. A login the
/// vault already has keeps the vault's password.
pub fn import(dev: bool, text: &str, who: &str) -> Result<Imported, String> {
    let (logins, mut skipped) = read_export(text)?;
    let mut all = list();
    let mut done = Imported::default();
    for l in logins {
        if all.iter().any(|k| k.site == l.site && k.account == l.account) {
            done.known += 1;
            continue;
        }
        if entry(dev, &l.site, &l.account).and_then(|e| e.set_password(&l.password).map_err(|e| e.to_string())).is_err() {
            match skipped.iter_mut().find(|(w, _)| w == "the Keychain refused it") {
                Some((_, n)) => *n += 1,
                None => skipped.push(("the Keychain refused it".into(), 1)),
            }
            continue;
        }
        // A code key that makes no codes (a counter-based or vendor one) leaves the login, without it.
        let code = l.code.as_deref().filter(|c| unbrowse_core::CodeKey::parse(c).is_some());
        let code = code.is_some_and(|c| code_entry(dev, &l.site, &l.account).and_then(|e| e.set_password(c).map_err(|e| e.to_string())).is_ok());
        done.codes += code as usize;
        all.push(Login { site: l.site, account: l.account, kind: "stored".into(), counter: 0, created: store::now(), code });
        done.added += 1;
    }
    done.skipped = skipped.into_iter().map(|(why, count)| Skipped { why, count }).collect();
    store::write_json(&path(), &all)?;
    store::log_activity(&Activity {
        at: store::now(),
        who: who.into(),
        site: String::new(),
        what: format!("Imported {} logins", done.added),
        kind: "vault".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: (done.known > 0).then(|| format!("{} already in the vault", done.known)),
    });
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each exporter names its columns its own way; the columns are found by what their names say. These are the
    /// header rows real exports start with.
    #[test]
    fn an_export_is_read_whoever_wrote_it() {
        let exports = [
            "name,url,username,password,note\nGitHub,https://github.com/login,me,pw1,\n",
            "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\n\"https://github.com\",\"me\",\"pw1\",,\"https://github.com\",\"{1}\"\n",
            "Title,URL,Username,Password,Notes,OTPAuth\nGitHub,https://github.com/,me,pw1,,\n",
            "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n,,login,GitHub,,,0,https://github.com/,me,pw1,\n",
            "url,username,password,totp,extra,name,grouping,fav\nhttps://github.com,me,pw1,,,GitHub,,0\n",
            "\u{feff}\"Account\",\"Login Name\",\"Password\",\"Web Site\",\"Comments\"\n\"GitHub\",\"me\",\"pw1\",\"github.com\",\"\"\n",
            "username,username2,username3,title,password,note,url,category,otpSecret\nme,,,GitHub,pw1,,https://www.github.com,,\n",
        ];
        for text in exports {
            let (logins, skipped) = read_export(text).unwrap();
            assert_eq!(logins, [Exported { site: "github.com".into(), account: "me".into(), password: "pw1".into(), code: None }], "{text}");
            assert!(skipped.is_empty(), "{text}");
        }
    }

    /// A password keeps every character, quotes and commas included; rows that can't be logins are counted, not kept.
    #[test]
    fn an_export_keeps_passwords_whole_and_counts_what_it_leaves() {
        let text = "url,username,password\nhttps://a.example,me,\"p,w \"\"x\"\" \"\nandroid://app,me,pw\nhttps://b.example,,pw\nhttps://c.example,me,\n\n";
        let (logins, skipped) = read_export(text).unwrap();
        assert_eq!(logins, [Exported { site: "a.example".into(), account: "me".into(), password: "p,w \"x\" ".into(), code: None }]);
        assert_eq!(skipped.iter().map(|(_, n)| n).sum::<usize>(), 3);
        assert!(read_export("title,notes\nx,y\n").is_err(), "not a password export");
    }

    /// The code key comes along whichever column an exporter keeps it in, as the address or the bare secret.
    #[test]
    fn an_export_keeps_the_code_key_beside_the_login() {
        let exports = [
            ("Title,URL,Username,Password,Notes,OTPAuth\nGitHub,https://github.com/,me,pw1,,otpauth://totp/GitHub:me?secret=GEZDGNBV\n", "otpauth://totp/GitHub:me?secret=GEZDGNBV"),
            ("folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n,,login,GitHub,,,0,https://github.com/,me,pw1,GEZDGNBV\n", "GEZDGNBV"),
            ("username,username2,username3,title,password,note,url,category,otpSecret\nme,,,GitHub,pw1,,https://www.github.com,,GEZDGNBV\n", "GEZDGNBV"),
        ];
        for (text, key) in exports {
            let (logins, _) = read_export(text).unwrap();
            assert_eq!(logins[0].code.as_deref(), Some(key), "{text}");
            assert_eq!(logins[0].password, "pw1", "{text}");
        }
    }

    /// A vault index written before code keys existed still reads, each login without one.
    #[test]
    fn an_older_vault_index_reads() {
        let old = r#"[{"site":"github.com","account":"me","kind":"stored","counter":0,"created":1}]"#;
        let logins: Vec<Login> = serde_json::from_str(old).unwrap();
        assert!(!logins[0].code);
    }

    #[test]
    fn a_reference_names_a_site_and_an_account() {
        assert_eq!(Ref::parse("vault:GitHub.com:me@x.com"), Some(Ref { site: "github.com".into(), account: "me@x.com".into(), new: false, code: false }));
        let code = Ref::parse("vault:code:github.com:me").unwrap();
        assert!(code.code && !code.new);
        assert_eq!(code.name(), "vault:code:github.com:me");
        assert_eq!(Ref::parse("vault:new:shop.example:me").map(|r| (r.new, r.name())), Some((true, "vault:shop.example:me".into())));
        assert_eq!(Ref::parse("vault:github.com:team:admin").map(|r| r.account), Some("team:admin".into()));
        assert_eq!(Ref::parse("vault:example.org:2083:admin").map(|r| (r.site, r.account)), Some(("example.org:2083".into(), "admin".into())));
        assert_eq!(Ref::parse("vault:github.com:"), None);
        assert_eq!(Ref::parse("vault:localhost:me"), None, "a site has a dot");
        assert_eq!(Ref::parse("hunter22"), None);
        // A service on a non-default port: the port belongs to the site, not the account (#26).
        let p = Ref::parse("vault:example.org:2083:admin").unwrap();
        assert_eq!((p.site.as_str(), p.account.as_str(), p.port()), ("example.org:2083", "admin", Some(2083)));
        assert_eq!(p.name(), "vault:example.org:2083:admin");
        assert_eq!(Ref::parse("vault:github.com:me").unwrap().port(), None);
    }

    /// A route whose steps are at `urls`, each taking the secret input `pw` (the last is the target).
    fn route_sending_pw(urls: &[&str], default: Option<&str>) -> store::Route {
        let steps: Vec<serde_json::Value> = urls
            .iter()
            .enumerate()
            .map(|(n, u)| {
                serde_json::json!({ "exchange": n, "method": "POST", "status": 200, "url": u, "needs_browser": false, "sets_cookie": false,
                    "fields": [{ "loc": { "in": "header", "key": "x-pw" }, "class": "input", "name": "pw", "secret": true, "default": default }] })
            })
            .collect();
        let graph: unbrowse_learn::Graph = serde_json::from_value(serde_json::json!({ "steps": steps, "provisional": false })).unwrap();
        store::Route::from_graph("r".into(), "sign in".into(), "https://example.com/".into(), graph).unwrap()
    }

    fn with_login() -> unbrowse_core::MemoryStore {
        store::scratch_home("vault-fill");
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let login = Login { site: "example.com".into(), account: "me".into(), kind: "derived".into(), counter: 0, created: 0, code: false };
        store::write_json(&path(), &vec![login]).unwrap();
        keys
    }

    fn given(v: &str) -> std::collections::HashMap<String, String> {
        std::collections::HashMap::from([("pw".to_string(), v.to_string())])
    }

    #[test]
    fn a_vault_login_goes_only_to_requests_on_its_own_site() {
        let keys = with_login();
        let ok = route_sending_pw(&["https://auth.example.com/session", "https://example.com/api"], None);
        let filled = fill_inputs(false, &keys, &ok, &given("vault:example.com:me")).unwrap();
        assert_ne!(filled.values["pw"], "vault:example.com:me");
        assert_eq!(filled.secrets, [(filled.values["pw"].clone(), "vault:example.com:me".to_string())]);
        // An earlier step on another site would carry it there: refused, though the target is the login's.
        let off = route_sending_pw(&["https://auth.other.example/session", "https://example.com/api"], None);
        assert!(fill_inputs(false, &keys, &off, &given("vault:example.com:me")).is_err());
        // Never in the clear.
        let plain = route_sending_pw(&["http://example.com/api"], None);
        assert!(fill_inputs(false, &keys, &plain, &given("vault:example.com:me")).is_err());
    }

    #[test]
    fn a_bound_vault_default_is_checked_like_a_given_one() {
        let keys = with_login();
        let off = route_sending_pw(&["https://auth.other.example/session", "https://example.com/api"], Some("vault:example.com:me"));
        assert!(fill_inputs(false, &keys, &off, &Default::default()).is_err());
        let on = route_sending_pw(&["https://example.com/api"], Some("vault:example.com:me"));
        assert!(fill_inputs(false, &keys, &on, &Default::default()).is_ok());
    }

    #[test]
    fn a_vault_login_goes_only_to_a_socket_on_its_own_site() {
        let keys = with_login();
        let mut r = route_sending_pw(&["https://example.com/api"], None);
        r.graph.steps.clear();
        r.socket = Some(store::SocketRoute {
            url: "wss://chat.other.example/ws".into(),
            headers: vec![],
            opening: vec![],
            server_first: false,
            frame: vec![store::Piece::Input { name: "pw".into() }],
        });
        assert!(fill_inputs(false, &keys, &r, &given("vault:example.com:me")).is_err());
        r.socket.as_mut().unwrap().url = "wss://chat.example.com/ws".into();
        assert!(fill_inputs(false, &keys, &r, &given("vault:example.com:me")).is_ok());
    }

    /// A login goes to its own site and its subdomains, never a lookalike.
    #[test]
    fn a_login_fits_only_its_own_site() {
        let r = Ref::parse("vault:github.com:me").unwrap();
        assert!(r.fits("github.com") && r.fits("api.github.com"));
        assert!(!r.fits("github.com.evil.example") && !r.fits("gitlab.com"));
        // A port-scoped login fills only its exact origin: that port, https, that site (#26).
        let p = Ref::parse("vault:example.org:2083:admin").unwrap();
        assert!(p.fits_page("https://example.org:2083/"), "its own origin");
        assert!(p.fits_page("https://www.example.org:2083/login"), "same site, same port");
        assert!(!p.fits_page("https://example.org/"), "default port is a different origin");
        assert!(!p.fits_page("https://example.org:2096/"), "another port");
        assert!(!p.fits_page("http://example.org:2083/"), "another scheme");
        assert!(!p.fits_page("https://evil.example:2083/"), "another site");
        // A plain login fills any page on its site, any port.
        let g = Ref::parse("vault:github.com:me").unwrap();
        assert!(g.fits_page("https://github.com/") && g.fits_page("https://api.github.com:8443/"));
    }

    #[test]
    fn a_port_scoped_login_fills_only_that_https_origin() {
        let r = Ref::parse("vault:example.org:2083:admin").unwrap();
        assert!(r.fits_page("https://example.org:2083/"));
        assert!(!r.fits_page("https://example.org/"));
        assert!(!r.fits_page("https://example.org:2082/"));
        assert!(!r.fits_page("https://example.net:2083/"));
        assert!(!r.fits_page("http://example.org:2083/"));
    }

    /// A login is typed only into a page of its site that came over https: on a cleartext page anyone on the way
    /// writes the form.
    #[test]
    fn a_vault_login_is_never_typed_into_a_cleartext_page() {
        let r = Ref::parse("vault:shop.example:me").unwrap();
        assert!(r.fits_page("https://shop.example/login") && r.fits_page("https://www.shop.example/login"));
        assert!(!r.fits_page("http://shop.example/login"));
        assert!(!r.fits_page("https://shop.example.evil.example/login") && !r.fits_page("about:blank") && !r.fits_page(""));
    }
}
