//! The harness-level bypass, called: one line per site.
//!
//!     unbrowse <url> [url...]

fn main() {
    let urls: Vec<String> = std::env::args().skip(1).collect();
    let urls = if urls.is_empty() {
        vec!["https://www.carousell.sg/toys/q/".to_string()]
    } else {
        urls
    };
    let site = unbrowse_learn::site::Site::new();
    for url in &urls {
        let t = std::time::Instant::now();
        match site.fetch(url) {
            Ok(page) => println!(
                "{:<44} {} {:>9} bytes  from {:<11} cookies={:<4} gates={}  {:.1}s",
                url.chars().take(44).collect::<String>(),
                page.status,
                page.body.len(),
                match page.source {
                    unbrowse_learn::site::Source::Browserless => "browserless",
                    unbrowse_learn::site::Source::Walk => "walk",
                },
                page.cookies,
                if page.gates.is_empty() { "-".to_string() } else { page.gates.join(",") },
                t.elapsed().as_secs_f32(),
            ),
            Err(e) => println!("{:<44} failed: {}", url.chars().take(44).collect::<String>(), e.chars().take(60).collect::<String>()),
        }
    }
}
