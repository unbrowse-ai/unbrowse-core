//! Royalty units (spec §96, R2.18a): an entry's credit as a stream its lister can sell.
//!
//! Once an entry's credit is final (`Listings.creditFinal`, 7 epochs after a listing shown opened its window), the
//! first claimed line on it mints 1,000,000 units of it (an ERC-20, `RoyaltyUnits`), staked in `Royalties` for the
//! credited contributor. From then on the entry share of each line it serves is owed to its staked units, and no
//! longer arrives with the line's claim: each holder claims it from `Royalties`, which has Settlement pay it, withheld
//! and vested like any claim. Units unstaked earn nothing; they move like any token, and whoever stakes them earns.
//!
//! The node shows and takes units as whole units (18 decimals, like UNB), claims what its staked units earned in the
//! claim loop once it is worth its gas (`claim_royalties`), and finds the entries it holds units of from `Royalties`'
//! `Staked` logs naming its wallet. All of it is the contract's: nothing here is a rule a peer must agree to.

use super::*;

sol!(
    /// Each entry's royalty units and the running sums they earn by (made by Settlement's constructor, at `royalties()`).
    #[sol(rpc)]
    Royalties,
    "contracts/Royalties.json"
);
sol!(
    /// One entry's units: a plain fixed-supply ERC-20, cloned by `Royalties` (its `implementation()`).
    #[sol(rpc)]
    RoyaltyUnits,
    "contracts/RoyaltyUnits.json"
);
sol! {
    /// Whether an entry's credit can no longer move (`Listings.creditFinal`).
    #[sol(rpc)]
    interface CreditFinal {
        function creditFinal(bytes32 entryId) external view returns (bool);
    }
}

/// The decimals royalty units count in (`RoyaltyUnits.decimals`).
pub const ROYALTY_DECIMALS: u8 = 18;

/// `x` whole royalty units, in their smallest units, rounded down: never more than the owner said.
pub fn royalty_units(x: f64) -> U256 {
    amounts::units(x, ROYALTY_DECIMALS, Round::Down)
}

/// Royalty units in their smallest units, as whole units.
pub fn royalty_f(x: U256) -> f64 {
    amounts::whole(x, ROYALTY_DECIMALS)
}

/// About the gas one royalty claim takes: `Royalties.claim` settling the holder's running sum, then Settlement paying
/// it as a claim of one earner (half withheld, swapped and staked on the entry's route, half vested). Measured on local
/// Anvil in `royalty_units_take_the_entry_share_once_the_credit_is_final`, which fails if a claim takes more or the model
/// drifts far above it: 241,066 gas for a holder that already joined (6 November 2026, with spec §93). A holder's very first claim
/// joins it and writes its storage fresh, and costs more, once; the model leaves that out, and the write's own estimate
/// is checked as it is sent.
pub const ROYALTY_CLAIM_GAS: u64 = 260_000;

/// Whether what a wallet's staked units on one entry `earned` (whole USDC) is claimed now, at a gas price of `price`
/// (wei of the chain's native coin, which on Arc is USDC): any of it when the owner asks (`ClaimWhen::Now`), and in
/// the claim loop once the claim's gas is at most `share` of it. Nothing earned is never claimed. Earnings owed to
/// units never lapse, so there is no window to beat.
pub fn royalty_claim_due(earned: f64, price: u128, when: ClaimWhen) -> bool {
    if earned <= 0.0 {
        return false;
    }
    match when {
        ClaimWhen::Now => true,
        ClaimWhen::Worth(share) => gas_f(U256::from(price) * U256::from(ROYALTY_CLAIM_GAS)) <= share * earned,
    }
}

/// This deployment's `Royalties` (`LeanSettlement.royalties()`): fixed when Settlement was made, so read once a run.
pub(crate) async fn royalties_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    if let Some(a) = fixed(d.settlement, "royalties") {
        return Ok(a);
    }
    let a = LeanSettlement::new(d.settlement, p).royalties().call().await.map_err(|e| e.to_string())?;
    keep_fixed(d.settlement, "royalties", a);
    Ok(a)
}

