//! The fee split, the owner's wallet and earnings, the faucet, deposits and withdrawals.

use super::*;

/// How the contract splits each fee, in percent: `CONTRIB_PCT`, `SITE_PCT`, `PLATFORM_PCT` and `HOLDERS_PCT` in
/// `LeanSettlement.sol` (spec §47.2), and the burn, the rest. The node's one statement of it: what it reads earnings
/// back with, and what the owner's windows show.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Split {
    pub contributor: u8,
    pub site: u8,
    pub platform: u8,
    pub serving: u8,
    pub burn: u8,
}

pub const SPLIT: Split = Split { contributor: 55, site: 30, platform: 5, serving: 5, burn: 5 };

impl Split {
    /// The contributor's share, as a fraction of the fee.
    pub fn contributor_share(self) -> f64 {
        f64::from(self.contributor) / 100.0
    }

    /// As the activity log says it.
    pub fn said(self) -> String {
        format!(
            "{}% contributor (30% of it to the route's stakers while stake counts there), {}% the site escrow, {}% platform, {}% the serving node, {}% burned",
            self.contributor, self.site, self.platform, self.serving, self.burn
        )
    }
}

#[derive(Serialize)]
pub struct WalletView {
    pub address: String,
    pub chain_id: u64,
    pub block: u64,
    pub epoch: u64,
    pub epoch_ends_in: u64,
    pub usdc: String,
    pub unb: String,
    pub settlement: String,
    /// Settlement's USDC in the owner's wallet. Where that USDC is the chain's gas (Arc's own), this is the gas too.
    pub held: f64,
    pub unb_held: f64,
    pub deposit: f64,
    pub pending_withdrawal: f64,
    pub withdraw_epoch: u64,
    /// The wallet's one entry bond (§33.2), all in UNB: what it has posted and withheld, what withholding fills it to
    /// (its base price, R6.8; `bond_target` is that same number, kept for clients that read it), its base (join) price,
    /// how much of it is assigned to routes (R6.24), and any stake on its way out. The network join price is what a new
    /// wallet would pay to join now.
    pub bond_filled: f64,
    pub bond_target: f64,
    pub bond_assigned: f64,
    pub bond_base: f64,
    pub bond_unbonding: f64,
    pub bond_unbond_epoch: u64,
    pub bond_join_epoch: u64,
    /// Whether the wallet has left (R6.14) and not listed since: its whole bond is unbonding and its entries are out of
    /// the live set.
    pub bond_left: bool,
    pub join_price: f64,
    /// UNB delegated to this wallet, counting in its bond (R6.30); its commission in percent, the next and when it
    /// applies; and its mark: the epoch it ends at (in the past once ended) and how many it has had (R6.33).
    pub bond_delegated: f64,
    pub commission: f64,
    pub next_commission: f64,
    pub commission_from: u64,
    pub marked_until: u64,
    pub marks: u64,
    pub earned: Earned,
    /// Earnings still vesting (locked until §33's vesting window passes) and those vested and withdrawable now, in USDC.
    pub vesting: f64,
    pub vested: f64,
    /// The node's detail fee, for every route it lists, and how it moves.
    pub fee: f64,
    pub pricing: store::Pricing,
    /// How each fee is split (`SPLIT`).
    pub split: Split,
}

#[derive(Default, Serialize)]
pub struct Earned {
    /// Paid to this identity by claims, by role, all time: as the entry that served (the contributor share less what
    /// the route's pool took), as the node that served, and from route pools its stake earned and it collected.
    pub entries: f64,
    /// The serving share of the lines that named this node as their server.
    pub holding: f64,
    pub pool: f64,
    /// Lines claimed for this identity's entries, all time.
    pub lines: u64,
    pub by_day: Vec<(u64, f64)>,
}

