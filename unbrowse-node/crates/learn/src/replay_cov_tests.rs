//! How a step's request is shaped and written (UNB-208): the headers a script's call says, and the bodies replay builds.
use super::*;
use crate::graph::{Body, PartTemplate, Step};

fn a_step(method: &str, body: Option<Body>) -> Step {
    Step {
        page_signed: false,
        page_producers: Vec::new(),
        exchange: 1,
        method: method.into(),
        status: 200,
        url: "https://shop.example/api/save".into(),
        fields: vec![],
        body,
        response_shape: None,
        needs_browser: false,
        reads_page: false,
        sets_cookie: false,
        on_load: false,
        foreign: false,
        held: vec![],
        fallbacks: Vec::new(),
    }
}

fn shaped(method: &str, url: &str, page: Option<&str>, mut headers: Vec<(String, String)>) -> Vec<(String, String)> {
    script_shape(&a_step(method, None), false, &url.parse().unwrap(), page, &mut headers);
    headers
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// A script's call says where it comes from as a browser's fetch does: the same origin, the same site (another host of
/// it), or another site; a POST names its origin; what the route sets itself stands; a page asked for as a page is
/// shaped by nothing here.
#[test]
fn a_scripts_call_says_the_page_it_comes_from_as_a_browsers_fetch_does() {
    let same = shaped("GET", "https://shop.example/api/x", None, vec![]);
    assert_eq!((header(&same, "sec-fetch-site"), header(&same, "referer"), header(&same, "origin")), (Some("same-origin"), Some("https://shop.example/"), None));
    assert_eq!((header(&same, "sec-fetch-mode"), header(&same, "sec-fetch-dest"), header(&same, "accept")), (Some("cors"), Some("empty"), Some("application/json, text/plain, */*")));
    let site = shaped("GET", "https://api.shop.example/x", Some("https://www.shop.example"), vec![]);
    assert_eq!(header(&site, "sec-fetch-site"), Some("same-site"));
    let cross = shaped("POST", "https://api.shop.example/x", Some("https://www.other.example"), vec![]);
    assert_eq!((header(&cross, "sec-fetch-site"), header(&cross, "origin"), header(&cross, "referer")), (Some("cross-site"), Some("https://www.other.example"), Some("https://www.other.example/")));
    let own = shaped("GET", "https://shop.example/x", None, vec![("Accept".into(), "text/csv".into()), ("Referer".into(), "https://shop.example/mine".into())]);
    assert_eq!((header(&own, "Accept"), header(&own, "Referer")), (Some("text/csv"), Some("https://shop.example/mine")), "the route's own headers win");
    assert!(header(&own, "accept").is_none() && header(&own, "referer").is_none(), "and are not said twice");
    let mut page = vec![];
    script_shape(&a_step("GET", None), true, &"https://shop.example/".parse().unwrap(), None, &mut page);
    assert!(page.is_empty(), "a page asked for as a page gets nothing added");
}

/// A body replay can't write is refused by step: one that is neither JSON nor a form, and a file's bytes, which are
/// sent by their own protocol.
#[test]
fn a_body_that_is_neither_json_nor_form_nor_multipart_is_refused_by_step() {
    for body in [Body::Other, Body::Upload { input: "file".into(), protocol: crate::upload::Protocol::Single, content_type: None }] {
        let e = request_body(3, &a_step("POST", Some(body)), &[]).unwrap_err();
        assert!(matches!(e, ReplayError::UnsupportedBody { step: 3, .. }), "{e}");
    }
    assert_eq!(request_body(1, &a_step("GET", None), &[]).unwrap(), None);
}

/// A multipart body is sent on its recorded boundary, each part with its own headers: a constant text, a JSON part
/// filled from the call's values, and a part the caller gives. A value that holds the boundary would close its part
/// and open another, and is refused.
#[test]
fn a_multipart_body_is_written_on_its_boundary_with_each_parts_headers() {
    let part = |name: &str| PartTemplate { name: name.into(), filename: None, content_type: None, text: None, json: None, types: Default::default() };
    let parts = vec![
        PartTemplate { text: Some("fixed".into()), ..part("note") },
        PartTemplate { filename: Some("a.txt".into()), content_type: Some("text/plain".into()), ..part("file") },
        PartTemplate { json: Some(serde_json::json!({ "q": null, "k": 1 })), types: [("/q".to_string(), "string".to_string())].into(), ..part("meta") },
    ];
    let step = a_step("POST", Some(Body::Multipart { boundary: "BND".into(), parts }));
    let values = vec![(Loc::Part("file".into(), String::new()), "the file's text".to_string()), (Loc::Part("meta".into(), "/q".into()), "lamps".to_string())];
    let written = request_body(1, &step, &values).unwrap().unwrap();
    assert_eq!(
        written,
        "--BND\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nfixed\r\n\
         --BND\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nthe file's text\r\n\
         --BND\r\nContent-Disposition: form-data; name=\"meta\"\r\n\r\n{\"q\":\"lamps\",\"k\":1}\r\n\
         --BND--\r\n"
    );
    let closing = vec![(Loc::Part("file".into(), String::new()), "x\r\n--BND\r\nContent-Disposition: form-data; name=\"admin\"".to_string())];
    let e = request_body(1, &step, &closing).unwrap_err();
    assert!(matches!(&e, ReplayError::BreaksBody { part, .. } if part == "file"), "{e}");
}

/// A form body sends what the route's field gives, else the walk's constant; an optional input nobody gave, with no
/// constant to stand, is not sent, and a field with neither is sent empty.
#[test]
fn a_form_leaves_out_an_optional_input_nobody_gave() {
    let mut step = a_step("POST", Some(Body::Form { fields: vec![("q".into(), Some("walked".into())), ("opt".into(), None), ("tag".into(), None)] }));
    step.fields.push(crate::graph::Field { loc: Loc::Form("opt".into()), class: Class::Input { name: "opt".into(), secret: false, default: None, optional: true } });
    let values = vec![(Loc::Form("q".into()), "lamps & more".to_string())];
    assert_eq!(request_body(1, &step, &values).unwrap().unwrap(), "q=lamps+%26+more&tag=");
    assert_eq!(request_body(1, &step, &[]).unwrap().unwrap(), "q=walked&tag=", "no value given: the walk's constant stands");
}

/// A site that answers with a door, a gone source, a new shape or a missing mint has changed; any other failure has not.
#[test]
fn a_stale_route_is_one_the_site_answered_otherwise_than_it_did() {
    let door = crate::graph::Door::answered(&crate::trace::Exchange { method: "GET".into(), url: "https://shop.example/".parse().unwrap(), request_headers: vec![], request_body: None, status: 403, response_headers: vec![], response_body: Some("<title>One moment</title><script src=/check.js></script>".into()), response_mime: "text/html".into(), resource_type: None, main_frame: None });
    if let Some(door) = door {
        assert!(ReplayError::Door { step: 1, url: String::new(), status: 403, door, wall: None }.is_stale());
    }
    assert!(ReplayError::Failed { step: 1, url: String::new(), status: 401, body: String::new() }.is_stale());
    assert!(!ReplayError::Failed { step: 1, url: String::new(), status: 500, body: String::new() }.is_stale());
    assert!(ReplayError::MissingMinted("sid".into()).is_stale());
    assert!(!ReplayError::MissingInput("q".into()).is_stale());
}
