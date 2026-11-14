//! The asks the node makes of a site on its own initiative, each family held by one switch, read here and nowhere
//! else: an A/B of those asks runs arm A with no switch set (today's node) and arm B with all of them held.
//!
//! - `UNBROWSE_NO_SECOND_LOOK`: the second walk a just-learned route is held to (`verify_learned`).
//! - `UNBROWSE_NO_NONSENSE`: the probes that send the site a made-up value to see whether a call hears its caller.
//! - `UNBROWSE_NO_SHRINK`: the leave-one-out asks that find the least of a walk's chain the site still answers.
//!
//! A switch set to anything but empty or `0` holds its family. A held ask is skipped where it would be made, and one
//! line says so (`   [own-ask] held: <family> at <function>`) on the node's log, so the x-ray and the A/B can count it.

/// A family of the node's own asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ask {
    SecondLook,
    Nonsense,
    Shrink,
}

impl Ask {
    /// The environment switch that holds this family.
    pub fn switch(self) -> &'static str {
        match self {
            Ask::SecondLook => "UNBROWSE_NO_SECOND_LOOK",
            Ask::Nonsense => "UNBROWSE_NO_NONSENSE",
            Ask::Shrink => "UNBROWSE_NO_SHRINK",
        }
    }

    /// The family's name as the log says it.
    pub fn family(self) -> &'static str {
        match self {
            Ask::SecondLook => "second-look",
            Ask::Nonsense => "nonsense",
            Ask::Shrink => "shrink",
        }
    }
}

/// Whether a switch read as `value` holds its family: set, and neither empty nor `0`.
pub fn held_by(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| !v.is_empty() && v != "0")
}

/// Whether the family `a` is held on this node.
pub fn held(a: Ask) -> bool {
    held_by(std::env::var(a.switch()).ok().as_deref()) || held_here(a)
}

/// Whether the family `a` is held, said on the log as skipped at `at` when it is. The one call a gate makes.
pub fn held_at(a: Ask, at: &str) -> bool {
    if !held(a) {
        return false;
    }
    let line = format!("   [own-ask] held: {} at {at}", a.family());
    eprintln!("{line}");
    #[cfg(test)]
    SAID.with(|s| s.borrow_mut().push(line));
    true
}

// A test holds a family on its own thread, so tests that run side by side never see each other's switch.
#[cfg(test)]
thread_local! {
    static HELD: std::cell::RefCell<std::collections::HashSet<Ask>> = Default::default();
    static SAID: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn held_here(a: Ask) -> bool {
    HELD.with(|h| h.borrow().contains(&a))
}

#[cfg(not(test))]
fn held_here(_: Ask) -> bool {
    false
}

/// Runs `f` with `a` held on this thread: what it returned, and each `[own-ask]` line it said.
#[cfg(test)]
pub fn holding<T>(a: Ask, f: impl FnOnce() -> T) -> (T, Vec<String>) {
    HELD.with(|h| h.borrow_mut().insert(a));
    SAID.with(|s| s.borrow_mut().clear());
    let out = f();
    HELD.with(|h| h.borrow_mut().remove(&a));
    (out, SAID.with(|s| std::mem::take(&mut *s.borrow_mut())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every family a switch holds.
    const EVERY: &[Ask] = &[Ask::SecondLook, Ask::Nonsense, Ask::Shrink];

    #[test]
    fn the_switch_is_off_unless_set() {
        assert!(!held_by(None));
        assert!(!held_by(Some("")));
        assert!(!held_by(Some(" ")));
        assert!(!held_by(Some("0")));
        assert!(held_by(Some("1")));
        assert!(held_by(Some("yes")));
        for &a in EVERY {
            assert!(a.switch().starts_with("UNBROWSE_NO_"));
            // No switch held on this thread: the node asks as it does today.
            assert_eq!(held(a), held_by(std::env::var(a.switch()).ok().as_deref()));
        }
    }

    #[test]
    fn a_held_family_says_where_it_was_skipped() {
        let (was, said) = holding(Ask::SecondLook, || held_at(Ask::SecondLook, "somewhere"));
        assert!(was);
        assert_eq!(said, vec!["   [own-ask] held: second-look at somewhere".to_string()]);
        assert!(!held_here(Ask::SecondLook), "the hold ends with the closure");
    }
}
