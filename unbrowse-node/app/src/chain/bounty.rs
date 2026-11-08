//! Bounties (spec §80; `Bounties.sol`): UNB pledged on a site, each pledge released by its pledger's own paid use of a
//! route there. A pledge names its site and the payer wallet whose use releases it: when that wallet's paid, passed call
//! to an entry whose listing names the site is claimed, the pledge goes to that entry's contributor, 40% as its stake on
//! the route and half staked on it in the pledger's name. Builders do nothing beyond listing. A pledge can be withdrawn
//! only while no entry for its site is live. Every write is signed by the owner's root key, as a stake on a route is.
//!
//! The bounties are the ones the deployment's Settlement names (`LeanSettlement.bounties()`): every deployment since
//! 4 November 2026 has them; one made before names zero, and then the network has none.

use super::*;
use std::collections::BTreeSet;

/// The artifact's bindings, kept apart: it names Settlement's `Line` as a library of its own, which would hide the
/// node's `LeanSettlement` here.
mod abi {
    use alloy::sol;
    sol!(
        /// the bounties: pledges on sites and their withdrawals (spec §80).
        #[sol(rpc)]
        #[allow(clippy::too_many_arguments)]
        Bounties,
        "contracts/Bounties.json"
    );
}
pub use abi::Bounties;

/// `amount` whole UNB as a pledge, in units: any amount above nothing, refused before anything is signed as `pledge`
/// would refuse it (`BadAmount`).
pub fn pledge_units(amount: f64) -> Result<U256, String> {
    if !amount.is_finite() || amount <= 0.0 {
        return Err(format!("a pledge is an amount of UNB above nothing; {amount} isn't one"));
    }
    let units = unb_units(amount);
    if units.is_zero() {
        return Err(format!("{amount} UNB is less than the smallest unit of UNB"));
    }
    Ok(units)
}

/// A pledge as the owner reads it: one pledger's UNB on one site, released by one payer wallet's use.
#[derive(Clone, Debug, Serialize)]
pub struct PledgeView {
    /// The site as it was pledged on; empty when the pledge's log can't be read.
    pub site: String,
    pub site_id: String,
    /// The wallet whose paid, passed use of a route for the site releases it.
    pub payer: String,
    /// Whose it is: its rest is staked in this wallet's name on release.
    pub pledger: String,
    pub mine: bool,
    /// UNB escrowed and waiting for the payer's use.
    pub open: f64,
    /// Whether it can be withdrawn now: it is open and no entry for its site is live.
    pub withdrawable: bool,
}

/// One site's bounty: its pledges, and how many entries for it are live.
#[derive(Clone, Debug, Serialize)]
pub struct SiteBounty {
    pub site: String,
    pub site_id: String,
    /// UNB pledged and open on it.
    pub open: f64,
    /// Entries naming the site that are live now: while any is, its pledges can't be withdrawn.
    pub live_entries: u64,
    pub pledges: Vec<PledgeView>,
}

/// What a bounty write did: the site, what was done, its transactions and what comes next.
#[derive(Clone, Debug, Serialize)]
pub struct BountyDone {
    pub site: String,
    pub did: String,
    pub txs: Vec<String>,
    pub note: String,
}

/// The bounties the deployment's Settlement names.
pub async fn bounties_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    bounties_named(p, d).await?.ok_or_else(|| "this network has no bounties: its Settlement was deployed naming none, before bounties shipped in every deployment (spec §80, R8.11)".into())
}

/// The same, none when Settlement names none: the network has no bounties, which is no error.
pub async fn bounties_named(p: &impl Provider, d: &Deployment) -> Result<Option<Address>, String> {
    let b = LeanSettlement::new(d.settlement, p).bounties().call().await.map_err(|e| e.to_string())?;
    Ok((b != Address::ZERO).then_some(b))
}

