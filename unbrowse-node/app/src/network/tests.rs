use super::*;

/// External security review round 3, 2026-11-04. A server takes no line a claim can never pay: one naming more
/// servers than a claim pays (the contract's own bound), nor one the voucher's total can't cover beside the
/// stream's lines it keeps already.
#[test]
fn a_server_takes_no_line_a_claim_could_never_pay() {
    let (one, ten) = (U256::from(1u64), U256::from(10u64));
    assert!(claimable_line(MAX_SERVERS, one, ten, U256::ZERO).is_ok());
    assert!(claimable_line(MAX_SERVERS + 1, one, ten, U256::ZERO).unwrap_err().contains("servers"));
    assert!(claimable_line(4_000, one, ten, U256::ZERO).is_err(), "a list no block could carry");
    assert!(claimable_line(1, one, ten, U256::from(9u64)).is_ok(), "exactly the total");
    assert!(claimable_line(1, one, ten, ten).unwrap_err().contains("voucher's total"));
    let contract = include_str!("../../../../unbrowse-settlement/src/lean/LeanSettlement.sol");
    assert!(contract.contains(&format!("MAX_SERVERS = {MAX_SERVERS};")), "the node's bound is the contract's");
}

/// A deployment on `chain_id` at `settlement`, its USDC of 18 decimals.
fn domain(chain_id: u64, settlement: Address) -> chain::Deployment {
    chain::Deployment { settlement, chain_id, ..Default::default() }
}

const BODY: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

fn signed(d: &chain::Deployment) -> BodyVoucher {
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let payer = chain::owner_address(&keys).unwrap();
    sign_body_voucher(&keys, 0, &chain::domain(d), payer, FixedBytes::repeat_byte(7), BODY, d.fee_units(0.5), 3).unwrap()
}

/// The fee `x` whole USDC as the chain holds it on `d`.
fn fee(d: &chain::Deployment, x: f64) -> U256 {
    d.fee_units(x)
}

#[test]
fn a_body_voucher_pays_for_the_body_and_entry_it_names() {
    let d = domain(5042, Address::repeat_byte(1));
    let v = signed(&d);
    assert_eq!(check_body_voucher(&v, &d, FixedBytes::repeat_byte(7), BODY, fee(&d, 0.5)).unwrap(), v.agent);
    assert_eq!(BodyVoucher::from_bytes(&v.to_bytes()).unwrap(), v, "it travels as its bytes");
}

/// One payment can't fetch another body: a voucher shown for another entry, or for another body of the same
/// entry, is refused, whatever it pays.
#[test]
fn a_body_voucher_never_pays_for_another_entry_or_body() {
    let d = domain(5042, Address::repeat_byte(1));
    let v = signed(&d);
    assert!(check_body_voucher(&v, &d, FixedBytes::repeat_byte(8), BODY, fee(&d, 0.5)).unwrap_err().contains("another entry"));
    let other = format!("sha256:{}", "22".repeat(32));
    assert!(check_body_voucher(&v, &d, FixedBytes::repeat_byte(7), &other, fee(&d, 0.5)).unwrap_err().contains("another body"));
}

#[test]
fn a_body_voucher_under_the_fee_is_refused() {
    let d = domain(5042, Address::repeat_byte(1));
    let v = signed(&d);
    assert!(check_body_voucher(&v, &d, FixedBytes::repeat_byte(7), BODY, fee(&d, 0.6)).unwrap_err().contains("under the fee of 0.6"));
    assert!(check_body_voucher(&v, &d, FixedBytes::repeat_byte(7), BODY, fee(&d, 0.4)).is_ok(), "more than the fee pays it");
}

/// On a deployment whose USDC counts in 6 decimals, a voucher is signed for the fee's units in 6, and a voucher
/// one unit under the fee is refused.
#[test]
fn a_body_voucher_is_in_units_of_the_deployments_usdc() {
    let d = chain::Deployment { usdc_decimals: 6, ..domain(5042, Address::repeat_byte(1)) };
    let v = signed(&d);
    assert_eq!(v.amount, U256::from(500_000u64));
    assert!(check_body_voucher(&v, &d, FixedBytes::repeat_byte(7), BODY, U256::from(500_000u64)).is_ok());
    let e = check_body_voucher(&v, &d, FixedBytes::repeat_byte(7), BODY, U256::from(500_001u64)).unwrap_err();
    assert!(e.contains("pays 0.5 USDC, under the fee of 0.500001"), "{e}");
}

