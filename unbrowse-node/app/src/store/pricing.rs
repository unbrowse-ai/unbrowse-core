//! The node's fee and how it moves (`pricing.json`), and the routes it stakes on (`stakes.json`).

use serde::{Deserialize, Serialize};

use super::*;

/// The node's price: one detail fee for every route it lists, set on the chain, and whether the node moves it once an
/// epoch with its own demand and what other contributors charge for the same sites, between the owner's floor and
/// ceiling. It moves by default: the protocol sets no price (R3.30), so contributors compete it down.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Pricing {
    pub auto: bool,
    pub floor: f64,
    pub ceiling: f64,
    /// The epoch the fee was last looked at, the block that look ended on, and the paid fetches it counted.
    pub epoch: u64,
    pub block: u64,
    pub lines: u64,
}

impl Default for Pricing {
    fn default() -> Self {
        Self { auto: true, floor: 0.0001, ceiling: 1.0, epoch: 0, block: 0, lines: 0 }
    }
}

impl Pricing {
    /// The next epoch's fee: up a tenth when more paid fetches came than the epoch before, the same when demand
    /// held. When fewer or none came it falls: halfway to `market`, the median other contributors charge for the same
    /// sites, when that is lower, else a tenth. Always within the floor and ceiling.
    pub fn next_fee(&self, fee: f64, lines: u64, market: Option<f64>) -> f64 {
        let moved = if lines > self.lines {
            fee * 1.1
        } else if lines < self.lines || lines == 0 {
            match market {
                Some(m) if m < fee * 0.9 => (fee + m) / 2.0,
                _ => fee * 0.9,
            }
        } else {
            fee
        };
        let rounded = (moved * 1e6).round() / 1e6;
        rounded.clamp(self.floor, self.ceiling.max(self.floor))
    }

    /// Whether an auto-priced node looks at its fee in `epoch`: once an epoch, the first look after the last.
    pub fn due(&self, epoch: u64) -> bool {
        self.auto && epoch > self.epoch
    }

    /// This epoch's look: records it (the epoch, the block it ended on and the paid fetches it counted) and gives the
    /// fee to set, if it moves. The record is saved before the fee is sent, so the look happens once an epoch however
    /// the send ends: a send that landed but answered an error is never followed by a second step from the fee it set.
    pub fn look(&mut self, epoch: u64, block: u64, lines: u64, fee: f64, market: Option<f64>, listed: bool) -> Option<f64> {
        let next = self.next_fee(fee, lines, market);
        self.epoch = epoch;
        self.block = block;
        self.lines = lines;
        (listed && fee > 0.0 && (next - fee).abs() > 1e-9).then_some(next)
    }
}

/// The routes this node has staked on, by the id the owner named them with: the verifier checks each (R6.27).
pub fn load_stakes() -> Vec<String> {
    read_json(&home().join("stakes.json"), &unbrowse_files::STAKES)
}

pub fn remember_stake(route_id: &str) {
    let mut all = load_stakes();
    if !all.iter().any(|r| r == route_id) {
        all.push(route_id.to_string());
        keep_json(&home().join("stakes.json"), &unbrowse_files::STAKES, &all);
    }
}

pub fn load_pricing() -> Pricing {
    read_json(&home().join("pricing.json"), &unbrowse_files::PRICING)
}

pub fn save_pricing(p: &Pricing) -> Result<(), String> {
    write_json(&home().join("pricing.json"), &unbrowse_files::PRICING, p)
}

#[cfg(test)]
mod pricing_tests {
    use super::Pricing;

    fn after(lines_before: u64) -> Pricing {
        Pricing { auto: true, floor: 0.05, ceiling: 0.2, lines: lines_before, ..Pricing::default() }
    }

    #[test]
    fn the_fee_follows_demand_within_its_bounds() {
        assert_eq!(after(3).next_fee(0.1, 5, None), 0.11, "more paid fetches raise it");
        assert_eq!(after(5).next_fee(0.1, 3, None), 0.09, "fewer lower it");
        assert_eq!(after(4).next_fee(0.1, 4, None), 0.1, "steady demand holds it");
        assert_eq!(after(0).next_fee(0.1, 0, None), 0.09, "no demand at all lowers it");
        assert_eq!(after(1).next_fee(0.195, 9, None), 0.2, "never above the ceiling");
        assert_eq!(after(9).next_fee(0.052, 1, None), 0.05, "never below the floor");
    }

    /// Losing sales to a cheaper market, the fee moves halfway to it; a market that isn't cheaper changes nothing,
    /// and gaining sales is never answered by cutting the price.
    #[test]
    fn a_falling_fee_moves_toward_what_others_charge() {
        assert_eq!(after(5).next_fee(0.1, 1, Some(0.02)), 0.06, "halfway to a much cheaper market");
        assert_eq!(after(5).next_fee(0.1, 1, Some(0.095)), 0.09, "a market barely cheaper: a tenth, as before");
        assert_eq!(after(5).next_fee(0.1, 1, Some(0.5)), 0.09, "a dearer market changes nothing");
        assert_eq!(after(3).next_fee(0.1, 5, Some(0.02)), 0.11, "gaining sales raises it, whatever others charge");
        assert_eq!(after(4).next_fee(0.1, 4, Some(0.02)), 0.1, "steady demand holds it");
    }

    /// A look moves the fee one step and is recorded before the fee is sent: a `setFee` that landed but answered an
    /// error, retried a minute later, finds the epoch already looked at, so the fee never compounds within an epoch.
    #[test]
    fn auto_pricing_moves_the_fee_once_per_epoch() {
        let mut p = after(3);
        assert!(p.due(7));
        assert_eq!(p.look(7, 100, 5, 0.1, None, true), Some(0.11), "more demand: up a tenth");
        // The send landed (the chain's fee is 0.11 now) and errored. The next pass, same epoch, same demand:
        assert!(!p.due(7), "the epoch is recorded before the send");
        // Had it looked again it would have moved from the new fee once more, to 0.121.
        assert_eq!(p.next_fee(0.11, 5, None), 0.11, "and against this epoch's record, the same demand holds the fee");
        assert!(p.due(8), "the next epoch looks again");
        assert_eq!(p.look(8, 200, 5, 0.11, None, true), None, "steady demand holds it");
        assert_eq!(p.look(9, 300, 0, 0.11, None, false), None, "nothing listed: nothing to send");
        assert_eq!((p.epoch, p.block, p.lines), (9, 300, 0));
    }

    #[test]
    fn a_new_node_prices_itself_and_competes_downward() {
        let p = Pricing::default();
        assert!(p.auto, "auto pricing is on until the owner turns it off");
        assert!(p.floor < 0.01, "the floor leaves room below the suggested starting price");
        let old: Pricing = serde_json::from_str(r#"{"auto":false,"floor":0.05,"ceiling":0.2}"#).unwrap();
        assert!(!old.auto, "an owner who turned it off keeps it off");
    }
}