pub async fn wallet(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<WalletView, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let epoch: u64 = s.epoch().call().await.map_err(|e| e.to_string())?;
    let now = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?.map(|b| b.header.timestamp).unwrap_or(0);
    let acct = s.account(me).call().await.map_err(|e| e.to_string())?;
    let bond = s.bondOf(me).call().await.map_err(|e| e.to_string())?;
    let join_price = s.joinPriceNow().call().await.map_err(|e| e.to_string())?;
    let held = USDC::new(d.usdc, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let unb_held = UNB::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let vesting = s.vestingOf(me).call().await.map_err(|e| e.to_string())?;
    let vested = s.vestedOf(me).call().await.map_err(|e| e.to_string())?;
    let block = p.get_block_number().await.map_err(|e| e.to_string())?;
    let st = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let vault = st.vaultOf(me).call().await.map_err(|e| e.to_string())?;
    let mark = st.markOf(me).call().await.map_err(|e| e.to_string())?;
    Ok(WalletView {
        address: format!("{me:#x}"),
        chain_id: d.chain_id,
        block,
        epoch,
        epoch_ends_in: (epoch + 1) * EPOCH - now.min((epoch + 1) * EPOCH),
        usdc: format!("{:#x}", d.usdc),
        unb: format!("{:#x}", d.unb),
        settlement: format!("{:#x}", d.settlement),
        held: d.usdc_f(held),
        unb_held: unb_f(unb_held),
        deposit: d.usdc_f(acct.balance),
        pending_withdrawal: d.usdc_f(acct.pending),
        withdraw_epoch: acct.availableAt,
        bond_filled: unb_f(bond.filled),
        bond_target: unb_f(bond.base),
        bond_assigned: unb_f(bond.assigned),
        bond_base: unb_f(bond.base),
        bond_unbonding: unb_f(bond.unbonding),
        bond_unbond_epoch: bond.unbondAt,
        bond_join_epoch: bond.joinedEpoch,
        bond_left: bond.left,
        join_price: unb_f(join_price),
        bond_delegated: unb_f(vault.unb),
        commission: vault.kappa.saturating_to::<u64>() as f64 / 100.0,
        next_commission: vault.nextKappa.saturating_to::<u64>() as f64 / 100.0,
        commission_from: vault.kappaAt,
        marked_until: mark.until,
        marks: mark.count as u64,
        earned: earned(&p, &d, me).await.unwrap_or_default(),
        vesting: d.usdc_f(vesting),
        vested: d.usdc_f(vested),
        fee: d.usdc_f(s.feeOf(me).call().await.map_err(|e| e.to_string())?),
        pricing: store::load_pricing(),
        split: SPLIT,
    })
}

/// What the Money screen reads of the node's own wallet (`crate::money`), cheaply: no event logs. All USDC but the
/// security hold, which is UNB.
#[derive(Clone, Debug, Default)]
pub struct MoneyParts {
    /// Settlement's USDC at the node's address.
    pub held: f64,
    /// Its deposit, all of it, and what agents can still draw on (less a withdrawal it asked for).
    pub deposit: f64,
    pub spendable: f64,
    /// Of what is held, what the node keeps for its own network fees: where USDC is the chain's gas, at least a claim
    /// batch's gas or the owner's gas reserve; none where gas is apart (`top_up`).
    pub keep: f64,
    /// Earnings vesting, and vested and ready to cash out.
    pub vesting: f64,
    pub vested: f64,
    /// UNB in the bond.
    pub bond_filled: f64,
}

pub async fn money_parts(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<MoneyParts, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let acct = s.account(me).call().await.map_err(|e| e.to_string())?;
    let held = USDC::new(d.usdc, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let spendable = s.spendable(me).call().await.map_err(|e| e.to_string())?;
    let keep = match chain.network() {
        Some(net) if gas_is_usdc(net, &d) => {
            let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
            store::load_settings().gas_reserve_usdc.max(gas_f(claim_reserve(price)))
        }
        _ => 0.0,
    };
    Ok(MoneyParts {
        held: d.usdc_f(held),
        deposit: d.usdc_f(acct.balance),
        spendable: d.usdc_f(spendable),
        keep,
        vesting: d.usdc_f(s.vestingOf(me).call().await.map_err(|e| e.to_string())?),
        vested: d.usdc_f(s.vestedOf(me).call().await.map_err(|e| e.to_string())?),
        bond_filled: unb_f(s.bondOf(me).call().await.map_err(|e| e.to_string())?.filled),
    })
}

/// What this node's agents signed for and not yet seen claimed, in every voucher epoch still claimable at `epoch`:
/// already spent, though the deposit still shows it until the claim (`unclaimed`).
pub fn signed_unclaimed(epoch: u64) -> f64 {
    unclaimed(&dir().join("receipts"), epoch).unwrap_or(0.0)
}

/// What this identity earned, read back from the chain's events: the contributor's share of each claimed line of its
/// entries (Claimed), less what the line's route pool took (`RouteStakes.Pooled`, the log just before the line's
/// `Claimed`); what it collected from route pools (PoolCollected); and everything claims and collections credited it
/// (Vesting, and BondWithheld while its bond was short), whose rest is the serving share of the lines that named it as
/// their server, whatever it holds on chain.
pub(super) async fn earned(p: &impl Provider, d: &Deployment, me: Address) -> Result<Earned, String> {
    use alloy::sol_types::SolEvent;
    let s = LeanSettlement::new(d.settlement, p);
    let day_of = |n: Option<u64>| async move {
        match n {
            Some(n) => p.get_block_by_number(n.into()).await.ok().flatten().map(|b| b.header.timestamp / EPOCH).unwrap_or(0),
            None => 0,
        }
    };
    let claimed = settlement_logs(p, d, LeanSettlement::Claimed::SIGNATURE_HASH, d.block, None).await?;
    // What each line's route pool took, keyed by the transaction and the index of the line's Claimed log after it.
    let stakes = stakes_of(p, d).await?;
    let pooled_filter = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Pooled::SIGNATURE_HASH);
    let mut pooled: std::collections::HashMap<(Option<FixedBytes<32>>, u64), U256> = Default::default();
    for l in logs(p, pooled_filter, d.block, None).await? {
        let Ok(ev) = RouteStakes::Pooled::decode_log(&l.inner) else { continue };
        if let Some(i) = l.log_index {
            pooled.insert((l.transaction_hash, i + 1), ev.amount);
        }
    }
    let mut out = Earned::default();
    for l in claimed {
        let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) else { continue };
        if s.entry(ev.entryId).call().await.map_err(|e| e.to_string())?.contributor == me {
            let took = l.log_index.and_then(|i| pooled.get(&(l.transaction_hash, i))).map(|a| d.usdc_f(*a)).unwrap_or(0.0);
            out.entries += d.usdc_f(ev.amount) * SPLIT.contributor_share() - took;
            out.lines += 1;
        }
    }
    let mine = |event: FixedBytes<32>| alloy::rpc::types::Filter::new().address(d.settlement).event_signature(event).topic1(me.into_word());
    for l in logs(p, mine(LeanSettlement::PoolCollected::SIGNATURE_HASH), d.block, None).await? {
        let Ok(ev) = LeanSettlement::PoolCollected::decode_log(&l.inner) else { continue };
        out.pool += d.usdc_f(ev.amount);
    }
    let mut days: std::collections::BTreeMap<u64, f64> = Default::default();
    let mut credited = 0.0;
    for l in logs(p, mine(LeanSettlement::Vesting::SIGNATURE_HASH), d.block, None).await? {
        let Ok(ev) = LeanSettlement::Vesting::decode_log(&l.inner) else { continue };
        credited += d.usdc_f(ev.amount);
        *days.entry(day_of(l.block_number).await).or_default() += d.usdc_f(ev.amount);
    }
    for l in logs(p, mine(LeanSettlement::BondWithheld::SIGNATURE_HASH), d.block, None).await? {
        let Ok(ev) = LeanSettlement::BondWithheld::decode_log(&l.inner) else { continue };
        credited += d.usdc_f(ev.usdcWithheld);
        *days.entry(day_of(l.block_number).await).or_default() += d.usdc_f(ev.usdcWithheld);
    }
    out.holding = (credited - out.entries - out.pool).max(0.0);
    out.by_day = days.into_iter().collect();
    Ok(out)
}

