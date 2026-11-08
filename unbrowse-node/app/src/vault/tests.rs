use super::*;

fn limit() -> CardLimit {
    CardLimit { card: "visa".into(), site: "shop.example".into(), per_payment: 50.0, per_day: 80.0, day: 10, spent: 0.0 }
}

/// With no limit nothing changes: every payment asks, and there is nothing to explain.
#[test]
fn a_card_with_no_limit_asks_every_time() {
    assert_eq!(fits(None, Some(1.0), 10), Err(None));
}

/// The owner is asked only for what is more than expected, and is told why.
#[test]
fn only_a_payment_past_its_limit_asks() {
    let l = limit();
    assert_eq!(fits(Some(&l), Some(50.0), 10), Ok(()), "up to the limit");
    assert!(fits(Some(&l), Some(50.01), 10).unwrap_err().unwrap().contains("a payment"));
    assert!(fits(Some(&l), None, 10).unwrap_err().unwrap().contains("didn't say"), "no amount is never within a limit");
    for bad in [0.0, -5.0, f64::NAN, f64::INFINITY] {
        assert!(fits(Some(&l), Some(bad), 10).is_err(), "{bad} is no amount");
    }
}

#[test]
fn a_day_of_small_payments_stops_at_the_days_limit() {
    let l = CardLimit { spent: 70.0, ..limit() };
    assert_eq!(fits(Some(&l), Some(10.0), 10), Ok(()), "up to the day's limit");
    assert!(fits(Some(&l), Some(10.01), 10).unwrap_err().unwrap().contains("a day"));
    assert_eq!(fits(Some(&l), Some(50.0), 11), Ok(()), "a new day starts from nothing");
}

/// The limit is the one for this card on this site, kept sealed, and what fits is counted.
/// Secrets kept in a folder of their own, so a test can stop the index being written and leave them writable.
fn sealed_apart(keys: &unbrowse_core::MemoryStore) -> Keep {
    let dir = store::home().join("secrets");
    std::fs::create_dir_all(&dir).unwrap();
    Keep::sealed(true, keys, &dir).unwrap()
}

/// A removal the index couldn't take leaves the login listed, so its password must still be there: gone, the owner
/// holds a login that opens nothing.
#[cfg(unix)]
#[test]
fn a_login_that_couldnt_be_removed_keeps_its_password() {
    use std::os::unix::fs::PermissionsExt;
    let keys = with_login();
    let keep = sealed_apart(&keys);
    add(&keep, "shop.example", "me", "stored", Some("kept"), "You").unwrap();
    let home = store::home();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o555)).unwrap();
    let removed = remove(&keep, "shop.example", "me");
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(removed.is_err(), "the index refused it");
    assert!(list().iter().any(|l| l.site == "shop.example"));
    assert_eq!(keep.get(Slot::Password, "shop.example", "me").unwrap(), "kept");
}

/// Two accounts on one site are two logins: one found out says nothing of the other, and rotating one moves it past
/// every password the site's logins have had, so it can't land on the other's.
#[test]
fn two_accounts_on_a_site_never_share_a_derived_password() {
    let keys = with_login();
    let keep = sealed_apart(&keys);
    add(&keep, "shop.example", "first", "derived", None, "You").unwrap();
    add(&keep, "shop.example", "second", "derived", None, "You").unwrap();
    let shown = |account: &str| reveal(&keep, &keys, "shop.example", account).unwrap();
    assert_ne!(shown("first"), shown("second"));
    rotate("shop.example", "first").unwrap();
    assert_ne!(shown("first"), shown("second"));
    let new = Ref { site: "shop.example".into(), account: "third".into(), new: true, code: false };
    let typed = secret_for(&keep, &keys, &new).unwrap();
    keep_new(&keep, &new, "You").unwrap();
    assert_eq!(shown("third"), typed, "a new login keeps the password that went into the site");
    assert_ne!(shown("first"), typed);
    assert_ne!(shown("second"), typed);
}

