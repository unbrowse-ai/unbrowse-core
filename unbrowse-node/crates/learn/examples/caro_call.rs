//! The browserless call, path by path: does the door guard everything, or only
//! the search?
use unbrowse_learn::http::ChromeFetch;
use unbrowse_learn::replay::{Fetch, Request};

fn main() {
    let jar: std::collections::HashMap<String, String> =
        std::fs::read_to_string("/tmp/unbrowse-jar/www.carousell.sg.json")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
    let cookies: String = jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    let mut chrome = ChromeFetch::new().unwrap().with_identity("unbrowse-node/0.1.0");
    for path in [
        "/",
        "/toys/q/",
        "/p/jellycat-sweet-little-penguin-toy-plushie-1469011490/",
        "/categories/toys-games-130/",
    ] {
        let url = format!("https://www.carousell.sg{path}");
        let req = Request {
            method: "GET".into(),
            url: url.parse().unwrap(),
            headers: vec![("cookie".into(), cookies.clone()), ("accept".into(), "text/html".into())],
            body: None,
            exchange: 0,
        };
        match chrome.fetch(&req) {
            Ok(e) => {
                let body = e.response_body.as_deref().unwrap_or("");
                println!("{:<52} {} len={} {}", path, e.status, body.len(),
                    if body.contains("Just a moment") { "INTERSTITIAL" } else if body.contains("\"results\":[") { "RESULTS" } else { "" });
                // The listings themselves, from the browserless response.
                if path == "/toys/q/" {
                    if let Some(at) = body.find("\"results\":[") {
                        let tail = &body[at..];
                        for m in tail.split("\"title\":\"").skip(1).take(5) {
                            if let Some(end) = m.find('"') {
                                println!("    listing: {}", &m[..end]);
                            }
                        }
                    }
                }
            }
            Err(e) => println!("{path:<52} error {e:?}"),
        }
    }
}