/// Where a wallet stands on one entry's royalty units: the units' token (`None` until the credit is final and a line
/// has minted them), whether the credit is final, the wallet's staked and unstaked units, every unit staked, and the
/// USDC its staked units earned and haven't claimed, in the deployment's USDC.
#[derive(Clone, Debug, Default, Serialize)]
pub struct RoyaltyStatus {
    pub entry: String,
    pub units: Option<String>,
    pub credit_final: bool,
    pub staked: f64,
    pub unstaked: f64,
    pub total_staked: f64,
    pub earned: f64,
}

pub async fn royalty_status(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>) -> Result<RoyaltyStatus, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let r = Royalties::new(royalties_of(&p, &d).await?, &p);
    let units = r.unitsOf(entry).call().await.map_err(|e| e.to_string())?;
    let credit_final = CreditFinal::new(listings_of(&p, &d).await?, &p).creditFinal(entry).call().await.map_err(|e| e.to_string())?;
    let unstaked = if units == Address::ZERO {
        U256::ZERO
    } else {
        RoyaltyUnits::new(units, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?
    };
    Ok(RoyaltyStatus {
        entry: format!("{entry:#x}"),
        units: (units != Address::ZERO).then(|| format!("{units:#x}")),
        credit_final,
        staked: royalty_f(r.stakedOf(entry, me).call().await.map_err(|e| e.to_string())?),
        unstaked: royalty_f(unstaked),
        total_staked: royalty_f(r.totalStaked(entry).call().await.map_err(|e| e.to_string())?),
        earned: d.usdc_f(r.earned(entry, me).call().await.map_err(|e| e.to_string())?),
    })
}

/// The units' token of `entry`, or why there is none yet.
async fn units_of(p: &impl Provider, r: Address, entry: FixedBytes<32>) -> Result<Address, String> {
    let u = Royalties::new(r, p).unitsOf(entry).call().await.map_err(|e| e.to_string())?;
    if u == Address::ZERO {
        return Err(format!(
            "entry {entry:#x} has no royalty units yet: they are minted by its first claimed line once its credit is final, 7 epochs after a paying claim opened its window"
        ));
    }
    Ok(u)
}

/// A positive number of whole units, in their smallest units.
fn some_units(units: f64) -> Result<U256, String> {
    let n = royalty_units(units);
    if n.is_zero() {
        return Err(format!("units: {units} isn't a number of royalty units above zero"));
    }
    Ok(n)
}

/// Claims what this wallet's staked units on `entry` earned: Settlement pays it as a claim, half withheld and staked
/// on the entry's route and half vested (spec §96 item 4). Refused, with nothing sent, when nothing is owed.
pub async fn royalty_claim(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let at = royalties_of(&p, &d).await?;
    let earned = Royalties::new(at, &p).earned(entry, me).call().await.map_err(|e| e.to_string())?;
    if earned.is_zero() {
        return Err(format!("this wallet's royalty units on entry {entry:#x} have earned nothing to claim"));
    }
    send_claim(&p, at, &d, entry, earned).await
}

async fn send_claim(
    p: &(impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone),
    at: Address,
    d: &Deployment,
    entry: FixedBytes<32>,
    earned: U256,
) -> Result<String, String> {
    let tx = send!(Royalties::new(at, p).claim(entry), "claiming royalties");
    log(
        &format!("Claimed {} USDC of royalties on entry {entry:#x}", d.usdc_f(earned)),
        "claim",
        None,
        &tx,
        Some("What your staked royalty units earned, paid as a claim: half staked on the entry's route, half vesting".into()),
    );
    Ok(tx)
}