/// Mints test UNB to the owner. On the devnet its own deployer mints; on a live network only UNB's owner can, so the
/// node's owner mints there only if they deployed it.
pub async fn faucet(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    match chain.network() {
        // The devnet's deployer owns both test tokens and mints them.
        None => {
            let p = as_signer(deployer()?).await?;
            let _ = send!(USDC::new(d.usdc, &p).faucet(me, d.usdc_units(amount)), "the USDC faucet");
            let tx = send!(UNB::new(d.unb, &p).faucet(me, unb_units(amount)), "the UNB faucet");
            log("Test USDC and UNB from the devnet faucet", "deposit", Some(amount), &tx, Some("Devnet only: on Arc you fund USDC and buy UNB through the pool".into()));
            Ok(tx)
        }
        // On a live network only a token this node's owner deployed mints: the test UNB, and a test USDC where the
        // network had no USDC of its own. The network's own USDC is funded from its faucet, never minted here.
        Some(net) => {
            let read = ProviderBuilder::new().connect_http(url());
            let owner = UNB::new(d.unb, &read).owner().call().await.map_err(|e| e.to_string())?;
            if owner != me {
                return Err(format!("test UNB on {} is minted only by whoever deployed it there ({owner:#x}); this node's owner didn't", net.name));
            }
            let p = as_signer(owner_signer(keys)?).await?;
            if d.usdc != net.usdc && USDC::new(d.usdc, &read).owner().call().await.ok() == Some(me) {
                let _ = send!(USDC::new(d.usdc, &p).faucet(me, d.usdc_units(amount)), "the USDC faucet");
            }
            let tx = send!(UNB::new(d.unb, &p).faucet(me, unb_units(amount)), "the UNB faucet");
            log(&format!("Test UNB from the {} faucet", net.name), "deposit", Some(amount), &tx, Some("Minted by UNB's owner, who deployed it".into()));
            Ok(tx)
        }
    }
}

