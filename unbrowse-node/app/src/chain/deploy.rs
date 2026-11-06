//! Deploying the contracts: the devnet's own, and a live network's shared set, with the guards a mainnet deploy needs.

use super::*;

/// What a stand-in pool is seeded with, in whole tokens of each: its depth and its opening price (USDC a UNB is
/// `usdc / unb`). Set by whoever deploys; the devnet's is `POOL_SEED` of each, minted from its own faucets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoolSeed {
    pub usdc: f64,
    pub unb: f64,
}

/// The verifier a deploy gives the leak proofs (R6.15 (b), `fraud.proof_system`): SP1's Groth16 verifier, or its mock
/// shape, which takes only empty proofs, so on a chain others share anyone could forfeit any bond with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LeakVerifier {
    Groth16,
    Mock,
}

/// A shared network's leak verifier: always Groth16. The mock is for a devnet this node runs itself, so a deploy that
/// asks for it (`UNBROWSE_LEAK_VERIFIER=mock`) is refused whatever the chain, a network this build doesn't know included.
pub(super) fn shared_leak_verifier(mock_asked: bool) -> Result<LeakVerifier, String> {
    if mock_asked {
        return Err("UNBROWSE_LEAK_VERIFIER=mock is only for a devnet this node runs: SP1's mock verifier takes empty proofs, so on a shared network anyone could forfeit any bond. Unset it to deploy with SP1's Groth16 verifier".into());
    }
    Ok(LeakVerifier::Groth16)
}

