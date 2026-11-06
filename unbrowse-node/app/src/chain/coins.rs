//! Route coins (spec §101, R6.1 to R6.11, R8.1 to R8.4): the second economy, siloed from the stake economy. Each site
//! entry may have a coin, launched by its credited contributor or by a coin bounty's approval, traded against UNB on a
//! curve (`RouteCoins`) until it graduates into a v4 pool held forever (`CoinPools`). Holders stake an entry's coin
//! (`CoinStakes`) to earn the stakers' part of the entry's paid calls, once their wallet has checked the entry. Settlement
//! (`CoinSettlement`) is the lean one with that split in place of the route pool and the bond's withholding; its ABI is
//! the lean one's for everything the node calls, so the node's `LeanSettlement` binding is used at its address for
//! deposits, agents, claims, listings and entries.
//!
//! What the node does here, each a client rule a peer gains by following, the money part always the contracts':
//!
//! - **Picks follow security (R8.4).** An entry's security is the contract's own view (`CoinStakes.security`), read for
//!   each candidate and kept briefly (`securities`); the pick is drawn in proportion to it (`rank::reputation::by_security`).
//!   A payer gains by it: the entry most stake stands behind, from wallets whose own latest call on it passed, is the
//!   likeliest to answer.
//! - **Seeding (R6.11).** The node serves the entries whose coin its wallet holds or has staked (`coin_seeds`): their
//!   calls pay its stake.
//! - **Failed checks (R8.2).** A free failure (within the payer's free-failure cap, so never claimed) of the node's own
//!   wallet on an entry whose coin it staked is noted on chain once (`note_failures`), so its stake there stops counting
//!   until its next call passes. It costs the node only gas, and a node that skips it keeps its own stake counting on an
//!   entry it found failing: the rule leans on the honest majority of stakers, and security counts a staker only while
//!   its own latest paid call passed.
//! - **A coin bounty's approving call (R6.3).** A passed call the poster's own wallet pays on an entry of the bounty's
//!   site names the bounty in its receipt line (`coin_naming`), so its claim approves the bounty for that entry.
//!
//! While some peers run the stake economy's client and others this one, each runs against its own deployment's file:
//! the two never share a Settlement, so neither can pay the other's lines.

use super::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The coin contracts' bindings, each kept apart from the lean ones: `CoinPools` and the PoolManager both name v4's
/// `PoolKey` at the top level, and `CoinStakes` names Settlement's `Voucher` and `Line` as `IVouchers`.
pub mod coin_abi {
    use alloy::sol;
    sol!(
        /// The lean Settlement with the route-coin split (spec §101): the node calls it through `LeanSettlement` for
        /// everything the two share, and through this for its deploy and its `coins()`.
        #[sol(rpc)]
        #[allow(clippy::too_many_arguments)]
        CoinSettlement,
        "contracts/CoinSettlement.json"
    );
    sol!(
        /// Staking route coins, checks, what security reads, and failed lines noted (R6.7 to R6.10, R8.1 to R8.3).
        #[sol(rpc)]
        #[allow(clippy::too_many_arguments)]
        CoinStakes,
        "contracts/CoinStakes.json"
    );
    sol!(
        /// Bounties in UNB that launch, or buy, an entry's coin once the poster's own passed call approves them (R6.3).
        #[sol(rpc)]
        CoinBounties,
        "contracts/CoinBounties.json"
    );
    sol!(
        /// Every coin's curve: launch, buy, sell, graduation, expiry and refunds (R6.1 to R6.7a).
        #[sol(rpc)]
        #[allow(clippy::too_many_arguments)]
        RouteCoins,
        "contracts/RouteCoins.json"
    );
    sol!(
        /// One entry's coin: a fixed-supply ERC-20.
        #[sol(rpc)]
        RouteCoin,
        "contracts/RouteCoin.json"
    );
}

/// The graduated coins' pools and v4 hook (R6.5).
pub mod pools_abi {
    use alloy::sol;
    sol!(
        #[sol(rpc)]
        CoinPools,
        "contracts/CoinPools.json"
    );
}

/// Uniswap v4's PoolManager, which a route-coin deploy stands up where the network has none (`deploy_coins`).
pub mod manager_abi {
    use alloy::sol;
    sol!(
        #[sol(rpc)]
        #[allow(clippy::too_many_arguments)]
        PoolManager,
        "contracts/PoolManager.json"
    );
}

use coin_abi::{CoinBounties, CoinStakes, RouteCoin, RouteCoins};
use pools_abi::CoinPools;

/// The coin contracts' custom errors by selector, read from their artifacts' ABIs.
fn coin_errors() -> &'static HashMap<[u8; 4], String> {
    static ERRORS: std::sync::OnceLock<HashMap<[u8; 4], String>> = std::sync::OnceLock::new();
    ERRORS.get_or_init(|| {
        let artifacts = [
            include_str!("../../contracts/CoinSettlement.json"),
            include_str!("../../contracts/CoinStakes.json"),
            include_str!("../../contracts/CoinBounties.json"),
            include_str!("../../contracts/RouteCoins.json"),
            include_str!("../../contracts/CoinPools.json"),
        ];
        let mut errors = HashMap::new();
        for a in artifacts {
            let v: serde_json::Value = serde_json::from_str(a).unwrap_or_default();
            for e in v["abi"].as_array().into_iter().flatten().filter(|e| e["type"] == "error") {
                let name = e["name"].as_str().unwrap_or_default();
                let types: Vec<&str> = e["inputs"].as_array().into_iter().flatten().filter_map(|i| i["type"].as_str()).collect();
                let selector = alloy::primitives::keccak256(format!("{name}({})", types.join(",")));
                errors.insert([selector[0], selector[1], selector[2], selector[3]], name.to_string());
            }
        }
        errors
    })
}

/// A coin command's error with a coin contract's custom error named: `custom error 0x085de625` reads as
/// `the contract refused it: TooEarly`.
pub fn coin_error(e: String) -> String {
    let Some(at) = e.find("custom error 0x") else { return e };
    let hex = e[at + "custom error 0x".len()..].get(..8).unwrap_or_default();
    let Some(name) = alloy::hex::decode(hex).ok().and_then(|b| <[u8; 4]>::try_from(b).ok()).and_then(|s| coin_errors().get(&s)) else { return e };
    let what = e.split(": server returned").next().unwrap_or(&e);
    format!("{what}: the contract refused it: {name}")
}

/// A route-coin deployment's contracts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoinSet {
    pub coins: Address,
    pub stakes: Address,
    pub bounties: Address,
    pub pools: Address,
    pub manager: Address,
}