/// Pledges `amount` UNB, any amount, on `site` from the owner's wallet, released by the owner's own use: no fee, no
/// deadline (R8.1 to R8.3).
pub async fn bounty_pledge(chain: &Chain, keys: &(dyn KeyStore + Sync), site: &str, amount: f64) -> Result<BountyDone, String> {
    let units = pledge_units(amount)?;
    let site = site.trim();
    if site.is_empty() {
        return Err("site: name the site the route should call, such as facebook.com".into());
    }
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    // The owner asking again after a pledge that timed out would pledge the amount twice. A pledge that is out is
    // waited for, and one that landed is the answer to the same ask.
    let key = format!("bounty {:#x} {amount}", domain_hash(site));
    let receipt = match crate::inflight::settle(&p, &key).await? {
        crate::inflight::Settled::Waiting(s) => return Err(format!("this pledge ({:#x}) isn't mined yet, so nothing more was sent: the node looks at it again each pass", s.tx)),
        crate::inflight::Settled::Landed(_, receipt) => receipt,
        crate::inflight::Settled::Clear => {
            approve(&p, b, d.unb, me, units).await?;
            crate::rpc::once!(Bounties::new(b, &p).pledge(site.to_string(), units, me, Bytes::new()), &key, amount, None, "pledging on the site")
        }
    };
    if !receipt.status() {
        return Err("the pledge was reverted (is the site a domain name?)".into());
    }
    let tx = tx_hash(&receipt);
    log("Pledged a bounty", "stake", Some(-amount), &tx, Some(format!("Released by your own paid call to a route for {site}")));
    crate::inflight::done(&key)?;
    Ok(BountyDone {
        site: site.into(),
        did: "pledged".into(),
        txs: vec![tx],
        note: format!("{amount} UNB on {site}. Your own first paid call to a route for it releases it: 40% to the route's builder as its stake there, 10% to the burn and the platform, and half staked on the route in your name. You can withdraw it while no route for {site} is listed."),
    })
}

/// Withdraws the owner's open pledge on `site`, at once, while no entry for the site is live.
pub async fn bounty_withdraw(chain: &Chain, keys: &(dyn KeyStore + Sync), site: &str) -> Result<BountyDone, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let id = domain_hash(site.trim());
    let x = bt.pledgeOf(id, me).call().await.map_err(|e| e.to_string())?;
    if x.pledger != me || x.open.is_zero() {
        return Err(format!("you have no open pledge on {site}"));
    }
    let live: U256 = LeanSettlement::new(d.settlement, &p).liveOn(id).call().await.map_err(|e| e.to_string())?;
    if !live.is_zero() {
        return Err(format!("a route for {site} is listed ({live} live), so your pledge stays until your own paid call to it releases it"));
    }
    let tx = send!(bt.withdraw(id, me), "withdrawing the pledge");
    log("Withdrew a bounty", "stake", Some(unb_f(x.open)), &tx, None);
    Ok(BountyDone { site: site.into(), did: "withdrawn".into(), txs: vec![tx], note: format!("{} UNB back in the wallet", unb_f(x.open)) })
}

/// Every pledge record the bounties' `Pledged` logs show, as (site, payer, the site's name as pledged), in the order
/// each was first pledged.
async fn pledged(p: &impl Provider, b: Address, from: u64) -> Result<Vec<(FixedBytes<32>, Address, String)>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Pledged::SIGNATURE_HASH);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        let Ok(ev) = Bounties::Pledged::decode_log(&l.inner) else { continue };
        if seen.insert((ev.site, ev.payer)) {
            out.push((ev.site, ev.payer, ev.name.clone()));
        }
    }
    Ok(out)
}

async fn view(p: &impl Provider, d: &Deployment, b: Address, (site, payer, name): (FixedBytes<32>, Address, String), me: Address) -> Result<PledgeView, String> {
    let e = |e: alloy::contract::Error| e.to_string();
    let x = Bounties::new(b, p).pledgeOf(site, payer).call().await.map_err(e)?;
    let open = !x.open.is_zero();
    let live: U256 = if open { LeanSettlement::new(d.settlement, p).liveOn(site).call().await.map_err(e)? } else { U256::ZERO };
    Ok(PledgeView {
        site: name,
        site_id: format!("{site:#x}"),
        payer: payer.to_checksum(None),
        pledger: x.pledger.to_checksum(None),
        mine: x.pledger == me,
        open: unb_f(x.open),
        withdrawable: open && live.is_zero(),
    })
}

/// Every pledge on this network, newest first; `mine` keeps the owner's own.
pub async fn bounty_list(chain: &Chain, keys: &(dyn KeyStore + Sync), mine: bool) -> Result<Vec<PledgeView>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&p, &d).await?;
    let mut out = Vec::new();
    for x in pledged(&p, b, d.block).await?.into_iter().rev() {
        let v = view(&p, &d, b, x, me).await?;
        if !mine || v.mine {
            out.push(v);
        }
    }
    Ok(out)
}

