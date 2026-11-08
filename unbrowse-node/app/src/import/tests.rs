
/// One profile that won't take a session doesn't cost the rest, and one the node couldn't reach is said: the import
/// used to stop at the first error and pass over an open profile without a word.
#[test]
fn a_profile_that_wont_take_the_session_doesnt_cost_the_others() {
    let (a, b, c) = (PathBuf::from("/p/a"), PathBuf::from("/p/b"), PathBuf::from("/p/c"));
    let took = each_profile(None, false, vec![a.clone(), b.clone(), c.clone()], |p| if p == Some(b.as_path()) { Err("locked".into()) } else { Ok(()) });
    assert_eq!(took, Ok(2));
    let took = each_profile(Some(&a), false, vec![a.clone()], |_| Ok(()));
    assert!(took.unwrap_err().contains("can't reach"), "and an open profile it can't reach isn't one that took it");
    let mut through_the_browser = 0;
    let took = each_profile(Some(&a), true, vec![a.clone(), b.clone()], |p| {
        through_the_browser += usize::from(p.is_none());
        Ok(())
    });
    assert_eq!((took, through_the_browser), (Ok(2), 1));
    assert!(each_profile(None, false, vec![a.clone()], |_| Err("locked".into())).unwrap_err().contains("locked"));
}