impl Deployment {
    /// Whether this deployment runs route coins.
    pub fn is_coins(&self) -> bool {
        self.economy == Economy::Coins
    }

    /// Its route coins' contracts; an error on the stake economy, or a coins file that leaves one out.
    pub fn coin_set(&self) -> Result<CoinSet, String> {
        if !self.is_coins() {
            return Err("this network runs the stake economy: it has no route coins (spec §101)".into());
        }
        let need = |a: Option<Address>, what: &str| a.ok_or_else(|| format!("the deployment runs route coins but names no {what}"));
        Ok(CoinSet {
            coins: need(self.coins, "coins (`coins`)")?,
            stakes: need(self.coin_stakes, "coin stakes (`coin_stakes`)")?,
            bounties: need(self.coin_bounties, "coin bounties (`coin_bounties`)")?,
            pools: need(self.coin_pools, "coin pools (`coin_pools`)")?,
            manager: need(self.pool_manager, "v4 PoolManager (`pool_manager`)")?,
        })
    }
}

/// How long a trade the node signs may wait to be mined: a buy or sell past it reverts rather than fill at a price the
/// owner didn't see.
pub const TRADE_DEADLINE: u64 = 5 * 60;

/// The entry an owner names: its id, `0x` and 64 hex digits, or the id of a route of this node's that is listed.
pub fn entry_named(id: &str) -> Result<FixedBytes<32>, String> {
    let t = id.trim();
    if t.len() == 66 && t.starts_with("0x") {
        return t.parse().map_err(|_| format!("entry: not an entry id: {t}"));
    }
    match store::load_route(t).and_then(|r| r.listing) {
        Some(l) => l.entry_id.parse().map_err(|_| format!("entry: the route {t} records no entry id it can read")),
        None => Err(format!("entry: {t} is neither an entry id (0x and 64 hex digits) nor a listed route of this node's")),
    }
}

/// A coin's state, as `RouteCoins.State` numbers it.
pub fn coin_state_name(state: u8) -> &'static str {
    match state {
        1 => "trading",
        2 => "ready",
        3 => "graduated",
        4 => "expired",
        _ => "none",
    }
}

const TRADING: u8 = 1;
const READY: u8 = 2;
const GRADUATED: u8 = 3;

/// A price as the coins report it, UNB per coin scaled by 1e18, as UNB per coin.
fn price_f(x: U256) -> f64 {
    unb_f(x)
}

/// An entry's coin, as the owner reads it: where it trades, its prices and reserves, this wallet's coins and stake on
/// it, what the stake has earned, whether this wallet has checked the entry, and the entry's security (R8.1).
#[derive(Clone, Debug, Serialize)]
pub struct CoinStatus {
    pub entry: String,
    /// The coin's address; where it will be when it hasn't launched (`RouteCoins.predict`).
    pub coin: String,
    pub launched: bool,
    /// `none`, `trading`, `ready` (its curve sold out, waiting to graduate), `graduated` or `expired`.
    pub state: String,
    /// UNB per coin now, and its time-weighted price over `rank.price_window`.
    pub price: f64,
    pub twap: f64,
    /// The curve's real reserves, UNB and coins; zero once graduated (the pool holds them then).
    pub unb_reserve: f64,
    pub coin_reserve: f64,
    /// The snipe tax a buy pays now, in basis points (R6.6).
    pub snipe_tax_bps: u64,
    /// This wallet's coins, staked coins, coins unstaking and when they can be withdrawn (unix seconds).
    pub balance: f64,
    pub staked: f64,
    pub unstaking: f64,
    pub ready_at: u64,
    /// What this wallet's stake has earned and may claim: USDC, UNB and coins.
    pub earned_usdc: f64,
    pub earned_unb: f64,
    pub earned_coins: f64,
    /// Whether this wallet has checked the entry, so its stake earns (R6.8), and whether its own latest paid call on it
    /// passed (R8.2).
    pub checked: bool,
    pub latest_passed: bool,
    /// The first epoch in which this wallet's check stops counting toward security unless a paid call that passes
    /// renews it (`CoinStakes.CHECK_EPOCHS`); the node re-checks a staked entry before then (`checks_due`). 0 if never
    /// checked.
    pub checked_until: u64,
    /// Coins staked in all, and the part whose wallets checked the entry.
    pub total_staked: f64,
    pub earning_staked: f64,
    /// The entry's security, `(Σ √s_i)²` in UNB, and the stake counted on its own and pooled (R8.1, R8.3).
    pub security: f64,
    pub security_counted: f64,
    pub security_pooled: f64,
}

/// What `coin_status` says of `entry`'s coin for `who`.
pub async fn coin_status(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str) -> Result<CoinStatus, String> {
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let id = entry_named(entry)?;
    let me = owner_address(keys)?;
    let p = ProviderBuilder::new().connect_http(url());
    let rc = RouteCoins::new(c.coins, &p);
    let cs = CoinStakes::new(c.stakes, &p);
    let e = |x: alloy::contract::Error| x.to_string();
    let coin = rc.coinOf(id).call().await.map_err(e)?;
    let st = cs.standing(id, me).call().await.map_err(e)?;
    let checked_until = cs.checkedUntil(id, me).call().await.map_err(e)?;
    let sec = cs.security(id).call().await.map_err(e)?;
    if coin == Address::ZERO {
        let at = rc.predict(id).call().await.map_err(e)?;
        return Ok(CoinStatus {
            entry: format!("{id:#x}"),
            coin: format!("{at:#x}"),
            launched: false,
            state: "none".into(),
            price: 0.0,
            twap: 0.0,
            unb_reserve: 0.0,
            coin_reserve: 0.0,
            snipe_tax_bps: 0,
            balance: 0.0,
            staked: 0.0,
            unstaking: 0.0,
            ready_at: 0,
            earned_usdc: 0.0,
            earned_unb: 0.0,
            earned_coins: 0.0,
            checked: st.checked,
            latest_passed: st.latestPassed,
            checked_until,
            total_staked: 0.0,
            earning_staked: 0.0,
            security: 0.0,
            security_counted: 0.0,
            security_pooled: 0.0,
        });
    }
    let curve = rc.curve(coin).call().await.map_err(e)?;
    let window: u64 = cs.PRICE_WINDOW().call().await.map_err(e)?;
    let twap = rc.twap(coin, window).call().await.map_err(e)?;
    let price = rc.price(coin).call().await.map_err(e)?;
    let tax = rc.snipeTaxBps(coin).call().await.map_err(e)?;
    let balance = RouteCoin::new(coin, &p).balanceOf(me).call().await.map_err(e)?;
    let pos = cs.position(coin, me).call().await.map_err(e)?;
    let earned = cs.earned(coin, me).call().await.map_err(e)?;
    let total = cs.totalStaked(coin).call().await.map_err(e)?;
    let earning = cs.earningStaked(coin).call().await.map_err(e)?;
    Ok(CoinStatus {
        entry: format!("{id:#x}"),
        coin: format!("{coin:#x}"),
        launched: true,
        state: coin_state_name(curve.state).into(),
        price: price_f(price),
        twap: price_f(twap),
        unb_reserve: unb_f(curve.unbReserve),
        coin_reserve: unb_f(curve.coinReserve),
        snipe_tax_bps: tax.try_into().unwrap_or(u64::MAX),
        balance: unb_f(balance),
        staked: unb_f(pos.staked),
        unstaking: unb_f(pos.unstaking),
        ready_at: pos.readyAt,
        earned_usdc: d.usdc_f(earned[0]),
        earned_unb: unb_f(earned[1]),
        earned_coins: unb_f(earned[2]),
        checked: st.checked,
        latest_passed: st.latestPassed,
        checked_until,
        total_staked: unb_f(total),
        earning_staked: unb_f(earning),
        security: unb_f(sec.s),
        security_counted: unb_f(sec.counted),
        security_pooled: unb_f(sec.pooled),
    })
}

