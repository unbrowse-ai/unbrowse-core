//! The in-process mint, live: one library call, no CLI, no daemon.

use unbrowse_learn::mint::{BrowserMint, Mint};

fn main() {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://www.carousell.sg/toys/q/".to_string());
    let mut mint = BrowserMint {
        browser: "unused-in-process".into(),
        session: "mintprobe".into(),
        capture_dir: std::env::temp_dir().join("mintprobe-capture"),
        profile: dirs::home_dir().map(|h| {
            h.join(".unbrowse/profiles/www.carousell.sg").to_string_lossy().into_owned()
        }),
        _host: url.clone(),
    };
    let t = std::time::Instant::now();
    match mint.mint(&url.parse().unwrap()) {
        Ok(s) => {
            println!("== in-process mint: {} cookies, {} tokens in {:.1}s",
                s.cookies.len(), s.tokens.len(), t.elapsed().as_secs_f32());
            let mut names: Vec<_> = s.cookies.keys().cloned().collect();
            names.sort();
            println!("   {}", names.join(" "));
        }
        Err(e) => println!("== mint failed: {e:?}"),
    }
}
