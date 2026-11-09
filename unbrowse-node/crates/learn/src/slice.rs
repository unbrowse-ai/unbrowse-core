//! Picking out the bits of a page's code a producer needs: the write site, the functions it calls, the module that
//! defines them, and the code that initializes them. A page's bundle runs to megabytes; a producer is a few functions.
//!
//! Nothing here knows a site. The slice starts at the place the walk found the value being written, takes the
//! enclosing function or statement, reads the names it uses, and follows each one to the code that defines it — in
//! this script or another the page loaded. The result is what an agent (or a call) reads: the code that makes the
//! value, and as little of the rest as the walk can tell.

use std::collections::HashSet;

use crate::signing::Producer;

/// How much code a slice may carry. A producer is a few functions; a route's evidence stays an exchange, not a walk.
const CAP: usize = 64 * 1024;

/// One piece of a page's code: where it is, why it is here, and its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub script: String,
    pub from: usize,
    pub to: usize,
    /// The write site, or the name whose definition this piece is.
    pub name: String,
    pub src: String,
}

/// The code a producer needs, in the order it was found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Slice {
    pub pieces: Vec<Piece>,
    pub bytes: usize,
}

impl Slice {
    /// The slice as an agent reads it: each piece under a line saying where it is and why.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for p in &self.pieces {
            out.push_str(&format!("// {} @ {}..{} ({})\n{}\n", p.script, p.from, p.to, p.name, p.src));
        }
        out
    }

    fn push(&mut self, script: &str, (from, to): (usize, usize), src: String, name: &str) {
        if src.trim().is_empty() || self.bytes + src.len() > CAP {
            return;
        }
        // The same script, again: a range already held is not carried twice.
        if self.pieces.iter().any(|p| p.script == script && from >= p.from && to <= p.to) {
            return;
        }
        self.bytes += src.len();
        self.pieces.push(Piece { script: script.to_string(), from, to, name: name.to_string(), src });
    }
}

/// The code the write site at `producer` needs, followed from the names it uses.
pub fn of(scripts: &[(&str, &str)], producer: &Producer) -> Slice {
    let mut slice = Slice::default();
    let Some((url, body)) = scripts.iter().find(|(u, _)| *u == producer.script) else { return slice };
    let Some(site) = around(body, producer.at) else { return slice };
    slice.push(url, (site.0, site.1), site.2.clone(), "write site");
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: Vec<(String, usize)> = Vec::new();
    names(&site.2, &mut queue);
    // A definition may itself call something: follow two steps out. That covers a write site's encoder and the helper
    // the encoder hashes with; a deeper chain is the page's framework, not the producer.
    while let Some((name, depth)) = queue.pop() {
        if depth > 2 || slice.bytes >= CAP {
            break;
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        for (script, src) in scripts {
            let Some(at) = defines(src, &name) else { continue };
            let Some(piece) = around(src, at) else { continue };
            let mut more = Vec::new();
            names(&piece.2, &mut more);
            slice.push(script, (piece.0, piece.1), piece.2, &name);
            for (n, _) in more {
                queue.push((n, depth + 1));
            }
            break;
        }
    }
    slice
}

/// The function or statement `at` sits in, as (from, to, source). A function whose braces enclose `at` is the unit;
/// without one, the statement between `;`/`,` at the same depth; failing that, the line.
fn around(src: &str, at: usize) -> Option<(usize, usize, String)> {
    let at = at.min(src.len());
    if let Some(span) = enclosing_function(src, at) {
        return Some((span.0, span.1, src[span.0..span.1].to_string()));
    }
    if let Some(span) = enclosing_brace(src, at) {
        return Some((span.0, span.1, src[span.0..span.1].to_string()));
    }
    let start = src[..at].rfind([';', '\n']).map(|i| i + 1).unwrap_or(0);
    let end = src[at..].find([';', '\n']).map(|i| at + i + 1).unwrap_or(src.len());
    Some((start, end, src[start..end].to_string()))
}

/// The nearest `function` whose body encloses `at`: its `(from, to)`, from the keyword to the matching brace.
fn enclosing_function(src: &str, at: usize) -> Option<(usize, usize)> {
    let bytes = src.as_bytes();
    let mut search = at;
    loop {
        let head = src[..search].rfind("function")?;
        // The keyword must be a word: not `myfunction`.
        let before = head.checked_sub(1).and_then(|i| bytes.get(i)).copied();
        if before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$') {
            search = head;
            continue;
        }
        // From `function`, the first `{` opens the body; `at` must be inside its match.
        let open = src[head..].find('{').map(|i| head + i)?;
        if open > at {
            search = head;
            continue;
        }
        let Some(close) = matching_brace(src, open) else { search = head; continue };
        if close >= at {
            return Some((head, close + 1));
        }
        search = head;
    }
}

/// The nearest `{` whose matching `}` encloses `at`.
fn enclosing_brace(src: &str, at: usize) -> Option<(usize, usize)> {
    let mut search = at;
    while let Some(open) = src[..search].rfind('{') {
        if let Some(close) = matching_brace(src, open) {
            if close >= at {
                return Some((open, close + 1));
            }
        }
        if open == 0 {
            break;
        }
        search = open;
    }
    None
}

/// The `}` matching the `{` at `open`, skipping string literals and comments.
fn matching_brace(src: &str, open: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'\'' | b'"' | b'`' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        break;
                    }
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = src[i..].find('\n').map(|n| i + n).unwrap_or(bytes.len());
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = src[i..].find("*/").map(|n| i + n + 1).unwrap_or(bytes.len());
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The names a piece of code uses: identifiers long enough to mean something, without the language's words and the
/// browser's globals (which are never a producer's definition in a bundle).
fn names(code: &str, out: &mut Vec<(String, usize)>) {
    let mut word = String::new();
    for ch in code.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
            word.push(ch);
        } else {
            push_name(std::mem::take(&mut word), out);
        }
    }
    push_name(word, out);
}