/// Approves the Settlement to pull `amount` of `token` from the owner, if it can't already: UNB, for the bond. A USDC
/// deposit needs no approval (`deposit`, EIP-3009). UNB has the ERC-20 allowance ABI USDC's binding names.
pub(crate) async fn approve(p: &(impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet>), settlement: Address, token: Address, me: Address, amount: U256) -> Result<(), String> {
    let t = UNB::new(token, p);
    let allowed = t.allowance(me, settlement).call().await.map_err(|e| e.to_string())?;
    if allowed < amount {
        let _ = send!(t.approve(settlement, U256::MAX), "approving the token");
    }
    Ok(())
}

pub async fn deposit(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    // Where Settlement's USDC is the chain's gas, the deposit and the gas are one balance: a deposit never takes what
    // the node keeps to claim a full batch of what its agents signed (`claim_reserve`).
    if let Some(net) = chain.network().filter(|n| gas_is_usdc(n, &d)) {
        let have = p.get_balance(me).await.map_err(|e| e.to_string())?;
        let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
        let keep = claim_reserve(price);
        if have < keep {
            return Err(needs_gas(net, me, have, keep));
        }
        if have.saturating_sub(gas_units(amount)) < keep {
            sut_reachable!("a deposit was refused to keep the gas a full claim batch needs");
            let most = d.usdc_f(d.usdc_units(gas_f(have.saturating_sub(keep))));
            return Err(format!(
                "{me:#x} has {} USDC on {}, which is its gas too, and keeps {} of it for gas: it can deposit at most {most}",
                gas_f(have),
                net.name,
                gas_f(keep)
            ));
        }
    }
    let units = d.usdc_units(amount);
    // One call, and no approval first: the key signs USDC's EIP-3009 authorisation for Settlement to pull the deposit
    // (Arc's USDC has `receiveWithAuthorization`, and so does the devnet's), naming its own account as the one credited.
    use alloy::sol_types::SolCall;
    let mut salt = [0u8; 32];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let salt = FixedBytes::from(salt);
    // Valid by the chain's clock, which USDC judges it by: a devnet moved on by `advance_day` runs ahead of this
    // machine's, where an authorisation timed by the machine's clock has already expired.
    let chain_now = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.ok().flatten().map(|b| b.header.timestamp).unwrap_or(0);
    let valid_before = U256::from(store::now().max(chain_now) + DEPOSIT_AUTH_SECS);
    let domain = Eip3009::new(d.usdc, &p).DOMAIN_SEPARATOR().call().await.map_err(|e| format!("reading USDC's EIP-712 domain: {e}"))?;
    let sig = deposit_authorization(p.wallet().key(), domain, d.settlement, me, units, valid_before, salt)?;
    let call = LeanSettlement::depositWithAuthorizationCall { from: me, to: me, amount: units, validBefore: valid_before, salt, sig };
    let calls = vec![(d.settlement, Bytes::from(call.abi_encode()))];
    let receipts = crate::rpc::batch(&p, calls, "the deposit").await?;
    let last = receipts.last().ok_or("the deposit sent nothing")?;
    if receipts.iter().any(|r| !r.status()) {
        return Err("the deposit was reverted".into());
    }
    let tx = tx_hash(last);
    log("Moved USDC into your agents' deposit", "deposit", Some(amount), &tx, None);
    Ok(tx)
}

