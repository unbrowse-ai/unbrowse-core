//! When an agent's request must wait for the user's tap on their phone (PRD US-016, FR-16).
//!
//! Only big payments ask: a request that spends more than the agent key's threshold, $25 unless
//! the user sets another. Other writes run without approval, within the sites the key may use.
//! A payment whose amount the node can't read is treated as big.

/// Money in US cents, so thresholds and amounts compare exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UsdCents(pub u64);

impl UsdCents {
    pub const fn dollars(d: u64) -> Self {
        Self(d * 100)
    }
}

/// What a request does, as far as approval cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Reads, and writes that move no money (sending a message, saving a draft).
    NoPayment,
    /// A write that spends money, with its amount if the node could read it.
    Payment { amount: Option<UsdCents> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovalPolicy {
    /// Payments above this ask for approval; at or below it they run.
    pub threshold: UsdCents,
}

impl Default for ApprovalPolicy {
    fn default() -> Self {
        Self { threshold: UsdCents::dollars(25) }
    }
}

impl ApprovalPolicy {
    pub fn needs_approval(&self, action: Action) -> bool {
        match action {
            Action::NoPayment => false,
            Action::Payment { amount: Some(amount) } => amount > self.threshold,
            Action::Payment { amount: None } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: ApprovalPolicy = ApprovalPolicy { threshold: UsdCents::dollars(25) };

    #[test]
    fn default_threshold_is_25_dollars() {
        assert_eq!(ApprovalPolicy::default(), P);
    }

    #[test]
    fn writes_without_payment_run() {
        assert!(!P.needs_approval(Action::NoPayment));
    }

    #[test]
    fn small_payments_run_and_the_threshold_itself_runs() {
        assert!(!P.needs_approval(Action::Payment { amount: Some(UsdCents(1_299)) }));
        assert!(!P.needs_approval(Action::Payment { amount: Some(UsdCents::dollars(25)) }));
    }

    #[test]
    fn payments_over_the_threshold_ask() {
        assert!(P.needs_approval(Action::Payment { amount: Some(UsdCents(2_501)) }));
    }

    #[test]
    fn a_payment_of_unknown_amount_asks() {
        assert!(P.needs_approval(Action::Payment { amount: None }));
    }

    #[test]
    fn the_threshold_is_per_key() {
        let cautious = ApprovalPolicy { threshold: UsdCents::dollars(5) };
        assert!(cautious.needs_approval(Action::Payment { amount: Some(UsdCents::dollars(10)) }));
        assert!(!P.needs_approval(Action::Payment { amount: Some(UsdCents::dollars(10)) }));
    }
}