fn push_name(w: String, out: &mut Vec<(String, usize)>) {
    if w.len() >= 3 && !COMMON.iter().any(|c| c.eq_ignore_ascii_case(&w)) && !out.iter().any(|(n, _)| *n == w) {
        out.push((w, 0));
    }
}

const COMMON: &[&str] = &[
    "function", "return", "window", "document", "this", "true", "false", "null", "undefined", "var", "let", "const",
    "new", "typeof", "async", "await", "else", "for", "while", "catch", "try", "throw", "from", "require", "default",
    "toString", "prototype", "length", "string", "number", "object", "value", "type", "then", "push", "shift", "charAt",
    "slice", "substr", "substring", "replace", "split", "join", "parse", "stringify", "encode", "decode", "getItem",
    "setItem", "addEventListener", "removeEventListener", "setTimeout", "clearTimeout", "console", "Math", "Date", "JSON",
    "URL", "Error", "Array", "Object", "String", "Number", "Boolean", "Promise", "document", "location", "navigator",
];

/// Where a script defines `name`, by the forms a definition takes in a bundle: a function, an assignment, a
/// `var`/`let`/`const`, a quoted key, a property, or a `window.<name>` assignment. A name is read with its case and
/// underscores folded, so a module's `cSign` is found for a write site's `c_sign`.
pub(crate) fn defines(src: &str, name: &str) -> Option<usize> {
    let groups: [Vec<String>; 5] = [
        vec![format!("function {name}"), format!("{name}=function"), format!("{name} = function"), format!("{name}:function"), format!("{name}: function")],
        vec![format!("var {name}"), format!("let {name}"), format!("const {name}")],
        vec![format!("\"{name}\""), format!("'{name}'")],
        vec![format!(".{name}="), format!(".{name} ="), format!("window.{name}="), format!("window.{name} ="), format!("self.{name}="), format!("self.{name} =")],
        vec![format!("{name}="), format!("{name} =")],
    ];
    for group in groups {
        if let Some(at) = group.iter().filter_map(|p| src.find(p)).min() {
            return Some(at);
        }
    }
    let folded: String = name.chars().filter(|c| *c != '_' && *c != '$').collect::<String>().to_ascii_lowercase();
    if folded.len() >= 3 && folded != name.to_ascii_lowercase() {
        if let Some(at) = find_ci(src, &folded) {
            return Some(at);
        }
    }
    None
}

fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    (!n.is_empty()).then(|| hay.as_bytes().windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn producer(url: &str, at: usize) -> Producer {
        Producer { script: url.into(), at }
    }

    /// The slice starts at the write site and follows the names it uses to their definitions, in this script or
    /// another: the encoder and the hash it calls. A function the value never touches is not carried.
    #[test]
    fn a_slice_is_the_write_site_and_the_code_it_calls() {
        let site = r#"(function(){var t=this;t.headers["w-payload-source"]=window.c_sign.toString(md5(t.body))})()"#;
        let module = r#"function cSign(t){return "1.0.9@102!"+t}"#;
        let md5 = r#"function md5(s){return s.length}"#;
        let noise = r#"function tracker(){for(var i=0;i<9;i++){send(i)}}"#;
        let scripts = vec![
            ("https://cdn.example/app.js", site),
            ("https://cdn.example/csign.js", module),
            ("https://cdn.example/hash.js", md5),
            ("https://cdn.example/noise.js", noise),
        ];
        let slice = of(&scripts, &producer("https://cdn.example/app.js", site.find("w-payload-source").unwrap()));
        let text = slice.text();
        assert!(text.contains("w-payload-source"), "{text}");
        assert!(text.contains("cSign"), "the encoder the write site calls: {text}");
        assert!(text.contains("function md5"), "the hash the encoder calls: {text}");
        assert!(!text.contains("tracker"), "a function the value never touches is not carried: {text}");
        assert!(slice.bytes > 0 && slice.bytes <= CAP);
    }

    /// Braces inside strings and comments are not the function's: the slice ends where the function does.
    #[test]
    fn a_braces_inside_a_string_do_not_end_the_function() {
        let code = "function f(){ var s = '} not the end {'; return s } function g(){return 1}";
        let at = code.find("return s").unwrap();
        let (from, to, src) = around(code, at).unwrap();
        assert!(from < at && to > at);
        assert!(src.contains("return s"));
        assert!(!src.contains("function g"), "{src}");
    }

    /// A definition is found wherever the bundle spells it, including a module's camel case for a write site's snake.
    #[test]
    fn a_name_is_found_with_its_case_and_underscores_folded() {
        let src = "var e=1;function cSign(t){return t}";
        assert!(defines(src, "c_sign").is_some());
        assert!(defines(src, "nothing").is_none());
    }

    /// A slice is bounded: a chain of definitions stops at the cap, never carrying a bundle.
    #[test]
    fn a_slice_is_bounded() {
        let big = format!("function cSign(t){{return '{}'}}", "x".repeat(CAP * 2));
        let scripts = vec![("https://cdn.example/app.js", "window.c_sign.toString(md5(body))"), ("https://cdn.example/big.js", big.as_str())];
        let slice = of(&scripts, &producer("https://cdn.example/app.js", 0));
        assert!(slice.bytes <= CAP, "{}", slice.bytes);
    }
}