/// How long a deposit's authorisation is good for: long enough for the write and its retries.
pub(super) const DEPOSIT_AUTH_SECS: u64 = 3_600;

sol! {
    /// What the node reads of USDC's EIP-3009 support: Circle's FiatTokenV2, on Arc and as the devnet's stand-in.
    #[sol(rpc)]
    interface Eip3009 {
        function DOMAIN_SEPARATOR() external view returns (bytes32);
        function authorizationState(address authorizer, bytes32 nonce) external view returns (bool);
    }
}

/// EIP-3009's `ReceiveWithAuthorization` typehash.
pub(super) fn receive_typehash() -> FixedBytes<32> {
    keccak256("ReceiveWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)")
}

/// The nonce of a deposit's authorisation, as Settlement's `depositWithAuthorization` makes it: the account credited
/// and a salt, so whoever submits the authorisation can't credit another account.
pub(crate) fn deposit_nonce(to: Address, salt: FixedBytes<32>) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    keccak256((to, salt).abi_encode())
}

/// `from`'s signature, under USDC's EIP-712 domain `domain`, authorising Settlement to pull `value` into `to`'s
/// deposit until `valid_before` (unix seconds): what `depositWithAuthorization` takes, as r ‖ s ‖ v.
pub(crate) fn deposit_authorization(
    from: &PrivateKeySigner,
    domain: FixedBytes<32>,
    settlement: Address,
    to: Address,
    value: U256,
    valid_before: U256,
    salt: FixedBytes<32>,
) -> Result<Bytes, String> {
    use alloy::sol_types::SolValue;
    let item = (receive_typehash(), from.address(), settlement, value, U256::ZERO, valid_before, deposit_nonce(to, salt)).abi_encode();
    let digest = keccak256([&[0x19u8, 0x01][..], domain.as_slice(), keccak256(item).as_slice()].concat());
    let sig = from.sign_hash_sync(&digest).map_err(|e| e.to_string())?;
    Ok(Bytes::from(sig.as_bytes().to_vec()))
}