/// What a coin write did: the entry and coin, what was done, its transactions, and what it moved.
#[derive(Clone, Debug, Serialize)]
pub struct CoinDone {
    pub entry: String,
    pub coin: String,
    pub did: String,
    pub txs: Vec<String>,
    /// What it moved, in the token it names (`unit`): coins bought or sold, UNB paid out, coins staked.
    pub amount: f64,
    pub unit: String,
    pub note: String,
}

/// A signer for the owner's wallet, the coin contracts, and the entry's coin (zero when it hasn't launched).
async fn writing(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str) -> Result<(Deployment, CoinSet, FixedBytes<32>, Address, impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone), String> {
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let id = entry_named(entry)?;
    let p = as_signer(owner_signer(keys)?).await?;
    let coin = RouteCoins::new(c.coins, &p).coinOf(id).call().await.map_err(|e| e.to_string())?;
    Ok((d, c, id, coin, p))
}

fn launched(coin: Address) -> Result<Address, String> {
    if coin == Address::ZERO {
        return Err("entry: its coin hasn't launched: the entry's credited contributor launches it (coin_launch), or a coin bounty's approval does".into());
    }
    Ok(coin)
}

/// The chain's time plus `TRADE_DEADLINE`: what a buy or sell names as its deadline.
async fn deadline(chain: &Chain) -> Result<u64, String> {
    Ok(chain_time(chain).await? + TRADE_DEADLINE)
}

/// Approves `spender` to take `amount` of `token` from `me`, if it can't already.
async fn allow(p: &(impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet>), token: Address, spender: Address, me: Address, amount: U256) -> Result<(), String> {
    let t = RouteCoin::new(token, p);
    if t.allowance(me, spender).call().await.map_err(|e| e.to_string())? < amount {
        let _ = send!(t.approve(spender, U256::MAX), "approving the token");
    }
    Ok(())
}

/// `asked` coins in units, read as exactly `have` when it is off it by no more than a float's rounding: an owner who
/// names the whole balance as a decimal (`coin_status` says it as one) means all of it, not a hair more or less.
pub fn up_to(asked: f64, have: U256) -> U256 {
    let units = unb_units(asked);
    // Either side: a decimal of eighteen places rounds up or down when it is read back.
    let off = if units > have { units - have } else { have - units };
    if !have.is_zero() && unb_f(off) <= unb_f(have) * 1e-12 + 1e-15 {
        return have;
    }
    units
}

fn done(id: FixedBytes<32>, coin: Address, did: &str, txs: Vec<String>, amount: f64, unit: &str, note: &str) -> CoinDone {
    CoinDone { entry: format!("{id:#x}"), coin: format!("{coin:#x}"), did: did.into(), txs, amount, unit: unit.into(), note: note.into() }
}

fn positive(what: &str, x: f64) -> Result<(), String> {
    if !(x.is_finite() && x > 0.0) {
        return Err(format!("{what}: a number above zero"));
    }
    Ok(())
}

fn at_least(what: &str, x: f64) -> Result<(), String> {
    if !(x.is_finite() && x >= 0.0) {
        return Err(format!("{what}: a number, zero or more"));
    }
    Ok(())
}