/// Changing what a voucher says after it was signed (to point it at another body, or raise or lower it) breaks
/// its signature, so it can't be made to pay for something else either.
#[test]
fn a_body_voucher_whose_terms_were_changed_is_refused() {
    let d = domain(5042, Address::repeat_byte(1));
    let changes: Vec<Box<dyn Fn(&mut BodyVoucher)>> = vec![
        Box::new(|v| v.entry_id = FixedBytes::repeat_byte(8)),
        Box::new(|v| v.content_id = format!("sha256:{}", "22".repeat(32))),
        Box::new(|v| v.amount = chain::usdc_fee_units(5.0, 18)),
        Box::new(|v| v.epoch = 4),
        Box::new(|v| v.payer = Address::repeat_byte(9)),
    ];
    for change in changes {
        let mut v = signed(&d);
        change(&mut v);
        let (entry, body, fee) = (v.entry_id, v.content_id.clone(), fee(&d, 0.1));
        assert!(check_body_voucher(&v, &d, entry, &body, fee).unwrap_err().contains("isn't signed"));
    }
}

#[test]
fn a_body_voucher_signed_for_another_chain_or_settlement_is_refused() {
    let v = signed(&domain(5042002, Address::repeat_byte(1)));
    assert!(check_body_voucher(&v, &domain(5042, Address::repeat_byte(1)), v.entry_id, BODY, U256::ZERO).is_err(), "another chain");
    let v = signed(&domain(5042, Address::repeat_byte(1)));
    assert!(check_body_voucher(&v, &domain(5042, Address::repeat_byte(2)), v.entry_id, BODY, U256::ZERO).is_err(), "another deployment");
}

#[test]
fn a_body_voucher_pays_for_one_body() {
    let d = domain(5042, Address::repeat_byte(1));
    let v = signed(&d);
    let _home = crate::store::scratch_home("spent-once");
    spend(&v, 3, U256::MAX).unwrap();
    assert!(spend(&v, 3, U256::MAX).unwrap_err().contains("already paid"), "replayed");
    let fresh = signed(&d);
    assert!(spend(&fresh, 3, U256::MAX).is_ok(), "a fresh voucher from the same agent");
}

/// A server releases no body its agent's cap can't pay (R1.22): the bodies it released to one key in an epoch, and
/// this one, stay within what the cap can still pay; another epoch's bodies don't count against it.
#[test]
fn a_server_releases_no_body_past_the_keys_cap() {
    let d = domain(5042, Address::repeat_byte(1));
    let n = std::cell::Cell::new(0u8);
    let at = |amount: u64, epoch: u64| {
        n.set(n.get() + 1);
        BodyVoucher { amount: U256::from(amount), epoch, nonce: FixedBytes::repeat_byte(n.get()), ..signed(&d) }
    };
    let first = at(6, 40);
    let agent = first.agent;
    let mine = |v: BodyVoucher| BodyVoucher { agent, ..v };
    let _home = crate::store::scratch_home("spent-cap");
    spend(&first, 40, U256::from(10)).unwrap();
    assert!(spend(&mine(at(5, 40)), 40, U256::from(10)).unwrap_err().contains("past its cap"), "6 + 5 over a room of 10");
    assert!(spend(&mine(at(4, 40)), 40, U256::from(10)).is_ok(), "6 + 4 fits");
    assert!(spend(&mine(at(5, 41)), 41, U256::from(10)).is_ok(), "another epoch starts again");
    assert!(spend(&mine(at(1, 40)), 41, U256::ZERO).unwrap_err().contains("past its cap"), "a cap already claimed in full pays nothing more");
}

/// A voucher pays for one body, and that doesn't end with the process that released it: its epoch is still accepted
/// after a restart, and what it bought still counts against its key's cap. `spend` holds nothing in memory.
#[test]
fn a_voucher_spent_before_a_restart_buys_nothing_after_it() {
    let _home = crate::store::scratch_home("spent-restart");
    let d = domain(5042, Address::repeat_byte(1));
    let mut v = signed(&d);
    v.agent = Address::repeat_byte(0x71);
    v.epoch = 90;
    v.amount = U256::from(6);
    spend(&v, 90, U256::from(10)).unwrap();
    assert!(spend(&v, 90, U256::from(10)).unwrap_err().contains("already paid"), "the same voucher again");
    let fresh = BodyVoucher { nonce: FixedBytes::repeat_byte(0x72), ..v.clone() };
    assert!(spend(&fresh, 90, U256::from(10)).unwrap_err().contains("past its cap"), "6 released before the restart, 6 more over a room of 10");
}