/// On a live chain with Settlement, moves Settlement's USDC that the node's wallet holds into its deposit while what
/// agents' paid lines can be drawn on, the deposit, is below `floor`: as much as brings it up to the floor, no more,
/// so USDC the owner keeps in the wallet for something else stays there. It moves only USDC the wallet holds: a node
/// with none deposits nothing.
/// One deposit a call; the devnet's owner deposits by hand. What it deposited, if anything.
///
/// When the deployment's USDC is the chain's gas token (the network's own USDC interface, `arc::Network::usdc`), the
/// wallet's USDC and its gas are one balance: `reserve` of it always stays for gas, and never less than a full claim
/// batch takes at the gas price now (`claim_reserve`), and only what is above it moves. With a token of its own (a
/// test USDC), the gas is apart and the whole token balance can move.
pub async fn top_up(chain: &Chain, keys: &(dyn KeyStore + Sync), floor: f64, reserve: f64) -> Result<Option<f64>, String> {
    let Some(net) = chain.network() else { return Ok(None) };
    if !(floor > 0.0) {
        return Ok(None);
    }
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let deposited = s.account(me).call().await.map_err(|e| e.to_string())?.balance;
    let held = USDC::new(d.usdc, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    // Both in the deployment's USDC units: the reserve rounded up, so at least it stays for gas, and the floor down.
    let held = if gas_is_usdc(net, &d) {
        let claims = gas_f(claim_reserve(p.get_gas_price().await.map_err(|e| e.to_string())?));
        held.saturating_sub(units(reserve.max(claims), d.usdc_decimals, Round::Up))
    } else {
        held
    };
    let floor = d.usdc_units(floor);
    if deposited >= floor || held.is_zero() {
        return Ok(None);
    }
    // A whole number of the token's units, so the deposit turns back into exactly them and never asks for more than
    // the wallet holds.
    let amount = d.usdc_f((floor - deposited).min(held));
    if amount <= 0.0 {
        return Ok(None);
    }
    deposit(chain, keys, amount).await?;
    Ok(Some(amount))
}

/// About how much USDC the owner should send the node's address for it to deposit `short` at once: where the
/// deposit's USDC is the chain's gas, a deposit leaves the gas the node keeps (`top_up`), so that is sent too.
pub async fn to_fund(chain: &Chain, me: Address, short: f64) -> Option<f64> {
    let d = chain.deployed().ok()?;
    let p = ProviderBuilder::new().connect_http(url());
    let held = d.usdc_f(USDC::new(d.usdc, &p).balanceOf(me).call().await.ok()?);
    let keep = match chain.network() {
        Some(net) if gas_is_usdc(net, &d) => {
            let price = p.get_gas_price().await.ok()?;
            store::load_settings().gas_reserve_usdc.max(gas_f(claim_reserve(price)))
        }
        _ => 0.0,
    };
    Some((short + keep - held).max(0.0))
}

/// Whether the deployment's USDC is the chain's gas token: the network's own USDC interface, whose balance is the
/// account's gas. Read from the deployment and the network table, never from the network's name.
pub fn gas_is_usdc(net: &arc::Network, d: &Deployment) -> bool {
    d.usdc == net.usdc
}

pub async fn request_withdraw(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).requestWithdraw(d.usdc_units(amount)), "the withdrawal request");
    log("Asked to withdraw from the deposit", "withdraw", Some(-amount), &tx, Some("Completes two epochs after the request".into()));
    Ok(tx)
}

/// Pays out the withdrawal asked for, and with `to` (the owner's linked wallet) sends it on there in the same write.
pub async fn withdraw_to(chain: &Chain, keys: &(dyn KeyStore + Sync), to: Option<Address>) -> Result<String, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    // What `withdraw` pays: the pending amount, or the balance if claims drew it lower.
    let a = LeanSettlement::new(d.settlement, &p).account(me).call().await.map_err(|e| e.to_string())?;
    let amount = a.pending.min(a.balance);
    let tx = paid_out(&p, &d, Bytes::from(alloy::sol_types::SolCall::abi_encode(&LeanSettlement::withdrawCall {})), amount, to, "the withdrawal").await?;
    let note = to.map(|w| format!("Sent on to your wallet {w:#x}"));
    log(if to.is_some() { "Withdrew from the deposit to your wallet" } else { "Withdrew from the deposit" }, "withdraw", None, &tx, note);
    Ok(tx)
}
