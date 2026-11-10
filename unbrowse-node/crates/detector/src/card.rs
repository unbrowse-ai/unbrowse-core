//! Card numbers, as a property of the value: a run of 13 to 19 digits standing on its own, its digits in order with at
//! most one separator (a space, a dash or a dot) between two, whose Luhn check digit is right. Every payment card
//! number carries that check (ISO/IEC 7812), so no issuer, brand or range is named here.
//!
//! This is not a pattern of `unbrowse-detector/1`: the pinned set is what a verifier and the leak prover read, and a new
//! pattern there is a new version. It is what the publishing node refuses before it lists a body (`recipe::leaks`), so
//! a card number a walk captured never leaves this machine in a recipe.

/// What may stand between two digits of a grouped card number.
fn separator(b: u8) -> bool {
    matches!(b, b' ' | b'-' | b'.')
}

/// Whether `digits` pass the Luhn check: from the right, every second digit doubled (less 9 when over 9), the sum a
/// multiple of 10.
pub fn luhn(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| {
            let d = u32::from(d - b'0');
            if i % 2 == 1 {
                let x = d * 2;
                if x > 9 { x - 9 } else { x }
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// Where the first card number in `bytes` starts, if it holds one.
pub fn find(bytes: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() || (i > 0 && bytes[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        // The whole run from here: digits, and single separators that have a digit after them.
        let start = i;
        let mut digits = Vec::new();
        let mut j = i;
        while j < bytes.len() {
            if bytes[j].is_ascii_digit() {
                digits.push(bytes[j]);
                j += 1;
            } else if separator(bytes[j]) && bytes.get(j + 1).is_some_and(u8::is_ascii_digit) && !digits.is_empty() {
                j += 1;
            } else {
                break;
            }
        }
        if (13..=19).contains(&digits.len()) && luhn(&digits) {
            return Some(start);
        }
        i = j.max(i + 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Luhn-valid run of 13 to 19 digits is a card number however it is grouped; one digit off, too short, too long
    /// or part of a longer number, it is not.
    #[test]
    fn a_card_number_is_found_however_it_is_grouped() {
        for body in [
            "4242424242424242",
            r#"{"pan":"4242 4242 4242 4242"}"#,
            "card=4242-4242-4242-4242&x=1",
            "3782 822463 10005",
            "6011.1111.1111.1117",
            "4222222222222",
        ] {
            assert!(find(body.as_bytes()).is_some(), "{body}");
        }
        for body in [
            "4242424242424241",
            "424242424242",
            "42424242424242424242",
            "4242 4242 4242 4241",
            r#"{"id":"order-1"}"#,
            "4242--4242-4242-4242",
        ] {
            assert!(find(body.as_bytes()).is_none(), "{body}");
        }
    }
}