/// A refusal past its epochs is dropped at the next one kept, so the file doesn't grow for as long as the node runs.
#[test]
fn a_refusal_past_its_epochs_is_dropped_when_the_next_is_kept() {
    let _home = crate::store::scratch_home("refused-pruned");
    let (old, new) = (Address::repeat_byte(0x81), Address::repeat_byte(0x82));
    refuse(old, "its counts contradict", 10);
    refuse(new, "its counts contradict", 10 + REFUSED_FOR);
    let all: std::collections::BTreeMap<String, Refused> = store::read_json(&refused_path(), &unbrowse_files::REFUSED_PAYERS);
    assert_eq!(all.keys().cloned().collect::<Vec<_>>(), [format!("{new:#x}")]);
}

#[test]
fn a_line_is_kept_only_for_a_body_this_node_served() {
    let d = domain(5042, Address::repeat_byte(1));
    let v = signed(&d);
    let (me, other) = (Address::repeat_byte(0x0a), Address::repeat_byte(0x0b));
    assert!(!take_served(me, v.payer, v.agent, v.entry_id), "nothing served yet");
    served(me, &v, 3);
    assert!(!take_served(me, v.payer, v.agent, FixedBytes::repeat_byte(9)), "another entry");
    assert!(!take_served(me, Address::repeat_byte(5), v.agent, v.entry_id), "another payer");
    assert!(!take_served(other, v.payer, v.agent, v.entry_id), "another node served it");
    assert!(take_served(me, v.payer, v.agent, v.entry_id));
    assert!(!take_served(me, v.payer, v.agent, v.entry_id), "one line per served body");
}

/// A server catches a payer whose signed failure counts contradict the lines it holds (R4.21, spec §76.2 item 5):
/// fewer lines than the highest it holds, or fewer failures than it holds failed. Honest counts pass.
#[test]
fn signed_counts_that_contradict_the_servers_lines_are_caught() {
    let line = |index: u64, passed: bool, lines: u64, passed_lines: u64| chain::PaidLine {
        payer: Address::repeat_byte(1),
        agent: Address::repeat_byte(2),
        epoch: 9,
        cumulative: U256::ZERO,
        lines,
        passed_lines,
        receipts_root: FixedBytes::ZERO,
        signature: Default::default(),
        index: U256::from(index),
        entry_id: FixedBytes::ZERO,
        amount: U256::ZERO,
        passed,
        holders: vec![],
        bounty: U256::ZERO,
        proof: vec![],
    };
    let held = vec![line(0, false, 1, 0), line(1, false, 2, 0)];
    assert_eq!(contradicts(&line(2, true, 3, 1), &held), None, "three lines, two failed: honest");
    assert!(contradicts(&line(2, true, 3, 3), &held).unwrap().contains("2 failed lines"), "it says none failed");
    assert!(contradicts(&line(2, true, 2, 1), &held).unwrap().contains("counts 2 lines"), "it counts too few lines");
    let mut other = line(0, true, 1, 1);
    other.agent = Address::repeat_byte(3);
    assert_eq!(contradicts(&other, &held), None, "another stream's lines say nothing");
    assert!(contradicts(&line(0, false, 1, 1), &[]).is_some(), "its own failed line, counted passed");
}

#[test]
fn a_voucher_outside_its_claim_window_is_never_kept() {
    assert!(claimable(5, 5) && claimable(5, 6));
    assert!(!claimable(5, 7), "too old");
    assert!(!claimable(9, 5), "not yet");
    assert!(!claimable(u64::MAX, 5));
}

#[test]
fn an_endpoint_proof_holds_for_its_port_and_challenge_only() {
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let owner = chain::owner_signer(&keys).unwrap();
    let c = FixedBytes::repeat_byte(3);
    let sig = |port, c| format!("0x{}", hex::encode(owner.sign_hash_sync(&endpoint_digest(port, &c)).unwrap().as_bytes()));
    assert_eq!(recover_signer(&endpoint_digest(7788, &c), &sig(7788, c)).unwrap(), owner.address());
    assert_ne!(recover_signer(&endpoint_digest(7789, &c), &sig(7788, c)).unwrap(), owner.address(), "another port");
    assert_ne!(recover_signer(&endpoint_digest(7788, &FixedBytes::repeat_byte(4)), &sig(7788, c)).unwrap(), owner.address(), "an old challenge");
}

#[test]
fn two_vouchers_signed_at_once_differ() {
    assert_ne!(fresh_nonce(), fresh_nonce());
}
