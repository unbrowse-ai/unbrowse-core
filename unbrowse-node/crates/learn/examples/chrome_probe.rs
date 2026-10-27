use unbrowse_learn::http::ChromeFetch;
use unbrowse_learn::replay::{Fetch, Request};

fn main() {
    let target = std::env::args().nth(1).unwrap_or_else(|| "https://tls.peet.ws/api/all".into());
    let mut c = ChromeFetch::new().unwrap().with_identity("unbrowse-node/0.1.0");
    let req = Request { method: "GET".into(), url: target.parse().unwrap(), headers: vec![], body: None, exchange: 0 };
    let r = c.fetch(&req).unwrap();
    println!("status={} bytes={}", r.status, r.response_body.map(|b| b.len()).unwrap_or(0));
}
