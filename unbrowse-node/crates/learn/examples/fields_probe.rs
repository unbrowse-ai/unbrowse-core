//! Which fields a call would hand back by default for an answer kept in a file: for checking the chooser against a real
//! answer without asking its site again.
//!
//!   cargo run -p unbrowse-learn --example fields_probe -- <answer.json> "<goal>" [asked value]...

use unbrowse_learn::fields;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(file), Some(goal)) = (args.next(), args.next()) else { panic!("usage: fields_probe <answer.json> <goal> [asked]...") };
    let asked: Vec<String> = args.collect();
    let answer: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).expect("the answer file")).expect("the answer as JSON");
    let all = fields::paths(&answer);
    let chosen = fields::defaults(&all, &goal, &asked);
    println!("{} fields in the answer; {} chosen:", all.len(), chosen.len());
    for path in &chosen {
        let example = all.iter().find(|f| &f.path == path).and_then(|f| f.example.clone()).unwrap_or_default();
        println!("  {path}  = {}", example.chars().take(60).collect::<String>());
    }
}