/// A copy of the owner's whole cookie store left by a killed import goes at the next one.
#[test]
fn a_killed_imports_copy_of_the_cookie_store_goes_at_the_next_one() {
    let dir = std::env::temp_dir().join(format!("unbrowse-import-copies-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("shop-example-111")).unwrap();
    std::fs::create_dir_all(dir.join("shop-example-222")).unwrap();
    leave_no_copies(&dir, 222);
    assert!(!dir.join("shop-example-111").exists() && dir.join("shop-example-222").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// The live half of FP-02: a profile the owner's browser wrote gives back what it holds with no page open. The CLI's
/// `cookies get` asks a page, so this read nothing. Needs a browser: `cargo test -- --ignored a_browser_import_reads`.
#[test]
#[ignore = "needs a browser on this machine"]
fn a_browser_import_reads_a_profile_with_no_page_open() {
    let work = std::env::temp_dir().join(format!("unbrowse-import-live-{}", std::process::id()));
    let exe = browsers::current().expect("a browser on this machine");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let cookie = json!({ "name": "sid", "value": "abc", "domain": "shop.example", "path": "/", "secure": true, "expires": store::now() as f64 + 3600.0 });
    into_closed_profile(&rt, &exe, &work.join("profile"), &[cookie]).unwrap();
    let read = read_cookies(&exe, &work).unwrap();
    let _ = std::fs::remove_dir_all(&work);
    assert!(read.iter().any(|c| c.name == "sid" && c.value == "abc"), "{}", read.len());
}

use super::*;

fn cookie(name: &str, domain: &str, host_only: bool, path: &str) -> Cookie {
    Cookie {
        name: name.into(),
        value: format!("{name}@{domain}{path}"),
        domain: domain.into(),
        host_only,
        path: path.into(),
        secure: true,
        http_only: false,
        expires: None,
        same_site: None,
    }
}

#[test]
fn a_host_is_a_name_not_a_path() {
    assert!(is_host("github.com"));
    assert!(is_host("www.shop.co.uk"));
    assert!(!is_host("notahost"));
    assert!(!is_host("../jars"));
    assert!(!is_host("a/b.com"));
    assert!(!is_host(".leading.dot"));
    assert!(!is_host(""));
    assert_eq!(host_arg("https://WWW.Shop.example/login?x=1").unwrap(), "www.shop.example");
    assert!(host_arg("../../etc").is_err());
}

/// Only the host's cookies are kept: one for the host or a parent domain, never another site's, never one set
/// host-only on another name, never an expired one. A name seen twice keeps the most specific.
#[test]
fn only_this_sites_live_cookies_are_kept() {
    let mut expired = cookie("old", "shop.com", false, "/");
    expired.expires = Some(10.0);
    let held = vec![
        cookie("sid", "shop.com", false, "/"),
        cookie("sid", "app.shop.com", true, "/"),
        cookie("pref", "shop.com", false, "/"),
        cookie("apex", "shop.com", true, "/"),
        cookie("other", "tracker.net", false, "/"),
        cookie("look", "app.shop.com.evil.example", false, "/"),
        cookie("", "shop.com", false, "/"),
        expired,
    ];
    let mine = for_host("app.shop.com", held, 1000.0);
    let jar = jar_of(&mine);
    assert_eq!(jar.get("sid").map(String::as_str), Some("sid@app.shop.com/"), "the host's own wins");
    assert_eq!(jar.get("pref").map(String::as_str), Some("pref@shop.com/"));
    assert!(!jar.contains_key("apex"), "a host-only cookie of the parent isn't sent to the subdomain");
    assert!(!jar.contains_key("other") && !jar.contains_key("look"), "another site's cookie is left out");
    assert!(!jar.contains_key("old"), "an expired cookie is left out");
    assert_eq!(jar.len(), 2);
    assert!(mine.iter().all(|c| c.sent_to("app.shop.com")), "nothing else reaches the browser profile either");
}

/// The files owners export, each read into the same cookies: a cookie extension's JSON, Playwright's storage state,
/// DevTools' list, a Netscape cookies.txt and a Cookie header.
#[test]
fn a_cookie_file_is_read_whoever_wrote_it() {
    let extension = r#"[{"domain":".shop.example","expirationDate":4102444800.5,"hostOnly":false,"httpOnly":true,"name":"sid","path":"/","sameSite":"no_restriction","secure":true,"session":false,"storeId":"0","value":"s1"},
            {"domain":"www.shop.example","hostOnly":true,"httpOnly":false,"name":"cart","path":"/","sameSite":"lax","secure":false,"session":true,"value":"c1"}]"#;
    let state = r#"{"cookies":[{"name":"sid","value":"s1","domain":".shop.example","path":"/","expires":4102444800.5,"httpOnly":true,"secure":true,"sameSite":"None"},
            {"name":"cart","value":"c1","domain":"www.shop.example","path":"/","expires":-1,"httpOnly":false,"secure":false,"sameSite":"Lax"}],"origins":[]}"#;
    let netscape = "# Netscape HTTP Cookie File\n#HttpOnly_.shop.example\tTRUE\t/\tTRUE\t4102444800\tsid\ts1\nwww.shop.example\tFALSE\t/\tFALSE\t0\tcart\tc1\n";
    for (what, text) in [("extension", extension), ("storage state", state), ("cookies.txt", netscape)] {
        let got = read_cookie_file(text, "www.shop.example").unwrap();
        assert_eq!(got.len(), 2, "{what}");
        let sid = got.iter().find(|c| c.name == "sid").unwrap();
        assert_eq!((sid.value.as_str(), sid.domain.as_str(), sid.host_only, sid.secure, sid.http_only), ("s1", "shop.example", false, true, true), "{what}");
        assert_eq!(sid.expires.map(|e| e as u64), Some(4102444800), "{what}");
        let cart = got.iter().find(|c| c.name == "cart").unwrap();
        assert_eq!((cart.domain.as_str(), cart.host_only, cart.expires), ("www.shop.example", true, None), "{what}");
    }
    let header = read_cookie_file("Cookie: sid=s1; cart=c=1", "www.shop.example").unwrap();
    assert_eq!(header.iter().map(|c| (c.name.as_str(), c.value.as_str(), c.host_only)).collect::<Vec<_>>(), [("sid", "s1", true), ("cart", "c=1", true)]);
    assert!(read_cookie_file("", "x.example").is_err());
    assert!(read_cookie_file("just some words\nand more", "x.example").is_err());
}

/// A host-only cookie goes to the browser through a URL on its host, so it stays host-only; a domain cookie names
/// its domain. SameSite=None is left out of a cookie that isn't Secure, which a browser would refuse.
#[test]
fn a_cookie_goes_to_the_browser_as_it_was_set() {
    let mut c = cookie("cart", "www.shop.example", true, "/cart");
    c.secure = false;
    c.same_site = Some("None".into());
    let v = c.to_cdp();
    assert_eq!(v["url"], "https://www.shop.example/cart");
    assert!(v.get("domain").is_none() && v.get("sameSite").is_none() && v.get("expires").is_none());
    let mut d = cookie("sid", "shop.example", false, "/");
    d.expires = Some(4102444800.0);
    d.same_site = Some("Lax".into());
    let v = d.to_cdp();
    assert_eq!((v["domain"].as_str(), v["sameSite"].as_str(), v["expires"].as_f64()), (Some(".shop.example"), Some("Lax"), Some(4102444800.0)));
}

/// The session goes into the host's own profile and the node's other profiles on the same site, never another
/// site's or a lookalike's.
#[test]
fn a_session_goes_into_this_sites_profiles_only() {
    let root = std::env::temp_dir().join(format!("unbrowse-import-profiles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for h in ["www.shop.example", "shop.example.evil.test", "other.example", "scratch"] {
        std::fs::create_dir_all(root.join(h)).unwrap();
    }
    let got = profiles_for(&root, "app.shop.example");
    assert_eq!(got, [root.join("app.shop.example"), root.join("www.shop.example")]);
    let _ = std::fs::remove_dir_all(&root);
}

/// Copying takes the cookie files, not the rest of the profile, and only when a cookie store is there.
#[test]
fn copying_takes_the_cookie_files_only() {
    let dir = std::env::temp_dir().join(format!("unbrowse-import-copy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = dir.join("profile");
    std::fs::create_dir_all(profile.join("Default")).unwrap();
    // An empty profile: nothing to copy.
    assert!(!copy_cookie_store(&profile, &dir.join("empty")).unwrap());
    std::fs::write(profile.join("Local State"), "{}").unwrap();
    std::fs::write(profile.join("Default/Cookies"), "sqlite").unwrap();
    std::fs::write(profile.join("Default/History"), "big history db").unwrap();
    let into = dir.join("copy");
    assert!(copy_cookie_store(&profile, &into).unwrap());
    assert!(into.join("Local State").is_file());
    assert!(into.join("Default/Cookies").is_file());
    assert!(!into.join("Default/History").exists(), "only the cookie files are copied, not history");
    let _ = std::fs::remove_dir_all(&dir);
}