/// One site's bounty: its pledges and how many entries for it are live.
pub async fn bounty_show(chain: &Chain, keys: &(dyn KeyStore + Sync), site: &str) -> Result<SiteBounty, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let e = |e: alloy::contract::Error| e.to_string();
    let site = site.trim();
    let id = domain_hash(site);
    let mut pledges = Vec::new();
    for x in pledged(&p, b, d.block).await?.into_iter().filter(|(s, ..)| *s == id).rev() {
        pledges.push(view(&p, &d, b, x, me).await?);
    }
    let live: U256 = LeanSettlement::new(d.settlement, &p).liveOn(id).call().await.map_err(e)?;
    Ok(SiteBounty {
        site: site.into(),
        site_id: format!("{id:#x}"),
        open: unb_f(bt.openOn(id).call().await.map_err(e)?),
        live_entries: live.saturating_to(),
        pledges,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pledge is any amount above nothing: zero, a negative amount or no number at all is refused before it is
    /// signed, saying so.
    #[test]
    fn a_pledge_is_any_amount_above_nothing() {
        assert_eq!(pledge_units(1_000.0), Ok(unb_units(1_000.0)));
        assert_eq!(pledge_units(0.013), Ok(unb_units(0.013)));
        assert_eq!(pledge_units(1_500.0), Ok(unb_units(1_500.0)));
        for bad in [0.0, -1_000.0, f64::NAN, f64::INFINITY] {
            let e = pledge_units(bad).unwrap_err();
            assert!(e.contains("above nothing"), "{bad}: {e}");
        }
    }

    /// The node's bindings send what the contract has: each function the node calls is in the artifact's selectors,
    /// and the post, the report, the reopen, the fund and the withdrawal wait are gone.
    #[test]
    fn the_calls_are_the_contracts() {
        use alloy::sol_types::SolCall;
        let artifact: serde_json::Value = serde_json::from_str(include_str!("../../contracts/Bounties.json")).unwrap();
        let ids = artifact["methodIdentifiers"].as_object().unwrap();
        for (sig, sel) in [
            (Bounties::pledgeCall::SIGNATURE, Bounties::pledgeCall::SELECTOR),
            (Bounties::withdrawCall::SIGNATURE, Bounties::withdrawCall::SELECTOR),
            (Bounties::pledgeOfCall::SIGNATURE, Bounties::pledgeOfCall::SELECTOR),
            (Bounties::openOnCall::SIGNATURE, Bounties::openOnCall::SELECTOR),
        ] {
            assert_eq!(ids.get(sig).and_then(|v| v.as_str()), Some(hex::encode(sel).as_str()), "{sig}");
        }
        assert_eq!(Bounties::pledgeCall::SIGNATURE, "pledge(string,uint256,address,bytes)");
        assert_eq!(Bounties::withdrawCall::SIGNATURE, "withdraw(bytes32,address)");
        for gone in ["post", "report", "reportOf", "reopen", "failureOf", "fund", "fundOn", "requestWithdraw", "UNIT", "named", "decline", "burnSilent"] {
            assert!(ids.keys().all(|k| !k.starts_with(&format!("{gone}("))), "{gone} is gone: {ids:?}");
        }
    }

    /// A pledge's calldata carries the site's name, the units of UNB and the owner as its payer, with no link.
    #[test]
    fn a_pledge_sends_the_site_its_units_and_its_payer() {
        use alloy::sol_types::SolCall;
        let me = Address::repeat_byte(7);
        let call = Bounties::pledgeCall { name: "facebook.com".into(), amount: pledge_units(2_000.0).unwrap(), payer: me, sig: Bytes::new() };
        let data = call.abi_encode();
        assert_eq!(&data[..4], Bounties::pledgeCall::SELECTOR.as_slice());
        let back = Bounties::pledgeCall::abi_decode(&data).unwrap();
        assert_eq!((back.name.as_str(), back.amount, back.payer), ("facebook.com", U256::from(2_000u64) * U256::from(10u64).pow(U256::from(18u64)), me));
        assert!(back.sig.is_empty());
    }
}