/// Whether an RPC address is this machine's own loopback, where only a devnet runs.
pub(super) fn loopback(rpc: &reqwest_url::Url) -> bool {
    rpc.host_str().is_some_and(|h| {
        h.eq_ignore_ascii_case("localhost") || h.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

/// Deploys LeanSettlement signed by `signer`, with the spec's constructor values, on the USDC, UNB and pool `existing`
/// names, deploying a stand-in for each it doesn't: the test tokens (a test USDC of `test_usdc_decimals`), whose
/// faucets the signer then owns, and a constant-product pool of the two, seeded with `seed`. The seed of a token the
/// signer deployed is minted; of one the network has, it comes from the signer's own balance, checked before anything
/// is sent. With no seed, a pool of two test tokens gets `POOL_SEED` of each, and a deploy that would stand one up
/// beside a network's own token is refused: how much of real money goes into it is never assumed. The signer is
/// Settlement's platform-share recipient and has no other power over it: the pool, the DNSSEC trust anchors
/// (`ROOT_ANCHORS`) and the escrow wait (`escrow_wait`) are fixed by the deploy.
pub(super) async fn deploy_as(
    signer: PrivateKeySigner,
    gas: u64,
    existing: &Existing,
    v4: Option<&V4Pool>,
    test_usdc_decimals: u8,
    seed: Option<PoolSeed>,
    escrow_wait: u64,
    open: &OpenValues,
    verifier: LeakVerifier,
    economy: Economy,
) -> Result<Deployment, String> {
    // Before anything is sent: the mock goes only to a chain on this machine's loopback.
    if verifier == LeakVerifier::Mock && !loopback(&url()) {
        return Err(format!("the mock leak verifier takes empty proofs, so it is only for a devnet on this machine; {} is not one", url()));
    }
    let me = signer.address();
    let platform = me;
    let p = paying(signer, gas).await?;
    let made = |what: &str, r: &alloy::rpc::types::TransactionReceipt| -> Result<Address, String> {
        if !r.status() {
            return Err(format!("deploying {what} was reverted"));
        }
        r.contract_address.ok_or_else(|| format!("deploying {what}: no contract address"))
    };
    let mut want = named(&p, existing).await?;
    // UNB's v4 pool: its key must name a pool on the manager, read before anything is sent, and the adapter over it is
    // Settlement's pool. The tokens were checked above; the adapter's constructor checks they are the key's pair.
    if let Some(v) = v4 {
        let (Some(usdc), Some(unb)) = (want.usdc, want.unb) else {
            return Err("a v4 pool's key pairs the network's USDC and UNB; name both".into());
        };
        let first = V4Manager::new(v.manager, &p).extsload(v.state_slot(usdc, unb)).call().await.map_err(|e| format!("reading the v4 PoolManager at {:#x}: {e}", v.manager))?;
        if first.is_zero() {
            return Err(format!("the v4 PoolManager at {:#x} has no pool with that key: check its hook, fee and tick spacing", v.manager));
        }
        let adapter = made(
            "the v4 pool's adapter",
            &crate::rpc::mined!(
                V4UnbPool::deploy_builder(&p, v.manager, v.key(usdc, unb), usdc, U256::from(v.buy_fee_bps), alloy::primitives::Uint::<24, 1>::from(v.lp_fee)),
                "deploy the v4 pool's adapter"
            ),
        )?;
        let reserve = V4UnbPool::new(adapter, &p).reserveUsdc().call().await.map_err(|e| format!("reading the v4 pool's depth: {e}"))?;
        if reserve.is_zero() {
            return Err(format!("the v4 pool has no liquidity at its price; Settlement would never swap through it (adapter {adapter:#x})"));
        }
        want.pool = Some(adapter);
    }
    // Fees settle in USDC and the bond in UNB (spec §41). Each is the network's own when its file names it, else the
    // test token, on a live network too until it names one.
    let usdc_decimals = match want.usdc {
        Some(a) => USDC::new(a, &p).decimals().call().await.map_err(|e| format!("reading USDC's decimals: {e}"))?,
        None => test_usdc_decimals,
    };
    let minted = want.usdc.is_none() && want.unb.is_none();
    let seed = match (want.pool, seed) {
        (Some(_), _) => None,
        (None, Some(s)) => Some(s),
        (None, None) if minted => Some(PoolSeed { usdc: POOL_SEED as f64, unb: POOL_SEED as f64 }),
        (None, None) => {
            return Err("the network's file names its own token but no pool, so a stand-in pool is deployed beside it: say how much USDC and UNB to seed it with (`chain deploy --pool <usdc> <unb>`)".into())
        }
    };
    let seed_units = seed.map(|s| (usdc_units(s.usdc, usdc_decimals), unb_units(s.unb)));
    // The open values, checked before anything is sent.
    let (juror_stake, domain_deposit, witness_fee, minority_loss) = open.units(usdc_decimals)?;
    if let Some((u, b)) = seed_units {
        if u.is_zero() || b.is_zero() {
            return Err("a pool is seeded with some of each token".into());
        }
        // A seed of the network's own token comes from what the signer holds: checked before anything is sent.
        for (what, token, need, decimals) in [("USDC", want.usdc, u, usdc_decimals), ("UNB", want.unb, b, UNB_DECIMALS)] {
            let Some(token) = token else { continue };
            let held = USDC::new(token, &p).balanceOf(me).call().await.map_err(|e| format!("reading the {what} held: {e}"))?;
            if held < need {
                return Err(format!("{me:#x} holds {} {what} and the pool's seed is {}", whole(held, decimals), whole(need, decimals)));
            }
        }
    }
    let usdc = match want.usdc {
        Some(a) => a,
        None => made("USDC", &crate::rpc::mined!(USDC::deploy_builder(&p, usdc_decimals), "deploy USDC"))?,
    };
    let token = match want.unb {
        Some(a) => a,
        None => made("UNB", &crate::rpc::mined!(UNB::deploy_builder(&p), "deploy UNB"))?,
    };
    let pool = match want.pool {
        Some(a) => a,
        None => {
            let pool = made("the pool", &crate::rpc::mined!(UnbPool::deploy_builder(&p, usdc, token), "deploy the pool"))?;
            if let Some((u, b)) = seed_units {
                if want.usdc.is_none() {
                    let _ = send!(USDC::new(usdc, &p).faucet(me, u), "minting the pool's USDC");
                }
                if want.unb.is_none() {
                    let _ = send!(UNB::new(token, &p).faucet(me, b), "minting the pool's UNB");
                }
                let _ = send!(USDC::new(usdc, &p).approve(pool, u), "approving the pool's USDC");
                let _ = send!(UNB::new(token, &p).approve(pool, b), "approving the pool's UNB");
                let _ = send!(UnbPool::new(pool, &p).addLiquidity(u, b, U256::ZERO, me), "seeding the pool");
            }
            pool
        }
    };
    // Listings checks a listing's signer against its ERC-8004 identity in the chain's registry (R2.14); a chain with
    // none known (a plain devnet) gives none, and an identity then speaks for itself.
    let chain_id = p.get_chain_id().await.map_err(|e| e.to_string())?;
    let identity = arc::by_chain_id(chain_id).map(|n| n.identity).unwrap_or(Address::ZERO);
    // The route stakes' books (R6.24 to R6.27) name the Settlement this key deploys next, and Settlement's constructor
    // refuses books that name another: they are a contract of their own because Settlement's creation code has no room
    // for them under EIP-3860's limit.
    // The leak proof's verifier (R6.15 (b), `fraud.proof_system`): SP1's Groth16 verifier, or its mock shape on a devnet
    // asked for one. Made first, so the route stakes are still the key's next contract but one before Settlement.
    let verifier = match verifier {
        LeakVerifier::Mock => made("the mock leak verifier", &crate::rpc::mined!(SP1MockVerifier::deploy_builder(&p), "deploy the mock leak verifier"))?,
        LeakVerifier::Groth16 => made("the leak verifier", &crate::rpc::mined!(SP1VerifierGroth16::deploy_builder(&p), "deploy the leak verifier"))?,
    };
    let program: FixedBytes<32> = LEAK_PROGRAM.trim().parse().map_err(|_| "the pinned leak program's key isn't 32 bytes of hex".to_string())?;
    let me = p.default_signer_address();
    if economy == Economy::Coins {
        let at = CoinDeploy { usdc, usdc_decimals, unb: token, pool, platform, identity, verifier, program, juror_stake, domain_deposit, witness_fee, minority_loss, escrow_wait, chain_id };
        return deploy_coins(&p, existing, at).await;
    }
    let nonce = p.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?;
    // The route stakes, the domain proofs (R4.14, R4.15) and the bounties (spec §80, §84) all name the Settlement this
    // key deploys after them, and Settlement's constructor refuses any that names another. Bounties ship in every
    // deployment (owner, 4 November 2026: R8.11 decided).
    let next = me.create(nonce + 3);
    let stakes = made(
        "the route stakes",
        &crate::rpc::mined!(RouteStakes::deploy_builder(&p, next, EPOCH, verifier, program, juror_stake), "deploy the route stakes"),
    )?;
    let domains = made(
        "the domain proofs",
        &crate::rpc::mined!(
            Domains::deploy_builder(&p, next, Bytes::from_static(&ROOT_ANCHORS), escrow_wait, EPOCH, domain_deposit, witness_fee, minority_loss),
            "deploy the domain proofs"
        ),
    )?;
    let bounties = made("the bounties", &crate::rpc::mined!(Bounties::deploy_builder(&p, next, token), "deploy the bounties"))?;
    let receipt = crate::rpc::mined!(
        LeanSettlement::deploy_builder(
            &p,
            usdc,
            token,
            EPOCH,
            UNBOND,
            platform,
            pool,
            identity,
            stakes,
            domains,
            bounties
        ),
        "deploy Settlement"
    );
    let settlement = made("Settlement", &receipt)?;
    // The domain proofs' constructor made the verifier.
    let dnssec = LeanSettlement::new(settlement, &p).dnssec().call().await.map_err(|e| format!("reading Settlement's DNSSEC verifier: {e}"))?;
    // Settlement's logs start in the block that made it.
    let block = receipt.block_number.ok_or("deploy Settlement: no block")?;
    Ok(Deployment { usdc, usdc_decimals, unb: token, pool, settlement, dnssec, domains, escrow_wait, bounties: Some(bounties), chain_id, block, code: code_hash(Economy::Stake), ..Deployment::default() })
}

/// What the common part of a deploy settled, for the route coins' contracts built on it.
pub(super) struct CoinDeploy {
    pub usdc: Address,
    pub usdc_decimals: u8,
    pub unb: Address,
    pub pool: Address,
    pub platform: Address,
    pub identity: Address,
    pub verifier: Address,
    pub program: FixedBytes<32>,
    pub juror_stake: U256,
    pub domain_deposit: U256,
    pub witness_fee: U256,
    pub minority_loss: U256,
    pub escrow_wait: u64,
    pub chain_id: u64,
}

/// Deploys the route coins' contracts (spec §101) on the tokens, pool and leak verifier the common part settled, in
/// the order their constructors name each other: the network's v4 PoolManager, or one deployed here when `existing`
/// names none; then, from the key's next nonce, the route stakes (kept as the fraud court's books, their route pool
/// passed nothing) and the domain proofs, each naming the Settlement the key makes sixth; the coin stakes, the coin
/// bounties and the coins' curves, each naming the others by the addresses their nonces give; and `CoinSettlement`,
/// whose constructor checks that every one names it. The curves make the pools contract at the mined CREATE2 salt
/// (`mine_pools_salt`), so its address carries exactly the hook flags it runs.
pub(super) async fn deploy_coins<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(p: &P, existing: &Existing, at: CoinDeploy) -> Result<Deployment, String> {
    let made = |what: &str, r: &alloy::rpc::types::TransactionReceipt| -> Result<Address, String> {
        if !r.status() {
            return Err(format!("deploying {what} was reverted"));
        }
        r.contract_address.ok_or_else(|| format!("deploying {what}: no contract address"))
    };
    let me = p.default_signer_address();
    let manager = match existing.pool_manager {
        Some(m) => {
            if p.get_code_at(m).await.map_err(|e| e.to_string())?.is_empty() {
                return Err(format!("the network file names a v4 PoolManager at {m:#x}, but there's no contract there"));
            }
            m
        }
        None => made("the v4 PoolManager", &crate::rpc::mined!(manager_abi::PoolManager::deploy_builder(p, me), "deploy the v4 PoolManager"))?,
    };
    let nonce = p.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?;
    let (a_books, a_domains, a_stakes, a_bounties, a_coins, a_settlement) =
        (me.create(nonce), me.create(nonce + 1), me.create(nonce + 2), me.create(nonce + 3), me.create(nonce + 4), me.create(nonce + 5));
    let (salt, a_pools) = mine_pools_salt(a_coins, manager, a_stakes, at.unb);
    let books = made(
        "the route stakes",
        &crate::rpc::mined!(RouteStakes::deploy_builder(p, a_settlement, EPOCH, at.verifier, at.program, at.juror_stake), "deploy the route stakes"),
    )?;
    let domains = made(
        "the domain proofs",
        &crate::rpc::mined!(
            Domains::deploy_builder(p, a_settlement, Bytes::from_static(&ROOT_ANCHORS), at.escrow_wait, EPOCH, at.domain_deposit, at.witness_fee, at.minority_loss),
            "deploy the domain proofs"
        ),
    )?;
    let stakes = made(
        "the coin stakes",
        &crate::rpc::mined!(coin_abi::CoinStakes::deploy_builder(p, a_settlement, a_coins, a_bounties, a_pools, at.usdc, at.unb), "deploy the coin stakes"),
    )?;
    let bounties = made("the coin bounties", &crate::rpc::mined!(coin_abi::CoinBounties::deploy_builder(p, at.unb, a_settlement, a_coins, a_stakes), "deploy the coin bounties"))?;
    let coins = made(
        "the coins",
        &crate::rpc::mined!(coin_abi::RouteCoins::deploy_builder(p, at.unb, a_settlement, a_bounties, a_stakes, at.platform, manager, salt), "deploy the coins"),
    )?;
    let receipt = crate::rpc::mined!(
        coin_abi::CoinSettlement::deploy_builder(p, at.usdc, at.unb, EPOCH, UNBOND, at.platform, at.pool, at.identity, books, domains, bounties, stakes),
        "deploy Settlement"
    );
    let settlement = made("Settlement", &receipt)?;
    for (what, got, want) in [("the route stakes", books, a_books), ("the domain proofs", domains, a_domains), ("the coin stakes", stakes, a_stakes), ("the coin bounties", bounties, a_bounties), ("the coins", coins, a_coins), ("Settlement", settlement, a_settlement)] {
        if got != want {
            return Err(format!("{what} landed at {got:#x}, not {want:#x}: another write from this key came between the deploys"));
        }
    }
    let pools = coin_abi::RouteCoins::new(coins, p).pools().call().await.map_err(|e| format!("reading the coins' pools: {e}"))?;
    if pools != a_pools {
        return Err(format!("the coins' pools landed at {pools:#x}, not the mined {a_pools:#x}"));
    }
    let dnssec = LeanSettlement::new(settlement, p).dnssec().call().await.map_err(|e| format!("reading Settlement's DNSSEC verifier: {e}"))?;
    let block = receipt.block_number.ok_or("deploy Settlement: no block")?;
    Ok(Deployment {
        usdc: at.usdc,
        usdc_decimals: at.usdc_decimals,
        unb: at.unb,
        pool: at.pool,
        settlement,
        dnssec,
        domains,
        escrow_wait: at.escrow_wait,
        bounties: None,
        chain_id: at.chain_id,
        block,
        code: code_hash(Economy::Coins),
        economy: Economy::Coins,
        coins: Some(coins),
        coin_stakes: Some(stakes),
        coin_bounties: Some(bounties),
        coin_pools: Some(pools),
        pool_manager: Some(manager),
    })
}

/// The CREATE2 salt `RouteCoins` at `coins` makes `CoinPools` with, and where it lands: the first salt (counting from
/// zero) whose address's low 14 bits are exactly the hook flags `CoinPools` runs, `beforeInitialize` (bit 13) and
/// `afterSwap` (bit 6), since a v4 hook's address says which hooks it runs. The pools' creation code is fixed by the
/// manager, the curves, the coin stakes and UNB, its constructor's arguments. About 16,000 tries.
pub fn mine_pools_salt(coins: Address, manager: Address, stakes: Address, unb: Address) -> (FixedBytes<32>, Address) {
    use alloy::sol_types::SolValue;
    let mut init = pools_abi::CoinPools::BYTECODE.to_vec();
    init.extend_from_slice(&(manager, coins, stakes, unb).abi_encode_params());
    let hash = keccak256(&init);
    for i in 0u64.. {
        let salt = FixedBytes::<32>::from(U256::from(i));
        let at = coins.create2(salt, hash);
        if pools_flags_fit(at) {
            return (salt, at);
        }
    }
    unreachable!("a salt is found long before the counter runs out")
}

/// Whether a hook at `at` runs exactly `CoinPools`' hooks: its address's low 14 bits are `HOOK_FLAGS`.
pub fn pools_flags_fit(at: Address) -> bool {
    let low = u16::from_be_bytes([at.0[18], at.0[19]]) & 0x3FFF;
    low == (1 << 13) | (1 << 6)
}

/// The contracts a network names, checked before anything is sent: each is a contract, a named pool's pair fills in
/// the tokens left out and must match the ones named, and a named UNB counts in 18 decimals, as the node counts UNB.
/// A named USDC may count in any: the deployment records its own (Arc's has 6).
pub(super) async fn named(p: &impl Provider, existing: &Existing) -> Result<Existing, String> {
    let mut want = existing.clone();
    for (what, a) in [("USDC", want.usdc), ("UNB", want.unb), ("the pool", want.pool)] {
        if let Some(a) = a {
            if p.get_code_at(a).await.map_err(|e| e.to_string())?.is_empty() {
                return Err(format!("the network file names {what} at {a:#x}, but there's no contract there"));
            }
        }
    }
    if let Some(pool) = want.pool {
        let pl = UnbPool::new(pool, p);
        let pair = [("USDC", &mut want.usdc, pl.usdc().call().await), ("UNB", &mut want.unb, pl.unb().call().await)];
        for (what, mine, theirs) in pair {
            let theirs = theirs.map_err(|e| format!("reading the pool's {what}: {e}"))?;
            match mine {
                Some(a) if *a != theirs => return Err(format!("the network file names {what} {a:#x}, but its pool trades {theirs:#x}")),
                _ => *mine = Some(theirs),
            }
        }
    }
    if let Some(a) = want.unb {
        let d = UNB::new(a, p).decimals().call().await.map_err(|e| format!("reading UNB's decimals: {e}"))?;
        if d != UNB_DECIMALS {
            return Err(format!("UNB at {a:#x} counts in {d} decimals; the node counts UNB in {UNB_DECIMALS}"));
        }
    }
    Ok(want)
}

/// On Arc mainnet a deploy builds on UNB's live token and its existing public pool and never stands up its own, nor a
/// test USDC (spec §75.4): the stand-ins are for devnets and the testnet. Their addresses come from the operator's own
/// machine at deploy time, never from the file the build ships, which names neither: either an `IUnbPool` with
/// `UNBROWSE_ARC_MAINNET_POOL` (and `_UNB`, else read from the pool), or `existing` in
/// `~/.unbrowse/networks/arc-mainnet.json`; or UNB's v4 pool by its key (`v4_pool`, the `_V4_*` variables, with
/// `_UNB`), which the deploy puts its adapter over.
pub fn mainnet_guard(net: &arc::Network, existing: &Existing, v4: Option<&V4Pool>, seed: Option<PoolSeed>) -> Result<(), String> {
    if net.chain_id != arc::ARC_MAINNET.chain_id {
        return Ok(());
    }
    let shipped: NetworkFile = serde_json::from_str(net.file).map_err(|e| e.to_string())?;
    if shipped.existing.unb.is_some() || shipped.existing.pool.is_some() {
        return Err(format!("the built-in networks/{}.json names a UNB or a pool; it must name neither, so a deploy takes them from the operator's machine", net.name));
    }
    if existing.usdc != Some(net.usdc) {
        return Err(format!("on {} Settlement's USDC is Arc's own; a deploy never stands up a test USDC there", net.name));
    }
    if seed.is_some() {
        return Err(format!("on {} a deploy never seeds a pool of its own: it builds on UNB's existing public pool", net.name));
    }
    if existing.pool.is_none() && v4.is_none() {
        return Err(format!(
            "on {} a deploy never deploys its own UNB or pool: name UNB's existing pool (and UNB, else it is read from the pool) with {} and {}, or under `existing` in {}; or UNB's v4 pool by its key with {} and {}",
            net.name,
            existing_var(net, "pool"),
            existing_var(net, "unb"),
            home_network_file(net).display(),
            existing_var(net, "unb"),
            V4_VARS.iter().map(|w| existing_var(net, w)).collect::<Vec<_>>().join(", "),
        ));
    }
    Ok(())
}

/// On Arc mainnet a route-coin deploy builds the graduated coins' pools on the network's own Uniswap v4 PoolManager and
/// never deploys one of its own: the file names it under `existing.pool_manager` (or the operator's
/// `UNBROWSE_ARC_MAINNET_POOL_MANAGER`). Elsewhere one is deployed when none is named.
pub fn coins_guard(net: &arc::Network, existing: &Existing, economy: Economy) -> Result<(), String> {
    if economy == Economy::Coins && net.chain_id == arc::ARC_MAINNET.chain_id && existing.pool_manager.is_none() {
        return Err(format!(
            "on {} route coins build on the network's own v4 PoolManager and never deploy one: name it under `existing.pool_manager` in {}, or with {}",
            net.name,
            home_network_file(net).display(),
            existing_var(net, "pool_manager")
        ));
    }
    Ok(())
}

/// What a deploy on a v4 pool needs besides its key: the USDC and UNB the key pairs, and no other pool named beside it.
pub(super) fn v4_guard(net: &arc::Network, existing: &Existing, v4: &V4Pool, seed: Option<PoolSeed>) -> Result<(Address, Address), String> {
    if existing.pool.is_some() {
        return Err(format!("both a pool ({}) and a v4 pool ({}) are named; Settlement swaps through one", existing_var(net, "pool"), existing_var(net, "v4_manager")));
    }
    if seed.is_some() {
        return Err("a deploy on a v4 pool seeds nothing: the pool is UNB's own".into());
    }
    let usdc = existing.usdc.ok_or_else(|| format!("a v4 pool's key pairs UNB with the network's USDC; name it with {}", existing_var(net, "usdc")))?;
    let unb = existing.unb.ok_or_else(|| format!("a v4 pool's key names UNB; name it with {}", existing_var(net, "unb")))?;
    if v4.manager == Address::ZERO {
        return Err(format!("{} is the zero address", existing_var(net, "v4_manager")));
    }
    Ok((usdc, unb))
}

/// `deploy_shared_as` for the stake economy.
#[cfg(test)]
pub async fn deploy_shared(l: &Live, keys: &(dyn KeyStore + Sync), seed: Option<PoolSeed>, open: &OpenValues) -> Result<(PathBuf, NetworkFile), String> {
    deploy_shared_as(l, keys, seed, open, Economy::Stake).await
}

/// Deploys the contracts every node on a live network shares, signed by the owner's key: Settlement, with the owner as
/// its platform-share recipient (its only part in it), on the USDC, UNB and pool the network's file names under `existing`, and a
/// stand-in for each it doesn't (test tokens whose faucets the owner then holds, a pool seeded with `seed`). Only the owner runs this, by
/// hand (`unbrowse-node chain deploy`); never when the network's file already names a Settlement on chain, since a
/// second one would split the network. Writes the owner's copy of the network's file, and returns where.
/// The economy is the one `chain deploy --economy` names. A route-coin deploy on Arc mainnet builds on the network's
/// own v4 PoolManager, named under `existing.pool_manager`, and never deploys one.
pub async fn deploy_shared_as(l: &Live, keys: &(dyn KeyStore + Sync), seed: Option<PoolSeed>, open: &OpenValues, economy: Economy) -> Result<(PathBuf, NetworkFile), String> {
    check_rpc(l).await?;
    let mut file = network_file(l.net)?;
    set_live(Some(l.clone()));
    if let Some(d) = &file.deployment {
        let p = ProviderBuilder::new().connect_http(l.rpc.clone());
        if !p.get_code_at(d.settlement).await.map_err(|e| e.to_string())?.is_empty() {
            return Err(format!("Settlement is already deployed on {} at {:#x}; a second deployment would split the network", l.net.name, d.settlement));
        }
    }
    let v4 = v4_pool(l.net, |k| std::env::var(k).ok())?;
    mainnet_guard(l.net, &file.existing, v4.as_ref(), seed)?;
    coins_guard(l.net, &file.existing, economy)?;
    if let Some(v) = &v4 {
        v4_guard(l.net, &file.existing, v, seed)?;
    }
    let verifier = shared_leak_verifier(leak_mock_asked())?;
    let d = deploy_as(owner_signer(keys)?, DEPLOY_GAS, &file.existing, v4.as_ref(), 18, seed, escrow_wait(file.escrow_wait)?, open, verifier, economy).await?;
    file.network = l.net.name.into();
    file.chain_id = l.net.chain_id;
    file.deployment = Some(d);
    let path = home_network_file(l.net);
    store::write_json(&path, &unbrowse_files::NETWORK, &file)?;
    Ok((path, file))
}