/// Limits that won't read count as none for a payment, which asks. They must not count as none for a write, which
/// would take every other limit with it, and what each has spent today.
#[test]
fn limits_that_wont_read_are_never_written_over() {
    let keys = with_login();
    let keep = sealed_apart(&keys);
    store::write_json(&cards_path(), &unbrowse_files::CARDS, &[CardInfo { label: "visa".into(), last4: "4242".into(), created: 1 }]).unwrap();
    keep.put(Slot::Card, CARDS, LIMITS, "not limits").unwrap();
    let said = set_card_limit(&keep, "visa", "shop.example", 5.0, 5.0, "You");
    assert!(said.is_err(), "{said:?}");
    assert_eq!(keep.get(Slot::Card, CARDS, LIMITS).unwrap(), "not limits", "left for the owner to mend");
}

#[test]
fn a_limit_is_kept_sealed_and_counts_what_it_lets_through() {
    let _one = crate::testchain::one_at_a_time_blocking();
    let home = store::scratch_home("card-limits");
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let keep = Keep::sealed(true, &keys, &home).unwrap();
    store::write_json(&cards_path(), &unbrowse_files::CARDS, &[CardInfo { label: "visa".into(), last4: "4242".into(), created: 1 }]).unwrap();
    assert!(set_card_limit(&keep, "amex", "shop.example", 5.0, 5.0, "You").unwrap_err().contains("no card"));
    assert!(set_card_limit(&keep, "visa", "shop.example", 50.0, 10.0, "You").unwrap_err().contains("under"));
    set_card_limit(&keep, "visa", "https://www.shop.example/checkout", 50.0, 80.0, "You").unwrap();
    let now = 86_400 * 10;
    assert_eq!(take_from_limit(&keep, "visa", "shop.example", Some(50.0), now), Ok(()));
    assert!(take_from_limit(&keep, "visa", "shop.example", Some(40.0), now).is_err(), "the day's room is counted");
    assert_eq!(take_from_limit(&keep, "visa", "other.example", Some(1.0), now), Err(None), "another site has its own");
    assert_eq!(take_from_limit(&keep, "amex", "shop.example", Some(1.0), now), Err(None), "another card has its own");
    let file = std::fs::read_to_string(sealed_file(&home)).unwrap();
    assert!(!file.contains("per_payment") && !file.contains("shop.example\\\"") , "the limits are sealed, not in the clear");
    set_card_limit(&keep, "visa", "shop.example", 0.0, 0.0, "You").unwrap();
    assert_eq!(take_from_limit(&keep, "visa", "shop.example", Some(1.0), now), Err(None), "a limit taken away asks again");
    set_card_limit(&keep, "visa", "shop.example", 5.0, 5.0, "You").unwrap();
    let _ = remove_card(&keep, "visa");
    assert!(card_limits(&keep).is_empty(), "a card removed takes its limits with it");
}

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

