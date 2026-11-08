//! Whether a text sends a value, read the way a server reads it: through every layer of escaping it was sent in.

/// Whether `text` (an address, a body, a frame) sends `value`, read the way a server reads it: each layer of
/// escaping undone in turn (`%20` or `+` for a space, `\"` or `é` inside a JSON string) until nothing changes,
/// so a value nested at any depth (a form string inside JSON inside a query) is still seen. Case is ignored.
pub fn carries_text(text: &str, value: &str) -> bool {
    let value = value.to_lowercase();
    !value.trim().is_empty() && readings(text).iter().any(|r| r.contains(&value))
}

/// Whether `text` holds `value` whole, read the same way as [`carries_text`]: not as part of a longer word or number
/// (`1234` isn't said back by `12345`), so a short value doesn't turn up in a big answer by chance.
pub fn carries_whole(text: &str, value: &str) -> bool {
    let value = value.to_lowercase();
    if value.trim().is_empty() {
        return false;
    }
    readings(text).iter().any(|r| {
        r.match_indices(value.as_str()).any(|(at, _)| {
            let before = r[..at].chars().next_back();
            let after = r[at + value.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    })
}

/// Every layer of a text, from as sent to fully unescaped, in lower case.
fn readings(text: &str) -> Vec<String> {
    let mut out = vec![text.to_lowercase()];
    let mut cur = text.to_string();
    // Each pass undoes one layer; the depth is bounded so a text that keeps changing can't loop.
    for _ in 0..8 {
        let unquoted = percent_encoding::percent_decode_str(&cur.replace('+', " ")).decode_utf8_lossy().into_owned();
        let next = unescape_json(&unquoted);
        if next == cur {
            break;
        }
        out.push(unquoted.to_lowercase());
        out.push(next.to_lowercase());
        cur = next;
    }
    out
}

/// A text with JSON's string escapes undone wherever they sit; anything that isn't one is left as it was.
fn unescape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let hex4 = |chars: &mut std::iter::Peekable<std::str::Chars>| -> Option<u32> {
        let code: String = (0..4).filter_map(|_| chars.next_if(|c| c.is_ascii_hexdigit())).collect();
        (code.len() == 4).then(|| u32::from_str_radix(&code, 16).ok()).flatten()
    };
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some('u') => match hex4(&mut chars) {
                Some(hi @ 0xD800..=0xDBFF) => {
                    let lo = (chars.next_if_eq(&'\\').is_some() && chars.next_if_eq(&'u').is_some()).then(|| hex4(&mut chars)).flatten();
                    match lo {
                        Some(lo @ 0xDC00..=0xDFFF) => out.extend(char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))),
                        _ => out.push('\u{FFFD}'),
                    }
                }
                Some(code) => out.push(char::from_u32(code).unwrap_or('\u{FFFD}')),
                None => out.push_str("\\u"),
            },
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}