/// Launches `entry`'s coin with a first buy of `unb` UNB for this wallet (R6.2): only the entry's credited contributor
/// may, and only for a site's entry. The launch's buy pays no snipe tax and nothing can come before it, so it names no
/// minimum.
pub async fn coin_launch(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str, unb: f64) -> Result<CoinDone, String> {
    positive("unb", unb)?;
    let (d, c, id, coin, p) = writing(chain, keys, entry).await?;
    if coin != Address::ZERO {
        return Err(format!("entry: its coin launched already, at {coin:#x}: buy it with coin_buy"));
    }
    let me = p.default_signer_address();
    let units = unb_units(unb);
    allow(&p, d.unb, c.coins, me, units).await?;
    let rc = RouteCoins::new(c.coins, &p);
    let at = rc.predict(id).call().await.map_err(|e| e.to_string())?;
    let before = RouteCoin::new(at, &p).balanceOf(me).call().await.unwrap_or_default();
    let tx = send!(rc.launch(id, units, U256::ZERO, deadline(chain).await?, me), "launching the coin");
    let got = RouteCoin::new(at, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?.saturating_sub(before);
    log("Launched a route coin", "bond", Some(unb), &tx, Some("Its curve trades against UNB until it sells out and graduates into a pool held forever".into()));
    Ok(done(id, at, "launched", vec![tx], unb_f(got), "coins", "Stake the coins (coin_stake) to earn from the entry's paid calls once this wallet has checked it"))
}

/// Buys `entry`'s coin with `unb` UNB, for at least `min` coins: on its curve while it trades, in its pool once it has
/// graduated.
pub async fn coin_buy(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str, unb: f64, min: f64) -> Result<CoinDone, String> {
    positive("unb", unb)?;
    at_least("min", min)?;
    let (d, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let me = p.default_signer_address();
    let units = unb_units(unb);
    let state = RouteCoins::new(c.coins, &p).stateOf(coin).call().await.map_err(|e| e.to_string())?;
    let before = RouteCoin::new(coin, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let when = deadline(chain).await?;
    let tx = match state {
        TRADING => {
            allow(&p, d.unb, c.coins, me, units).await?;
            send!(RouteCoins::new(c.coins, &p).buy(coin, units, unb_units(min), when, me), "buying the coin")
        }
        GRADUATED => {
            allow(&p, d.unb, c.pools, me, units).await?;
            send!(CoinPools::new(c.pools, &p).swap(coin, true, units, unb_units(min), when, me), "buying the coin in its pool")
        }
        s => return Err(format!("entry: its coin is {}: it trades on its curve or in its pool only", coin_state_name(s))),
    };
    let got = RouteCoin::new(coin, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?.saturating_sub(before);
    log("Bought a route coin", "bond", Some(unb), &tx, None);
    let mut txs = vec![tx];
    let mut note = String::new();
    // The buy that sells out the curve tries graduation inside a try/catch, which a gas estimate made for the buy can
    // leave starved: the coin then waits, ready, for anyone to graduate it. This buyer does it now.
    let rc = RouteCoins::new(c.coins, &p);
    if rc.stateOf(coin).call().await.map_err(|e| e.to_string())? == READY {
        match async { Ok::<_, String>(send!(rc.graduate(coin), "graduating the coin")) }.await {
            Ok(t) => {
                txs.push(t);
                note = "This buy sold out the curve, and the coin graduated into its v4 pool".into();
            }
            Err(e) => note = format!("This buy sold out the curve; graduating the coin failed ({e}): anyone may retry it (coin_graduate)"),
        }
    }
    Ok(done(id, coin, "bought", txs, unb_f(got), "coins", &note))
}

/// Sells `coins` of `entry`'s coin for at least `min` UNB: to its curve while it trades, in its pool once graduated.
pub async fn coin_sell(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str, coins: f64, min: f64) -> Result<CoinDone, String> {
    positive("coins", coins)?;
    at_least("min", min)?;
    let (d, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let me = p.default_signer_address();
    let units = up_to(coins, RouteCoin::new(coin, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?);
    let state = RouteCoins::new(c.coins, &p).stateOf(coin).call().await.map_err(|e| e.to_string())?;
    let before = RouteCoin::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let when = deadline(chain).await?;
    let tx = match state {
        TRADING => {
            allow(&p, coin, c.coins, me, units).await?;
            send!(RouteCoins::new(c.coins, &p).sell(coin, units, unb_units(min), when, me), "selling the coin")
        }
        GRADUATED => {
            allow(&p, coin, c.pools, me, units).await?;
            send!(CoinPools::new(c.pools, &p).swap(coin, false, units, unb_units(min), when, me), "selling the coin in its pool")
        }
        s => return Err(format!("entry: its coin is {}: an expired coin is redeemed (coin_redeem)", coin_state_name(s))),
    };
    let got = RouteCoin::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?.saturating_sub(before);
    log("Sold a route coin", "bond", Some(unb_f(got)), &tx, None);
    Ok(done(id, coin, "sold", vec![tx], unb_f(got), "UNB", ""))
}

/// Stakes `coins` of `entry`'s coin (R6.7). It earns once this wallet has checked the entry (R6.8).
pub async fn coin_stake(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str, coins: f64) -> Result<CoinDone, String> {
    positive("coins", coins)?;
    let (_, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let me = p.default_signer_address();
    let units = up_to(coins, RouteCoin::new(coin, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?);
    allow(&p, coin, c.stakes, me, units).await?;
    let tx = send!(CoinStakes::new(c.stakes, &p).stake(coin, units), "staking the coin");
    log("Staked a route coin", "bond", Some(coins), &tx, Some("It earns the stakers' part of the entry's paid calls once this wallet has checked the entry".into()));
    Ok(done(id, coin, "staked", vec![tx], coins, "coins", "The node serves entries whose coin its wallet stakes"))
}

/// Starts unstaking `coins` of `entry`'s coin: it stops earning now and can be withdrawn after the unstake delay.
pub async fn coin_unstake(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str, coins: f64) -> Result<CoinDone, String> {
    positive("coins", coins)?;
    let (_, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let s = CoinStakes::new(c.stakes, &p);
    let staked = s.position(coin, p.default_signer_address()).call().await.map_err(|e| e.to_string())?.staked;
    let tx = send!(s.requestUnstake(coin, up_to(coins, staked)), "unstaking the coin");
    log("Started unstaking a route coin", "bond", Some(coins), &tx, Some("It earns nothing while it waits, and is withdrawn after the delay (coin_withdraw)".into()));
    Ok(done(id, coin, "unstaking", vec![tx], coins, "coins", "Withdraw it once the unstake delay is over (coin_withdraw)"))
}

/// Withdraws `entry`'s coins whose unstake delay is over.
pub async fn coin_withdraw(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str) -> Result<CoinDone, String> {
    let (_, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let s = CoinStakes::new(c.stakes, &p);
    let amount = s.position(coin, p.default_signer_address()).call().await.map_err(|e| e.to_string())?.unstaking;
    let tx = send!(s.withdraw(coin), "withdrawing unstaked coins");
    Ok(done(id, coin, "withdrawn", vec![tx], unb_f(amount), "coins", ""))
}

/// Claims what this wallet's stake on `entry`'s coin has earned: USDC, UNB and coins (R6.10).
pub async fn coin_claim(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str) -> Result<CoinDone, String> {
    let (d, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let s = CoinStakes::new(c.stakes, &p);
    let earned = s.earned(coin, p.default_signer_address()).call().await.map_err(|e| e.to_string())?;
    let tx = send!(s.claim(coin), "claiming the coin stake's earnings");
    let note = format!("{} USDC, {} UNB and {} coins", d.usdc_f(earned[0]), unb_f(earned[1]), unb_f(earned[2]));
    log("Claimed a route coin stake's earnings", "claim", None, &tx, Some(note.clone()));
    Ok(done(id, coin, "claimed", vec![tx], d.usdc_f(earned[0]), "USDC", &note))
}

/// Graduates `entry`'s coin once its curve has sold out (anyone may).
pub async fn coin_graduate(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str) -> Result<CoinDone, String> {
    let (_, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let tx = send!(RouteCoins::new(c.coins, &p).graduate(coin), "graduating the coin");
    Ok(done(id, coin, "graduated", vec![tx], 0.0, "coins", "It trades in its v4 pool from now on, and the pool's fees go to its stakers (coin_collect)"))
}

/// Collects `entry`'s graduated pool's trading fees for its staked, checked holders (anyone may).
pub async fn coin_collect(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str) -> Result<CoinDone, String> {
    let (_, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let pools = CoinPools::new(c.pools, &p);
    // The same call simulated first says what it collects: the fees the pool's position holds now.
    let fees = pools.collect(coin).call().await.map_err(|e| e.to_string())?;
    let tx = send!(pools.collect(coin), "collecting the coin pool's fees");
    let note = format!("{} UNB and {} coins went to the coin's staked, checked holders, to claim with coin_claim", unb_f(fees.unbFees), unb_f(fees.coinFees));
    Ok(done(id, coin, "collected", vec![tx], unb_f(fees.unbFees), "UNB", &note))
}

/// Redeems `coins` of `entry`'s expired coin for their share of the UNB its curve holds (R6.7a). A coin past its
/// deadline that nobody expired yet is expired first.
pub async fn coin_redeem(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: &str, coins: f64) -> Result<CoinDone, String> {
    positive("coins", coins)?;
    let (d, c, id, coin, p) = writing(chain, keys, entry).await?;
    let coin = launched(coin)?;
    let me = p.default_signer_address();
    let rc = RouteCoins::new(c.coins, &p);
    let mut txs = Vec::new();
    if rc.stateOf(coin).call().await.map_err(|e| e.to_string())? != 4 {
        txs.push(send!(rc.expire(coin), "expiring the coin"));
    }
    let units = up_to(coins, RouteCoin::new(coin, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?);
    allow(&p, coin, c.coins, me, units).await?;
    let before = RouteCoin::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    txs.push(send!(rc.redeem(coin, units), "redeeming the coin"));
    let got = RouteCoin::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?.saturating_sub(before);
    Ok(done(id, coin, "redeemed", txs, unb_f(got), "UNB", ""))
}

// ---- coin bounties (R6.3) ----

/// A coin bounty as the owner reads it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CoinBountyView {
    pub id: u64,
    pub poster: String,
    pub mine: bool,
    /// The hash of the site's canonical domain it is for (`domain_hash`), and the site when this node can name it.
    pub site_hash: String,
    pub amount: f64,
    /// Unix seconds: approved by nobody before it, it goes back to its poster (coin_bounty_refund).
    pub deadline: u64,
    /// `open`, `approved` (a passed call of the poster's approved it for `entry`; the poster or that entry's lister
    /// executes it) or `done` (executed or refunded).
    pub state: String,
    pub entry: Option<String>,
}

fn bounty_view(id: u64, b: &CoinBounties::Bounty, me: Address) -> CoinBountyView {
    let state = if b.done {
        "done"
    } else if b.approved != FixedBytes::ZERO {
        "approved"
    } else {
        "open"
    };
    CoinBountyView {
        id,
        poster: format!("{:#x}", b.poster),
        mine: b.poster == me,
        site_hash: format!("{:#x}", b.domainHash),
        amount: unb_f(b.amount),
        deadline: b.deadline,
        state: state.into(),
        entry: (b.approved != FixedBytes::ZERO).then(|| format!("{:#x}", b.approved)),
    }
}

/// Every coin bounty, newest first.
pub async fn coin_bounties(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Vec<CoinBountyView>, String> {
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let me = owner_address(keys)?;
    let p = ProviderBuilder::new().connect_http(url());
    Ok(read_bounties(&p, c.bounties).await?.iter().rev().map(|(id, b)| bounty_view(*id, b, me)).collect())
}

async fn read_bounties(p: &impl Provider, at: Address) -> Result<Vec<(u64, CoinBounties::Bounty)>, String> {
    let b = CoinBounties::new(at, p);
    let n: u64 = b.count().call().await.map_err(|e| e.to_string())?.try_into().unwrap_or(0);
    let reads = (0..n).map(|i| {
        let b = b.clone();
        async move { b.bountyOf(U256::from(i)).call().await.map(|x| (i, x)).map_err(|e| e.to_string()) }
    });
    futures_util::future::join_all(reads).await.into_iter().collect()
}

/// Posts a coin bounty of `unb` UNB for `site`, open for `days` days (R6.3): when an entry whose listing names that
/// site serves this wallet a paid call that passes, the line names the bounty (`coin_naming`) and its claim approves it
/// for that entry; then this wallet or the entry's lister executes it, buying the entry's coin with it.
pub async fn coin_bounty_post(chain: &Chain, keys: &(dyn KeyStore + Sync), site: &str, unb: f64, days: f64) -> Result<CoinBountyView, String> {
    use alloy::sol_types::SolEvent;
    positive("unb", unb)?;
    positive("days", days)?;
    let site = site.trim();
    if site.is_empty() {
        return Err("site: the site the bounty is for, as its routes' listings name it (shop.example)".into());
    }
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let units = unb_units(unb);
    allow(&p, d.unb, c.bounties, me, units).await?;
    let until = chain_time(chain).await? + (days * 86_400.0) as u64;
    let r = crate::rpc::mined!(CoinBounties::new(c.bounties, &p).post(domain_hash(site), units, until), "posting the coin bounty");
    if !r.status() {
        return Err("posting the coin bounty was reverted".into());
    }
    let id = r.inner.logs().iter().find_map(|l| CoinBounties::Posted::decode_log(&l.inner).ok().map(|ev| ev.id)).ok_or("posting the coin bounty: no Posted event")?;
    let id: u64 = id.try_into().map_err(|_| "a bounty id past u64".to_string())?;
    forget_bounties();
    log("Posted a coin bounty", "bond", Some(unb), &tx_hash(&r), Some(format!("Bounty {id} for {site}: the next passed call this wallet pays on an entry of the site approves it")));
    let b = CoinBounties::new(c.bounties, &p).bountyOf(U256::from(id)).call().await.map_err(|e| e.to_string())?;
    Ok(bounty_view(id, &b, me))
}

/// Executes approved coin bounty `id` for at least `min` coins: the poster or the approved entry's lister may.
pub async fn coin_bounty_execute(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, min: f64) -> Result<CoinBountyView, String> {
    at_least("min", min)?;
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let b = CoinBounties::new(c.bounties, &p);
    let tx = send!(b.execute(U256::from(id), unb_units(min)), "executing the coin bounty");
    forget_bounties();
    log("Executed a coin bounty", "bond", None, &tx, Some(format!("Bounty {id}: its UNB bought the entry's coin, staked half for the lister and half for the poster")));
    Ok(bounty_view(id, &b.bountyOf(U256::from(id)).call().await.map_err(|e| e.to_string())?, me))
}

/// Returns coin bounty `id` to its poster: once its deadline passed unapproved, or its approved coin expired.
pub async fn coin_bounty_refund(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64) -> Result<CoinBountyView, String> {
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let b = CoinBounties::new(c.bounties, &p);
    let tx = send!(b.refund(U256::from(id)), "refunding the coin bounty");
    forget_bounties();
    log("Refunded a coin bounty", "bond", None, &tx, None);
    Ok(bounty_view(id, &b.bountyOf(U256::from(id)).call().await.map_err(|e| e.to_string())?, me))
}

/// The open coin bounties this node read last, by bounties contract, and when: a call's line reads them, and a pass of
/// calls must not read every bounty for each.
static BOUNTIES: std::sync::Mutex<Option<(Address, Instant, Vec<(u64, CoinBounties::Bounty)>)>> = std::sync::Mutex::new(None);
const BOUNTIES_FOR: Duration = Duration::from_secs(30);

fn forget_bounties() {
    *BOUNTIES.locked() = None;
}

/// The coin bounty a passed line that `payer` pays on an entry of the site hashed `site` names (R6.3): the oldest
/// bounty `payer` posted for that site that is open, unapproved and before its deadline at `now`. Only the poster's own
/// call approves a bounty, so only its lines name one.
pub fn bounty_for(bounties: &[(u64, CoinBounties::Bounty)], payer: Address, site: FixedBytes<32>, now: u64) -> Option<u64> {
    bounties
        .iter()
        .filter(|(_, b)| b.poster == payer && !b.done && b.approved == FixedBytes::ZERO && b.domainHash == site && b.deadline >= now)
        .map(|(id, _)| *id)
        .min()
}

/// The coin bounty `entry`'s passed line paid by agent `agent` in voucher epoch `epoch` names, as a line's `bounty`
/// field takes it (`id + 1`): one the owner's wallet posted for the entry's site, when the wallet is the line's payer.
/// None on the stake economy, for a failed line, or when the chain can't say: a line that names nothing is still paid.
pub async fn coin_naming(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64, entry: FixedBytes<32>, passed: bool) -> Option<u64> {
    let d = chain.deployed().ok()?;
    if !passed || !d.is_coins() {
        return None;
    }
    let c = d.coin_set().ok()?;
    let me = owner_address(keys).ok()?;
    if payer_of(keys, agent, epoch).ok()? != me {
        return None;
    }
    // The entry's site as the chain keys it, or as its signed listing names it before a claim credits it.
    let site = match entry_by_hash(chain, entry).await.ok()? {
        Some((_, e)) if e.domain_hash != FixedBytes::ZERO => e.domain_hash,
        Some(_) => return None,
        None => domain_hash(&crate::listing::held_listing(chain, entry)?.listing.site),
    };
    let p = ProviderBuilder::new().connect_http(url());
    let cached = BOUNTIES.locked().clone().filter(|(at, when, _)| *at == c.bounties && when.elapsed() < BOUNTIES_FOR);
    let all = match cached {
        Some((_, _, all)) => all,
        None => {
            let all = read_bounties(&p, c.bounties).await.ok()?;
            *BOUNTIES.locked() = Some((c.bounties, Instant::now(), all.clone()));
            all
        }
    };
    let id = bounty_for(&all, me, site, chain_time(chain).await.ok()?)?;
    Some(id + 1)
}

// ---- security (R8.1, R8.4) ----

/// An entry's security as `CoinStakes.security` computes it, in UNB: `s = (Σ √s_i)²` over the stakes that count, and
/// the stake counted on its own and pooled (R8.1 to R8.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Security {
    pub s: f64,
    pub counted: f64,
    pub pooled: f64,
}

/// What `securities` read last, by Settlement and entry, and when.
static SECURITY: std::sync::Mutex<Vec<(Address, FixedBytes<32>, Instant, Security)>> = std::sync::Mutex::new(Vec::new());
/// How long a read security is kept: a pick reads it for each candidate, and it moves only with claims and stakes.
pub const SECURITY_FOR: Duration = Duration::from_secs(60);

/// Forgets every security read, so the next read asks the chain (tests).
#[cfg(test)]
pub fn forget_securities() {
    SECURITY.locked().clear();
}

/// Each entry's security on a route-coin deployment, read from the contract in one round of calls and kept for
/// `SECURITY_FOR`. Empty on the stake economy. An entry the chain couldn't answer for is left out, as no security.
pub async fn securities(d: &Deployment, entries: &[FixedBytes<32>]) -> Result<HashMap<FixedBytes<32>, Security>, String> {
    let mut out = HashMap::new();
    if !d.is_coins() || entries.is_empty() {
        return Ok(out);
    }
    let c = d.coin_set()?;
    let mut ask = Vec::new();
    {
        let kept = SECURITY.locked();
        for e in entries {
            match kept.iter().find(|(s, id, when, _)| *s == d.settlement && id == e && when.elapsed() < SECURITY_FOR) {
                Some((_, _, _, sec)) => {
                    out.insert(*e, *sec);
                }
                None if !ask.contains(e) => ask.push(*e),
                None => {}
            }
        }
    }
    if ask.is_empty() {
        return Ok(out);
    }
    let p = ProviderBuilder::new().connect_http(url());
    let cs = CoinStakes::new(c.stakes, &p);
    let reads = ask.iter().map(|e| {
        let cs = cs.clone();
        let e = *e;
        async move { (e, cs.security(e).call().await) }
    });
    let read = futures_util::future::join_all(reads).await;
    let mut kept = SECURITY.locked();
    kept.retain(|(_, _, when, _)| when.elapsed() < SECURITY_FOR);
    for (e, r) in read {
        let Ok(r) = r else { continue };
        let sec = Security { s: unb_f(r.s), counted: unb_f(r.counted), pooled: unb_f(r.pooled) };
        kept.retain(|(s, id, _, _)| !(*s == d.settlement && *id == e));
        kept.push((d.settlement, e, Instant::now(), sec));
        out.insert(e, sec);
    }
    Ok(out)
}

// ---- seeding (R6.11) ----

/// The node's own record for route coins, per wallet: the holds it took because its wallet holds or stakes the
/// entry's coin, so it releases those alone when the wallet no longer does; and the failed lines it noted on chain.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CoinBook {
    #[serde(default)]
    pub seeds: Vec<String>,
    /// (agent, voucher epoch, line index) of each free failure noted (`note_failures`).
    #[serde(default)]
    pub noted: Vec<(u32, u64, u64)>,
    /// By entry (lowercase hex): the inputs of this wallet's last passed call of the entry's fetched route, which a
    /// re-check calls with when the route has no defaults (`api::recheck_pass`). Never a secret or a file.
    #[serde(default)]
    pub check_inputs: HashMap<String, HashMap<String, String>>,
}

/// Remembers `inputs` as what a re-check of `entry` calls with (`CoinBook::check_inputs`).
pub fn keep_check_inputs(me: Address, entry: &str, inputs: &HashMap<String, String>) {
    let mut book = coin_book(me);
    let key = entry.to_ascii_lowercase();
    if book.check_inputs.get(&key) != Some(inputs) {
        book.check_inputs.insert(key, inputs.clone());
        let _ = keep_coin_book(me, &book);
    }
}

fn book_path(me: Address) -> PathBuf {
    dir().join(format!("coin-book-{me:#x}.json"))
}

pub fn coin_book(me: Address) -> CoinBook {
    store::read_json(&book_path(me), &unbrowse_files::COIN_BOOK)
}

pub fn keep_coin_book(me: Address, book: &CoinBook) -> Result<(), String> {
    store::write_json(&book_path(me), &unbrowse_files::COIN_BOOK, book)
}

/// Every launched coin on the deployment, by entry: its `Launched` events.
async fn launched_coins(p: &impl Provider, d: &Deployment, c: &CoinSet) -> Result<Vec<(FixedBytes<32>, Address)>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(c.coins).event_signature(RouteCoins::Launched::SIGNATURE_HASH);
    let mut out = Vec::new();
    for l in logs(p, f, d.block, None).await? {
        if let Ok(ev) = RouteCoins::Launched::decode_log(&l.inner) {
            out.push((ev.entryId, ev.coin));
        }
    }
    Ok(out)
}

/// The entries whose coin `wallet` holds or has staked (staking or unstaking): what its node seeds (R6.11). Empty on
/// the stake economy.
pub async fn coin_seeds(chain: &Chain, wallet: Address) -> Result<Vec<FixedBytes<32>>, String> {
    let d = chain.deployed()?;
    if !d.is_coins() {
        return Ok(Vec::new());
    }
    let c = d.coin_set()?;
    let p = ProviderBuilder::new().connect_http(url());
    let cs = CoinStakes::new(c.stakes, &p);
    let reads = launched_coins(&p, &d, &c).await?.into_iter().map(|(entry, coin)| {
        let (cs, p) = (cs.clone(), p.clone());
        async move {
            let held = RouteCoin::new(coin, &p).balanceOf(wallet).call().await.map_err(|e| e.to_string())?;
            let pos = cs.position(coin, wallet).call().await.map_err(|e| e.to_string())?;
            Ok::<_, String>((entry, !held.is_zero() || !pos.staked.is_zero() || !pos.unstaking.is_zero()))
        }
    });
    let mut out = Vec::new();
    for r in futures_util::future::join_all(reads).await {
        let (entry, seeds) = r?;
        if seeds {
            out.push(entry);
        }
    }
    Ok(out)
}

/// How many epochs before its check lapses the node re-checks a staked entry: room for the paid line to be claimed (the
/// claim window is one epoch) before the check stops counting.
pub const RECHECK_LEAD: u64 = 2;

/// Epochs a check counts toward security after the passed line that made it, as `CoinStakes.CHECK_EPOCHS`.
pub const CHECK_EPOCHS: u64 = 7;

/// The entries whose coin `wallet` has staked and whose check of the entry lapses within `RECHECK_LEAD` epochs
/// (`CoinStakes.checkedUntil`): the node makes a paid call to each, so a working route keeps its stakers counted in its
/// security and a broken one, whose call can't pass, drops them (R8.2). Empty on the stake economy.
pub async fn checks_due(chain: &Chain, wallet: Address) -> Result<Vec<FixedBytes<32>>, String> {
    let d = chain.deployed()?;
    if !d.is_coins() {
        return Ok(Vec::new());
    }
    let c = d.coin_set()?;
    let now = current_epoch(chain).await?;
    let p = ProviderBuilder::new().connect_http(url());
    let cs = CoinStakes::new(c.stakes, &p);
    let mut due = Vec::new();
    for (entry, coin) in launched_coins(&p, &d, &c).await? {
        if cs.position(coin, wallet).call().await.map_err(|e| e.to_string())?.staked.is_zero() {
            continue;
        }
        let until = cs.checkedUntil(entry, wallet).call().await.map_err(|e| e.to_string())?;
        if until != 0 && until <= now + RECHECK_LEAD {
            due.push(entry);
        }
    }
    Ok(due)
}

/// Whether `wallet` has coins of `entry`'s coin staked.
pub async fn coin_staked(chain: &Chain, wallet: Address, entry: FixedBytes<32>) -> Result<bool, String> {
    let d = chain.deployed()?;
    let c = d.coin_set()?;
    let p = ProviderBuilder::new().connect_http(url());
    let coin = RouteCoins::new(c.coins, &p).coinOf(entry).call().await.map_err(|e| e.to_string())?;
    if coin == Address::ZERO {
        return Ok(false);
    }
    Ok(!CoinStakes::new(c.stakes, &p).position(coin, wallet).call().await.map_err(|e| e.to_string())?.staked.is_zero())
}

// ---- failed checks (R8.2) ----

/// Notes on chain each free failure of agent `agent`'s lines in voucher epoch `epoch` (a failed line no claim took,
/// since it was within the payer's free-failure cap) on an entry whose coin the payer, this node's wallet, has staked:
/// `CoinStakes.noteFailed`, once a line, remembered in the coin book. Its stake on that entry then stops counting in
/// the entry's security until the wallet's next paid call on it passes (R8.2). Lines paid from another wallet's deposit
/// are that wallet's to note. Answers the last transaction sent.
pub async fn note_failures(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    if !d.is_coins() {
        return Ok(None);
    }
    let c = d.coin_set()?;
    let me = owner_address(keys)?;
    let lines = receipts(agent, epoch)?;
    let mut book = coin_book(me);
    let todo: Vec<usize> = (0..lines.len()).filter(|&i| !lines[i].passed && !lines[i].claimed && !book.noted.contains(&(agent, epoch, lines[i].index))).collect();
    if todo.is_empty() || payer_of(keys, agent, epoch)? != me {
        return Ok(None);
    }
    let Some(run) = running_voucher(chain, keys, agent, epoch).await? else { return Ok(None) };
    let p = as_signer(owner_signer(keys)?).await?;
    let cs = CoinStakes::new(c.stakes, &p);
    let v = &run.voucher;
    let voucher = coin_abi::IVouchers::Voucher { payer: v.payer, agent: v.agent, epoch: v.epoch, cumulative: v.cumulative, lines: v.lines, passedLines: v.passedLines, receiptsRoot: v.receiptsRoot };
    let mut tx = None;
    for i in todo {
        // A line the running voucher doesn't cover yet waits for the next pass.
        let (Some(l), Some(proof)) = (run.lines.get(i), run.proofs.get(i)) else { continue };
        if !coin_staked(chain, me, l.entryId).await? {
            continue;
        }
        let line = coin_abi::IVouchers::Line { index: l.index, entryId: l.entryId, amount: l.amount, passed: l.passed, holders: l.holders.clone(), bounty: l.bounty };
        let call = cs.noteFailed(voucher.clone(), run.sig.clone(), line, proof.clone());
        if let Err(e) = call.call().await {
            eprintln!("coins: a failed line the stakes won't take (agent {agent}, epoch {epoch}, line {}): {e}", lines[i].index);
            continue;
        }
        tx = Some(send!(call, "noting a failed check"));
        book.noted.push((agent, epoch, lines[i].index));
        keep_coin_book(me, &book)?;
    }
    if let Some(t) = &tx {
        log("Noted this wallet's failed calls on entries it stakes", "claim", None, t, Some("Its stake there stops counting in the entry's security until its next paid call passes (R8.2)".into()));
    }
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coin_contracts_custom_error_is_named() {
        let e = r#"withdrawing unstaked coins: server returned an error response: error code 3: execution reverted: custom error 0x085de625, data: "0x085de625""#;
        assert_eq!(coin_error(e.into()), "withdrawing unstaked coins: the contract refused it: TooEarly");
        assert_eq!(coin_error("no route".into()), "no route");
        assert_eq!(coin_error("x: custom error 0xdeadbeef".into()), "x: custom error 0xdeadbeef");
    }

    #[test]
    fn every_deployment_file_from_before_route_coins_runs_the_stake_economy() {
        let old: Deployment = serde_json::from_str(r#"{"usdc": "0x1111111111111111111111111111111111111111", "unb": "0x2222222222222222222222222222222222222222", "settlement": "0x3333333333333333333333333333333333333333", "chain_id": 31337, "block": 9}"#).unwrap();
        assert_eq!(old.economy, Economy::Stake);
        assert!(!old.is_coins());
        assert!(old.coin_set().unwrap_err().contains("stake economy"));
        let net: NetworkFile = serde_json::from_str(r#"{"network": "arc-testnet", "chain_id": 5042002, "registry_from": 7, "deployment": null}"#).unwrap();
        assert_eq!(net.existing.pool_manager, None);
        // Written again, a stake deployment names no coin contract.
        let back = serde_json::to_value(&old).unwrap();
        assert_eq!(back["economy"], "stake");
        assert!(back.get("coins").is_none() && back.get("pool_manager").is_none());
    }

    #[test]
    fn a_coins_deployment_reads_back_with_all_its_contracts() {
        let a = |b: u8| Address::repeat_byte(b);
        let d = Deployment { economy: Economy::Coins, coins: Some(a(1)), coin_stakes: Some(a(2)), coin_bounties: Some(a(3)), coin_pools: Some(a(4)), pool_manager: Some(a(5)), ..Deployment::default() };
        let back: Deployment = serde_json::from_value(serde_json::to_value(&d).unwrap()).unwrap();
        assert_eq!(back.coin_set().unwrap(), CoinSet { coins: a(1), stakes: a(2), bounties: a(3), pools: a(4), manager: a(5) });
        let short = Deployment { coin_pools: None, ..d };
        assert!(short.coin_set().unwrap_err().contains("coin_pools"));
        assert_eq!(Economy::parse("coins"), Ok(Economy::Coins));
        assert_eq!(Economy::parse("stake"), Ok(Economy::Stake));
        assert!(Economy::parse("tokens").is_err());
    }

    #[test]
    fn the_economy_changes_the_code_a_deployment_is_from() {
        assert_ne!(code_hash(Economy::Stake), code_hash(Economy::Coins));
    }

    #[test]
    fn the_pools_salt_puts_exactly_the_hook_flags_in_the_address() {
        let (coins, manager, stakes, unb) = (Address::repeat_byte(0xc0), Address::repeat_byte(0x4d), Address::repeat_byte(0x57), Address::repeat_byte(0x0b));
        let (salt, at) = mine_pools_salt(coins, manager, stakes, unb);
        assert!(pools_flags_fit(at), "{at:#x}");
        assert_eq!(u16::from_be_bytes([at.0[18], at.0[19]]) & 0x3FFF, 0x2040);
        // The address is CREATE2 from the coins over the pools' creation code and its arguments, as the EVM makes it.
        use alloy::sol_types::SolValue;
        let mut init = pools_abi::CoinPools::BYTECODE.to_vec();
        init.extend_from_slice(&(manager, coins, stakes, unb).abi_encode_params());
        assert_eq!(coins.create2(salt, keccak256(&init)), at);
        // Every salt before it misses.
        let n = U256::from_be_bytes(salt.0).to::<u64>();
        assert!((0..n).all(|i| !pools_flags_fit(coins.create2(FixedBytes::<32>::from(U256::from(i)), keccak256(&init)))));
        assert!(!pools_flags_fit(Address::ZERO));
        // Other flags set alongside are no fit.
        let mut extra = at;
        extra.0[19] |= 1;
        assert!(!pools_flags_fit(extra));
    }

    #[test]
    fn a_line_names_only_the_payers_own_open_bounty_for_the_site() {
        let me = Address::repeat_byte(1);
        let site = domain_hash("shop.example");
        let b = |poster: Address, h: FixedBytes<32>, done: bool, approved: bool, deadline: u64| CoinBounties::Bounty {
            poster,
            deadline,
            done,
            domainHash: h,
            amount: unb_units(1_000.0),
            approved: if approved { FixedBytes::repeat_byte(9) } else { FixedBytes::ZERO },
        };
        let all = vec![
            (0, b(Address::repeat_byte(2), site, false, false, 100)),
            (1, b(me, domain_hash("other.example"), false, false, 100)),
            (2, b(me, site, true, false, 100)),
            (3, b(me, site, false, true, 100)),
            (4, b(me, site, false, false, 10)),
            (5, b(me, site, false, false, 100)),
            (6, b(me, site, false, false, 100)),
        ];
        assert_eq!(bounty_for(&all, me, site, 50), Some(5), "the oldest of mine for the site still open");
        assert_eq!(bounty_for(&all, me, site, 5), Some(4));
        assert_eq!(bounty_for(&all, Address::repeat_byte(3), site, 50), None, "another payer's line names none");
        assert_eq!(bounty_for(&all, me, site, 101), None, "past every deadline");
    }

    #[test]
    fn the_whole_balance_named_as_a_decimal_is_all_of_it() {
        let have = U256::from(1_234_567_890_123_456_789_012_345u128);
        assert_eq!(up_to(unb_f(have), have), have);
        assert!(up_to(unb_f(have) * 2.0, have) > have, "more than a rounding past it is asked as asked, for the chain to refuse");
        assert!(up_to(1.0, have) < have);
    }

    #[test]
    fn an_entry_is_named_by_its_id() {
        let id = FixedBytes::<32>::repeat_byte(0xab);
        assert_eq!(entry_named(&format!("{id:#x}")).unwrap(), id);
        assert!(entry_named("no-such-route").unwrap_err().starts_with("entry: "));
    }
}