/// Stakes `units` of `entry`'s royalty units from the wallet, so they earn from the next line on: approves `Royalties`
/// to take them first when it can't already.
pub async fn royalty_stake(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>, units: f64) -> Result<String, String> {
    let n = some_units(units)?;
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let at = royalties_of(&p, &d).await?;
    let u = units_of(&p, at, entry).await?;
    let held = RoyaltyUnits::new(u, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    if held < n {
        return Err(format!("this wallet holds {} unstaked royalty units of entry {entry:#x}, fewer than {units}", royalty_f(held)));
    }
    approve(&p, at, u, me, n).await?;
    let tx = send!(Royalties::new(at, &p).stake(entry, n), "staking royalty units");
    log(&format!("Staked {units} royalty units of entry {entry:#x}"), "bond", None, &tx, Some("They earn the entry's share of each line from the next one on".into()));
    Ok(tx)
}

/// Unstakes `units` of `entry`'s royalty units to the wallet, where they earn nothing until staked again; what they
/// earned stays to claim.
pub async fn royalty_unstake(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>, units: f64) -> Result<String, String> {
    let n = some_units(units)?;
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let r = Royalties::new(royalties_of(&p, &d).await?, &p);
    let staked = r.stakedOf(entry, me).call().await.map_err(|e| e.to_string())?;
    if staked < n {
        return Err(format!("this wallet stakes {} royalty units of entry {entry:#x}, fewer than {units}", royalty_f(staked)));
    }
    let tx = send!(r.unstake(entry, n), "unstaking royalty units");
    log(&format!("Unstaked {units} royalty units of entry {entry:#x}"), "bond", None, &tx, Some("Unstaked units earn nothing until they are staked again; what they earned stays to claim".into()));
    Ok(tx)
}

/// Sends `units` of `entry`'s unstaked royalty units to `to`: a plain ERC-20 transfer. Staked units move only once
/// unstaked.
pub async fn royalty_send(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>, to: Address, units: f64) -> Result<String, String> {
    let n = some_units(units)?;
    if to == Address::ZERO {
        return Err("to: royalty units can't be sent to the zero address".into());
    }
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let u = units_of(&p, royalties_of(&p, &d).await?, entry).await?;
    let t = RoyaltyUnits::new(u, &p);
    let held = t.balanceOf(me).call().await.map_err(|e| e.to_string())?;
    if held < n {
        return Err(format!("this wallet holds {} unstaked royalty units of entry {entry:#x}, fewer than {units}: unstake them first", royalty_f(held)));
    }
    let tx = send!(t.transfer(to, n), "sending royalty units");
    log(&format!("Sent {units} royalty units of entry {entry:#x} to {to:#x}"), "bond", None, &tx, None);
    Ok(tx)
}

/// The entries a wallet ever staked royalty units of, read from `Royalties`' `Staked` logs naming it (a mint's for the
/// credited contributor among them), up to the block every node agrees on: kept for the run with the block it was read
/// to, so each pass reads only the blocks since.
#[derive(Clone, Default)]
struct RoyaltyScan {
    royalties: Address,
    holder: Address,
    to: u64,
    entries: Vec<FixedBytes<32>>,
}

static ROYALTY_SCAN: std::sync::Mutex<Option<RoyaltyScan>> = std::sync::Mutex::new(None);

/// Adds each entry `found` names to `entries`, once each, in the order first seen.
fn add_entries(entries: &mut Vec<FixedBytes<32>>, found: impl IntoIterator<Item = FixedBytes<32>>) {
    for e in found {
        if !entries.contains(&e) {
            entries.push(e);
        }
    }
}

/// The entries `holder` ever staked royalty units of, from block `from` on (`RoyaltyScan`). Units it has since
/// unstaked may still have earned, so an entry stays on the list.
pub(crate) async fn royalty_entries(p: &impl Provider, royalties: Address, from: u64, holder: Address) -> Result<Vec<FixedBytes<32>>, String> {
    use alloy::sol_types::SolEvent;
    let kept = ROYALTY_SCAN.locked().clone().filter(|s| s.royalties == royalties && s.holder == holder);
    let mut scan = kept.unwrap_or(RoyaltyScan { royalties, holder, to: from.saturating_sub(1), entries: Vec::new() });
    let to = super::reputation::agreed_block(p).await?;
    if to > scan.to {
        let f = alloy::rpc::types::Filter::new().address(royalties).event_signature(Royalties::Staked::SIGNATURE_HASH).topic2(holder.into_word());
        let found = logs(p, f, scan.to + 1, Some(to)).await?;
        add_entries(&mut scan.entries, found.iter().filter_map(|l| Royalties::Staked::decode_log(&l.inner).ok().map(|ev| ev.entryId)));
        scan.to = to;
    }
    *ROYALTY_SCAN.locked() = Some(scan.clone());
    Ok(scan.entries)
}

/// Claims, for each entry this wallet ever staked royalty units of, what they earned, once it is worth its gas under
/// `when` (`royalty_claim_due`): the entry share of a line no longer arrives with the line's claim once its units exist,
/// so the claim loop collects it. The last transaction, or `None` when nothing was due.
pub async fn claim_royalties(chain: &Chain, keys: &(dyn KeyStore + Sync), when: ClaimWhen) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let read = ProviderBuilder::new().connect_http(url());
    let at = royalties_of(&read, &d).await?;
    let entries = royalty_entries(&read, at, d.block, me).await?;
    if entries.is_empty() {
        return Ok(None);
    }
    let price = match when {
        ClaimWhen::Now => 0,
        ClaimWhen::Worth(_) => crate::chain::gas_price(&read).await?,
    };
    let r = Royalties::new(at, &read);
    let mut due = Vec::new();
    for e in entries {
        let earned = r.earned(e, me).call().await.map_err(|e| e.to_string())?;
        if royalty_claim_due(d.usdc_f(earned), price, when) {
            due.push((e, earned));
        }
    }
    if due.is_empty() {
        return Ok(None);
    }
    let p = as_signer(owner_signer(keys)?).await?;
    let mut last = None;
    for (e, earned) in due {
        last = Some(send_claim(&p, at, &d, e, earned).await?);
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Units are whole numbers of an 18-decimal token, read back as they were written.
    #[test]
    fn royalty_units_count_in_18_decimals() {
        assert_eq!(royalty_units(1_000_000.0), U256::from(10u64).pow(U256::from(24u64)));
        assert_eq!(royalty_units(0.5), U256::from(5u64) * U256::from(10u64).pow(U256::from(17u64)));
        assert_eq!(royalty_f(royalty_units(250_000.25)), 250_000.25);
        assert!(royalty_units(0.0).is_zero() && royalty_units(-1.0).is_zero() && royalty_units(f64::NAN).is_zero());
        assert!(some_units(0.0).is_err() && some_units(-3.0).is_err());
        assert_eq!(some_units(2.0).unwrap(), royalty_units(2.0));
    }

    /// The owner's claim takes anything owed; the loop's waits until the claim's gas is at most its share of it; and
    /// nothing owed is never claimed.
    #[test]
    fn royalties_are_claimed_once_worth_their_gas() {
        assert!(!royalty_claim_due(0.0, 0, ClaimWhen::Now), "nothing owed");
        assert!(royalty_claim_due(1e-12, 0, ClaimWhen::Now), "the owner asked");
        // At 50 gwei a claim costs 260,000 × 50e9 wei = 0.013 of the native coin.
        let price = 50_000_000_000u128;
        let gas = gas_f(U256::from(price) * U256::from(ROYALTY_CLAIM_GAS));
        assert!((gas - 0.013).abs() < 1e-12, "{gas}");
        assert!(!royalty_claim_due(0.1, price, ClaimWhen::Worth(0.10)), "0.013 of gas is more than 10% of 0.1");
        assert!(royalty_claim_due(0.13, price, ClaimWhen::Worth(0.10)), "exactly 10%");
        assert!(royalty_claim_due(5.0, price, ClaimWhen::Worth(0.10)));
        assert!(!royalty_claim_due(0.0, price, ClaimWhen::Worth(1.0)), "nothing owed, however cheap");
    }

    /// The entries a scan finds are kept once each, in the order first seen.
    #[test]
    fn a_scan_keeps_each_entry_once() {
        let (a, b) = (FixedBytes::repeat_byte(1), FixedBytes::repeat_byte(2));
        let mut entries = vec![a];
        add_entries(&mut entries, [b, a, b]);
        assert_eq!(entries, [a, b]);
    }
}