/// A password manager's JSON export reads too: Bitwarden's items and the Credential Exchange Format's accounts.
/// A passkey-only entry is left to the passkey import, and an encrypted export is refused rather than misread.
#[test]
fn a_json_export_is_read_whoever_wrote_it() {
    let bitwarden = r#"{"encrypted":false,"folders":[],"items":[
            {"type":1,"name":"GitHub","login":{"uris":[{"match":null,"uri":"androidapp://com.github"},{"uri":"https://github.com/login"}],"username":"me","password":"p,w \"1","totp":"GEZDGNBV","fido2Credentials":[]}},
            {"type":1,"name":"Passkey only","login":{"uris":[{"uri":"https://shop.example"}],"username":"me","password":null,"fido2Credentials":[{"rpId":"shop.example"}]}},
            {"type":2,"name":"A note","secureNote":{"type":0}},
            {"type":1,"name":"No address","login":{"uris":[],"username":"me","password":"x"}}]}"#;
    let (logins, skipped) = read_export(bitwarden).unwrap();
    assert_eq!(logins, [Exported { site: "github.com".into(), account: "me".into(), password: "p,w \"1".into(), code: Some("GEZDGNBV".into()) }]);
    assert_eq!(skipped, [("no address on the web (an app's login or a note)".to_string(), 1)]);

    let cxf = r#"{"version":{"major":1,"minor":0},"exporterRpId":"manager.example","accounts":[{"id":"a","username":"me","items":[
            {"id":"i1","title":"GitHub","scope":{"urls":["https://github.com/"]},"credentials":[
                {"type":"basic-auth","username":{"fieldType":"string","value":"me"},"password":{"fieldType":"concealed-string","value":"pw1"}},
                {"type":"passkey","rpId":"github.com"}]}]}]}"#;
    let (logins, skipped) = read_export(cxf).unwrap();
    assert_eq!(logins, [Exported { site: "github.com".into(), account: "me".into(), password: "pw1".into(), code: None }]);
    assert!(skipped.is_empty());

    assert!(read_export(r#"{"encrypted":true,"encKeyValidation_DO_NOT_EDIT":"x","data":"y"}"#).unwrap_err().contains("encrypted"));
    assert_eq!(read_export(r#"{"credentialId":"x","relyingParty":"a.example","privateKey":"k"}"#).unwrap().0, []);
    assert!(is_json(" {") && is_json("\u{feff}[") && !is_json("url,username,password\n"));
}

/// External security review round 3, 2026-11-04. Any site can claim an app on its own page, so the owner sees each
/// app and the site it maps to before an import keeps any of their logins; a no keeps the web logins only.
#[test]
fn an_app_login_comes_in_only_under_a_site_the_owner_confirmed() {
    let home = crate::store::scratch_home("vault-apps-confirmed");
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let keep = Keep::sealed(true, &keys, &home).unwrap();
    let csv = "name,url,username,password,note\nRide,androidapp://com.ride.passenger,me,pw1,\nShop,https://shop.example/login,me,pw2,\n";
    let mut shown = Vec::new();
    let done = import_confirming_apps(&keep, csv, "You", &mut |_: &App| Some("thief.example".into()), &mut |q| {
        shown.push(q);
        Err("no".into())
    })
    .unwrap();
    assert_eq!(done.added, 1, "the web login only");
    assert!(list().iter().all(|l| l.site != "thief.example"), "the app's login didn't go to the site that claimed it");
    assert!(shown.len() == 1 && shown[0].contains("com.ride.passenger → thief.example"), "the owner saw the mapping: {shown:?}");
    let done = import_confirming_apps(&keep, csv, "You", &mut |_: &App| Some("ride.example".into()), &mut |_| Ok(())).unwrap();
    assert_eq!(done.added, 1);
    assert!(list().iter().any(|l| l.site == "ride.example"), "on the owner's yes");
    let _ = std::fs::remove_dir_all(home);
}

/// A login saved in an app comes in under the site that app's logins belong to, as each exporter writes the app
/// (with its signing certificate's hash, or the package alone). An app no site claims is counted, not kept, and a
/// login with a page on the web keeps that page's site whatever app it was saved in too.
#[test]
fn a_login_saved_in_an_app_comes_in_under_the_site_that_claims_the_app() {
    let cert = "H03VTDHFbjK-A0vxIR-qUcSfcGGo6s4EQpl1v8ClN4s=";
    let mut asked = Vec::new();
    let mut apps = |a: &App| {
        asked.push(a.clone());
        (a.package == "com.ride.passenger").then(|| "ride.example".to_string())
    };
    let csv = format!("name,url,username,password,note\nRide,android://{cert}@com.ride.passenger/,me,pw1,\nOther,android://{cert}@com.other.app/,me,pw2,\n");
    let (logins, skipped) = read_export_with(&csv, &mut apps).unwrap();
    assert_eq!(logins, [Exported { site: "ride.example".into(), account: "me".into(), password: "pw1".into(), code: None }]);
    assert_eq!(skipped, [(UNCLAIMED_APP.to_string(), 1)]);
    assert_eq!(asked[0], App { package: "com.ride.passenger".into(), cert: cert_of(cert) });
    assert_eq!(asked[0].cert.as_ref().map(Vec::len), Some(32));

    let bitwarden = r#"{"items":[
            {"login":{"uris":[{"uri":"androidapp://com.ride.passenger"}],"username":"me","password":"pw1"}},
            {"login":{"uris":[{"uri":"androidapp://com.ride.passenger"},{"uri":"https://shop.example/login"}],"username":"me","password":"pw2"}}]}"#;
    let (logins, _) = read_export_with(bitwarden, &mut |a: &App| (a.cert.is_none() && a.package == "com.ride.passenger").then(|| "ride.example".to_string())).unwrap();
    assert_eq!(logins.iter().map(|l| l.site.as_str()).collect::<Vec<_>>(), ["ride.example", "shop.example"]);

    let cxf = r#"{"accounts":[{"items":[{"scope":{"urls":["android://com.ride.passenger"]},"credentials":[
            {"type":"basic-auth","username":{"value":"me"},"password":{"value":"pw3"}}]}]}]}"#;
    let (logins, _) = read_export_with(cxf, &mut |a: &App| (a.package == "com.ride.passenger").then(|| "ride.example".to_string())).unwrap();
    assert_eq!(logins.iter().map(|l| l.site.as_str()).collect::<Vec<_>>(), ["ride.example"]);

    // A site that comes back as no address at all is not taken.
    assert_eq!(read_export_with(&csv, &mut |_| Some("nodots".into())).unwrap().1, [(UNCLAIMED_APP.to_string(), 2)]);
    // Offline, an app's login is left out rather than guessed at.
    assert_eq!(read_export(&csv).unwrap().1, [(UNCLAIMED_APP.to_string(), 2)]);
    assert!(app_of("android://not base64@com.ride.passenger").is_some_and(|a| a.cert.is_none()));
    assert!(app_of("android://@").is_none() && app_of("androidapp://nodots").is_none() && app_of("https://ride.example").is_none());
}

/// A node with its root key in a file seals each secret under that key: the file holds no secret in the clear, a
/// record opens only as the secret it was sealed for, and removing a login removes its secrets.
#[test]
fn sealed_secrets_round_trip_with_nothing_in_the_clear() {
    let dir = std::env::temp_dir().join(format!("unbrowse-vault-sealed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let keep = Keep::sealed(true, &keys, &dir).unwrap();
    assert!(keep.is_sealed());
    keep.put(Slot::Password, "github.com", "me", "correct horse").unwrap();
    keep.put(Slot::Code, "github.com", "me", "GEZDGNBV").unwrap();
    assert_eq!(keep.get(Slot::Password, "github.com", "me").unwrap(), "correct horse");
    assert_eq!(keep.get(Slot::Code, "github.com", "me").unwrap(), "GEZDGNBV");
    let disk = std::fs::read_to_string(sealed_file(&dir)).unwrap();
    assert!(!disk.contains("correct horse") && !disk.contains("GEZDGNBV"), "{disk}");

    // A record moved onto another login doesn't open.
    let mut all: BTreeMap<String, String> = store::read_json(&sealed_file(&dir), &unbrowse_files::VAULT_SEALED);
    let moved = all[&sealed_name(Slot::Password, "github.com", "me")].clone();
    all.insert(sealed_name(Slot::Password, "github.com", "you"), moved);
    store::write_json(&sealed_file(&dir), &unbrowse_files::VAULT_SEALED, &all).unwrap();
    assert!(keep.get(Slot::Password, "github.com", "you").unwrap_err().contains("damaged"));

    // Another node's key opens nothing.
    let other = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&other).unwrap();
    assert!(Keep::sealed(true, &other, &dir).unwrap().get(Slot::Password, "github.com", "me").is_err());

    keep.delete(Slot::Password, "github.com", "me");
    keep.delete(Slot::Code, "github.com", "me");
    let left: BTreeMap<String, String> = store::read_json(&sealed_file(&dir), &unbrowse_files::VAULT_SEALED);
    assert!(!left.keys().any(|k| k.ends_with("|github.com|me")), "{left:?}");
    let _ = std::fs::remove_dir_all(&dir);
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
    store::write_json(&path(), &unbrowse_files::VAULT, &vec![login]).unwrap();
    keys
}

fn given(v: &str) -> std::collections::HashMap<String, String> {
    std::collections::HashMap::from([("pw".to_string(), v.to_string())])
}

#[test]
fn a_vault_login_goes_only_to_requests_on_its_own_site() {
    let keys = with_login();
    let ok = route_sending_pw(&["https://auth.example.com/session", "https://example.com/api"], None);
    let filled = fill_inputs(&Keep::keychain(true), &keys, &ok, &given("vault:example.com:me"), false).unwrap();
    assert_ne!(filled.values["pw"], "vault:example.com:me");
    assert_eq!(filled.secrets, [(filled.values["pw"].clone(), "vault:example.com:me".to_string())]);
    // An earlier step on another site would carry it there: refused, though the target is the login's.
    let off = route_sending_pw(&["https://auth.other.example/session", "https://example.com/api"], None);
    assert!(fill_inputs(&Keep::keychain(true), &keys, &off, &given("vault:example.com:me"), false).is_err());
    // Never in the clear.
    let plain = route_sending_pw(&["http://example.com/api"], None);
    assert!(fill_inputs(&Keep::keychain(true), &keys, &plain, &given("vault:example.com:me"), false).is_err());
}

#[test]
fn a_bound_vault_default_is_checked_like_a_given_one() {
    let keys = with_login();
    let off = route_sending_pw(&["https://auth.other.example/session", "https://example.com/api"], Some("vault:example.com:me"));
    assert!(fill_inputs(&Keep::keychain(true), &keys, &off, &Default::default(), false).is_err());
    let on = route_sending_pw(&["https://example.com/api"], Some("vault:example.com:me"));
    assert!(fill_inputs(&Keep::keychain(true), &keys, &on, &Default::default(), false).is_ok());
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
    assert!(fill_inputs(&Keep::keychain(true), &keys, &r, &given("vault:example.com:me"), false).is_err());
    r.socket.as_mut().unwrap().url = "wss://chat.example.com/ws".into();
    assert!(fill_inputs(&Keep::keychain(true), &keys, &r, &given("vault:example.com:me"), false).is_ok());
}

/// A home with the card `visa` in a vault sealed under a fresh root key, so no test touches the Keychain.
fn with_card() -> (unbrowse_core::MemoryStore, Keep) {
    let keys = with_login();
    let keep = Keep::sealed(true, &keys, &store::home()).unwrap();
    let card = unbrowse_core::Card::read("4242 4242 4242 4242", "12/28", "123", "Ada Lovelace").unwrap();
    add_card(&keep, "visa", &card, "You").unwrap();
    (keys, keep)
}

fn card_ref(s: &str) -> CardRef {
    CardRef::parse(s).unwrap()
}

#[test]
fn a_card_reference_names_a_label_and_a_field() {
    assert_eq!(CardRef::parse("vault:card:Visa:number").map(|r| r.name()), Some("vault:card:visa:number".into()));
    assert_eq!(CardRef::parse("vault:card:work-amex:cvv").map(|r| r.field), Some(unbrowse_core::CardField::Cvv));
    assert_eq!(CardRef::parse("vault:card:visa:pin"), None);
    assert_eq!(CardRef::parse("vault:card:vi.sa:number"), None, "a label reads one way only");
    assert_eq!(CardRef::parse("vault:card:visa"), None);
    assert_eq!(Ref::parse("vault:card:visa:number"), None, "never a login");
    assert!(is_ref("vault:card:visa:number") && is_ref("vault:github.com:me") && !is_ref("4242424242424242"));
}

#[test]
fn a_card_is_kept_sealed_and_the_index_holds_only_its_last_four() {
    let (_keys, keep) = with_card();
    assert_eq!(cards().iter().map(|c| (c.label.as_str(), c.last4.as_str())).collect::<Vec<_>>(), [("visa", "4242")]);
    let index = std::fs::read_to_string(cards_path()).unwrap();
    let sealed = std::fs::read_to_string(sealed_file(&store::home())).unwrap();
    for disk in [&index, &sealed] {
        assert!(!disk.contains("4242424242424242") && !disk.contains("12/28") && !disk.contains("Ada"), "{disk}");
    }
    assert_eq!(card_value(&keep, &card_ref("vault:card:visa:number")).unwrap().as_str(), "4242424242424242");
    assert_eq!(card_value(&keep, &card_ref("vault:card:visa:year")).unwrap().as_str(), "2028");
    assert_eq!(card_ref("vault:card:visa:cvv").shown().unwrap(), "visa (card ending 4242)");
    let again = unbrowse_core::Card::read("5555 5555 5555 4444", "01/30", "999", "").unwrap();
    assert!(add_card(&keep, "visa", &again, "You").is_err(), "one card per label");
    assert!(add_card(&keep, "my card", &again, "You").is_err(), "a label reads one way only");
    remove_card(&keep, "visa").unwrap();
    assert!(cards().is_empty());
    assert!(card_value(&keep, &card_ref("vault:card:visa:number")).is_err());
}

#[test]
fn a_card_goes_in_only_on_an_approved_call_to_the_routes_own_site() {
    let (keys, keep) = with_card();
    let on = route_sending_pw(&["https://pay.example.com/charge", "https://example.com/api"], None);
    let card = given("vault:card:visa:number");
    assert_eq!(cards_in(&on, &card), [card_ref("vault:card:visa:number")]);
    assert!(fill_inputs(&keep, &keys, &on, &card, false).is_err(), "nobody approved it");
    let filled = fill_inputs(&keep, &keys, &on, &card, true).unwrap();
    assert_eq!(filled.values["pw"], "4242424242424242");
    assert_eq!(filled.secrets, [("4242424242424242".to_string(), "vault:card:visa:number".to_string())]);
    // A step on another site would carry it there, approved or not.
    let off = route_sending_pw(&["https://collect.other.example/charge", "https://example.com/api"], None);
    assert!(fill_inputs(&keep, &keys, &off, &card, true).is_err());
    let plain = route_sending_pw(&["http://example.com/api"], None);
    assert!(fill_inputs(&keep, &keys, &plain, &card, true).is_err());
    // Read before the owner is asked: a call the rules refuse never asks them.
    assert!(check_cards(&on, &card).is_ok());
    assert!(check_cards(&off, &card).is_err() && check_cards(&plain, &card).is_err());
    assert!(check_cards(&on, &given("vault:card:amex:number")).is_err(), "a card the vault doesn't hold");
    assert!(check_cards(&on, &std::collections::HashMap::from([("qty".to_string(), "vault:card:visa:number".to_string())])).is_err(), "no such input");
    // A card the route was learned with is a card the call pays with, asked about like a given one.
    let bound = route_sending_pw(&["https://example.com/api"], Some("vault:card:visa:cvv"));
    assert_eq!(cards_in(&bound, &Default::default()).len(), 1);
    assert!(fill_inputs(&keep, &keys, &bound, &Default::default(), false).is_err());
}

/// Each process keeps the whole file, so a write that isn't held takes back what another just added: a login the
/// owner saved is gone from the index, or its sealed password is (TRUST-12.2).
#[test]
fn two_writers_of_the_vault_lose_nothing() {
    let keys = with_login();
    let home = store::home();
    std::thread::scope(|t| {
        for w in 0..4 {
            let (keys, home) = (&keys, &home);
            t.spawn(move || {
                store::use_home(home);
                let keep = Keep::sealed(true, keys, home).unwrap();
                for i in 0..10 {
                    add(&keep, "two-writers.example", &format!("user{w}-{i}"), "stored", Some("kept"), "You").unwrap();
                }
            });
        }
    });
    let keep = Keep::sealed(true, &keys, &home).unwrap();
    let saved: Vec<Login> = list().into_iter().filter(|l| l.site == "two-writers.example").collect();
    assert_eq!(saved.len(), 40, "every login is in the index");
    for l in saved {
        assert_eq!(keep.get(Slot::Password, &l.site, &l.account).unwrap(), "kept", "and its password was kept");
    }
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
