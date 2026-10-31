//! How the node reaches its chain. Every provider the node makes comes from `ProviderBuilder` here, which takes the
//! place of alloy's under the same name and the same calls. alloy's own builder connects with an HTTP client that has
//! no timeout, so one RPC that never answers would hold whatever called it for good: a claim pass, with the claim lock
//! it holds, and every pass after it. Here each request has a bound, a sent write is waited on for a bounded time
//! (`mined!`), and the node's writes go out one at a time, each with the nonce the chain gives it then, so two writes
//! made at once never take the same nonce.
//!
//! A write counts once its block is final, not when its receipt arrives (`finalized`): a block the chain may still drop
//! takes the write with it, and the claim mark, deposit, hold or listing the node recorded for it would then stand for
//! nothing. Arc's blocks are final as they are committed (Malachite BFT; its RPC serves `finalized` at the head or one
//! block behind it), so on Arc this is a read or two after the receipt. On a chain whose blocks become final later,
//! the write waits for its block to be.
//!
//! A write of several calls (`batch`) goes as one transaction of the key's own where its chain can run it as one: through
//! the key's EIP-7702 delegate, or Arc's Multicall3From (`one_transaction`).
//!
//! On a live network, a new node's first three writes (its identity, its metadata, its first deposit) go to the sponsor
//! (`sponsor::relay`): the key signs each as one batch, and the sponsor submits it to the key's own address and pays its
//! gas. Every other write is the node's own. That is decided here, as each write is sent (`mined!`, `batch`), so every
//! write the sponsor pays for is sponsored with nothing asked of the code that makes it.

use std::sync::LazyLock;
use std::time::Duration;

use alloy::consensus::{TxEnvelope, TypedTransaction};
use alloy::eips::BlockNumberOrTag;
use alloy::network::{Ethereum, EthereumWallet, NetworkWallet};
use alloy::primitives::Address;
use alloy::providers::fillers::BlobGasFiller;
use alloy::providers::{Provider, WalletProvider};
use alloy::rpc::types::TransactionReceipt;
use alloy::signers::local::PrivateKeySigner;
use alloy::transports::http::reqwest;

/// How long one request to the chain may take, and connecting for it. A healthy RPC answers in well under a second;
/// a log read over a wide window takes a few.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a sent write is waited on to be mined. A chain makes a block every few seconds at most; a write not mined
/// in this time is reported as failed, and whoever sent it decides whether to send it again.
pub const RECEIPT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a mined write is waited on for its block to be final. Arc finalizes each block as it commits it, so this
/// bound is reached only on a chain that has stopped finalizing; the write is then reported as not final yet.
pub const FINALITY_TIMEOUT: Duration = Duration::from_secs(60);
/// How often a mined write's block is looked at while it isn't final yet: about half of Arc's testnet block time.
const FINALITY_POLL: Duration = Duration::from_millis(250);
/// The block a read is made at when what it reads decides that a write already happened: the chain's finalized block,
/// so nothing the node marks done is in a block that can still be dropped.
pub const SETTLED: alloy::eips::BlockId = alloy::eips::BlockId::Number(BlockNumberOrTag::Finalized);

/// One HTTP client for every provider: the bounds above, and its connections kept for the next request.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

/// Held while a write is sent and mined (`mined!`): the node's writes go one at a time. Each write's provider asks the
/// chain for the signer's next nonce as it sends (`SimpleNonceManager`), and with no other write in flight, the
/// answer is one no other write takes. A write is bounded (`REQUEST_TIMEOUT`, `RECEIPT_TIMEOUT`), so the lock is too.
pub static WRITING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The node's provider builder: alloy's, connected through `CLIENT`.
pub struct ProviderBuilder;

impl ProviderBuilder {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        ProviderBuilder
    }

    /// A provider that reads.
    pub fn connect_http(self, url: reqwest::Url) -> impl Provider + Clone {
        alloy::providers::ProviderBuilder::new().connect_reqwest(CLIENT.clone(), url)
    }

    /// A provider that signs as `key`.
    pub fn wallet(self, key: PrivateKeySigner) -> Signing {
        Signing(NodeWallet { wallet: EthereumWallet::from(key.clone()), key })
    }
}

/// The wallet every signing provider of the node's holds: alloy's, for transactions, and the key it was made from, so
/// a write the sponsor relays can be signed by the same key the write would have been sent with (`mined!`).
#[derive(Clone, Debug)]
pub struct NodeWallet {
    wallet: EthereumWallet,
    key: PrivateKeySigner,
}

impl NodeWallet {
    /// The key this wallet signs with.
    pub fn key(&self) -> &PrivateKeySigner {
        &self.key
    }
}

impl NetworkWallet<Ethereum> for NodeWallet {
    fn default_signer_address(&self) -> Address {
        NetworkWallet::<Ethereum>::default_signer_address(&self.wallet)
    }

    fn has_signer_for(&self, address: &Address) -> bool {
        NetworkWallet::<Ethereum>::has_signer_for(&self.wallet, address)
    }

    fn signer_addresses(&self) -> impl Iterator<Item = Address> {
        NetworkWallet::<Ethereum>::signer_addresses(&self.wallet)
    }

    async fn sign_transaction_from(&self, sender: Address, tx: TypedTransaction) -> alloy::signers::Result<TxEnvelope> {
        NetworkWallet::<Ethereum>::sign_transaction_from(&self.wallet, sender, tx).await
    }
}

/// A provider builder that signs.
pub struct Signing(NodeWallet);

impl Signing {
    /// alloy's recommended fillers, but the nonce read from the chain for each write rather than counted up from the
    /// first: a provider that sends more than one write would otherwise reuse a nonce another write took between them.
    pub fn connect_http(self, url: reqwest::Url) -> impl Provider + WalletProvider<Wallet = NodeWallet> + Clone {
        alloy::providers::ProviderBuilder::new()
            .disable_recommended_fillers()
            .with_gas_estimation()
            .filler(BlobGasFiller::default())
            .with_simple_nonce_management()
            .fetch_chain_id()
            .wallet(self.0)
            .connect_reqwest(CLIENT.clone(), url)
    }
}

/// Sends a contract write and waits, a bounded time, for it to be mined and its block to be final (`finalized`): its
/// receipt as the final block has it, or the error, prefixed with what the write was, returned from the enclosing
/// function. No other write the node makes is in flight meanwhile.
///
/// On a live network a write that is one of a new node's three sponsored writes goes to the sponsor, which pays for it
/// (`sponsor::offers`, `sponsor::relay`), whether or not the node could pay. Any other write the signer sends itself,
/// when it can pay for it by its own estimate (`chain::short_of`); one it can't is refused, saying the node needs its
/// own gas for it and why the sponsor won't pay.
macro_rules! mined {
    ($call:expr, $what:expr) => {{
        let _writing = $crate::rpc::write_turn().await;
        // A match keeps the call's temporaries (the contract it was made from) alive while it is checked and sent.
        match &$call {
            call => {
                #[allow(unused_imports)]
                use alloy::providers::WalletProvider as _;
                let payer = call.provider.default_signer_address();
                let key = call.provider.wallet().key().clone();
                let receipt = $crate::rpc::send_write(call, payer, &key, &$what.to_string()).await?;
                $crate::rpc::finalized(&call.provider, receipt).await.map_err(|e| format!("{}: {}", $what, e))?
            }
        }
    }};
}
pub(crate) use mined;

/// What `mined!` does once it is the node's turn to write: the sponsor's, when it pays for this write, else the
/// signer's own.
pub async fn send_write<P, D>(call: &alloy::contract::CallBuilder<P, D>, payer: Address, key: &PrivateKeySigner, what: &str) -> Result<TransactionReceipt, String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let declined = match crate::sponsor::offers(call, payer).await {
        Ok(kind) => {
            let (to, value, data) = crate::sponsor::target(call)?;
            match crate::sponsor::relay(&call.provider, key, vec![(to, value, data)], kind).await {
                Ok(r) => return Ok(r),
                // Sent and not the write it was signed as: sending it again could make it twice.
                Err(crate::sponsor::Relayed::Failed(e)) => return Err(format!("{what}: {e}")),
                Err(crate::sponsor::Relayed::Refused(e)) => e,
            }
        }
        Err(e) => e,
    };
    match crate::chain::short_of(call, payer).await.map_err(|e| format!("{what}: {e}"))? {
        None => {
            let pending = call.send().await.map_err(|e| not_sent(what, e.to_string()))?;
            pending.with_timeout(Some(RECEIPT_TIMEOUT)).get_receipt().await.map_err(|e| format!("{what}: {e}"))
        }
        Some(short) => Err(format!("{what}: {short}; {declined}")),
    }
}

/// Sends `calls` (each a contract and its calldata, with no value) as one write when they are one of the three the
/// sponsor pays for, one relayed batch (a registration with its metadata, the metadata, a deposit with its approval);
/// else one at a time, each a write of the node's own through `mined!`. Their receipts once their blocks are final
/// (`finalized`), or the error, prefixed with `what`.
pub async fn batch<P>(p: &P, calls: Vec<(Address, alloy::primitives::Bytes)>, what: &str) -> Result<Vec<TransactionReceipt>, String>
where
    P: Provider + WalletProvider<Wallet = NodeWallet> + Clone,
{
    if calls.is_empty() {
        return Ok(Vec::new());
    }
    let me = p.default_signer_address();
    let all: Vec<_> = calls.iter().map(|(to, data)| (*to, alloy::primitives::U256::ZERO, data.clone())).collect();
    {
        let _writing = write_turn().await;
        if let Ok(kind) = crate::sponsor::offer(me, &all).await {
            match crate::sponsor::relay(p, p.wallet().key(), all, kind).await {
                // Counted once its block is final, as `mined!` counts every other write.
                Ok(r) => return Ok(vec![finalized(p, r).await.map_err(|e| format!("{what}: {e}"))?]),
                Err(crate::sponsor::Relayed::Failed(e)) => return Err(format!("{what}: {e}")),
                Err(crate::sponsor::Relayed::Refused(_)) => {}
            }
        }
    }
    // The key's own writes, as one transaction where the chain can run them as one: through its own EIP-7702
    // delegate, else through Arc's Multicall3From. Else one write a call.
    if calls.len() > 1 {
        if let Some((to, data)) = one_transaction(p, me, &calls).await {
            let call = alloy::contract::CallBuilder::new_raw(p, data).to(to);
            return Ok(vec![mined!(call, what)]);
        }
    }
    let mut out = Vec::new();
    for (to, data) in calls {
        let call = alloy::contract::CallBuilder::new_raw(p, data).to(to);
        out.push(mined!(call, what));
    }
    Ok(out)
}

/// How the key `me` sends `calls` as one transaction of its own, as `(to, data)`, if its chain can:
/// - a key delegated by EIP-7702 (its code `0xef0100 ‖ delegate`) to `UnbrowseAccount` calls its own `execute`, which
///   runs each call with the key as sender and only for a transaction the key sends to itself;
/// - a key with no code calls Arc's Multicall3From, where it is deployed and the batch runs as a call (Arc's networks,
///   not a plain devnet, nor a devnet that forks Arc and so lacks its precompile), whose `aggregate3` runs each call
///   with the key as sender through Arc's CallFrom precompile; no call may fail.
///
/// `None` when neither is there: the calls then go one write each. Either way each call's sender is the key, so what
/// a contract records for it is the same.
async fn one_transaction<P: Provider>(p: &P, me: Address, calls: &[(Address, alloy::primitives::Bytes)]) -> Option<(Address, alloy::primitives::Bytes)> {
    use alloy::sol_types::SolCall;
    let code = p.get_code_at(me).await.ok()?;
    if let Some(delegate) = crate::sponsor::delegated_to(&code) {
        // Only a delegate whose code is UnbrowseAccount's: its self-only `execute` is what the call below is.
        let theirs = p.get_code_at(delegate).await.ok()?;
        if alloy::primitives::keccak256(&theirs) != alloy::primitives::keccak256(&crate::chain::UnbrowseAccount::DEPLOYED_BYTECODE[..]) {
            return None;
        }
        let calls = calls.iter().map(|(to, data)| crate::chain::UnbrowseAccount::Call { to: *to, value: alloy::primitives::U256::ZERO, data: data.clone() }).collect();
        return Some((me, crate::chain::UnbrowseAccount::execute_1Call { calls }.abi_encode().into()));
    }
    if !code.is_empty() || p.get_code_at(crate::arc::MULTICALL3_FROM).await.ok()?.is_empty() {
        return None;
    }
    // Multicall3From runs through Arc's CallFrom precompile, which a chain that only copied its code (a devnet forking
    // Arc) lacks: the batch is tried as a call first, and one that doesn't run there goes one write a call.
    let data = aggregate3(calls);
    let tx = alloy::rpc::types::TransactionRequest::default().from(me).to(crate::arc::MULTICALL3_FROM).input(data.clone().into());
    p.call(tx).await.ok()?;
    Some((crate::arc::MULTICALL3_FROM, data))
}

alloy::sol! {
    /// Arc's Multicall3From: Multicall3's `aggregate3`, each call made as the transaction's sender.
    interface Multicall3From {
        struct Call3 {
            address target;
            bool allowFailure;
            bytes callData;
        }
        struct Result {
            bool success;
            bytes returnData;
        }
        function aggregate3(Call3[] calldata calls) external returns (Result[] memory);
    }
}

/// `aggregate3` of `calls`, none of which may fail: one that reverts reverts them all.
pub fn aggregate3(calls: &[(Address, alloy::primitives::Bytes)]) -> alloy::primitives::Bytes {
    use alloy::sol_types::SolCall;
    let calls = calls.iter().map(|(target, data)| Multicall3From::Call3 { target: *target, allowFailure: false, callData: data.clone() }).collect();
    Multicall3From::aggregate3Call { calls }.abi_encode().into()
}

/// Waits for the node's turn to write (`WRITING`), as `mined!` does before every write.
pub async fn write_turn() -> tokio::sync::MutexGuard<'static, ()> {
    match WRITING.try_lock() {
        Ok(g) => g,
        Err(_) => {
            // Another write is in flight: this one waits its turn, the case the lock exists for.
            sut_reachable!("an owner-key write waited for another to be mined");
            WRITING.lock().await
        }
    }
}

/// Waits, at most `FINALITY_TIMEOUT`, for the block a mined write is in to be final, and gives the write's receipt as
/// that final block has it: its status there is the one that counts. A block is final once the chain's `finalized`
/// block has reached its height and it is still the block at that height.
///
/// A reorg before then may move the write into another block, which is then waited on in turn, or drop it. It is
/// dropped once the block at its height is final and isn't the one it was mined in, and the chain neither has a
/// receipt for it nor holds it to be mined: an error, so whatever follows the write (a claim mark, a hold's record) is
/// never written, and the write is made again by whatever made it, on its next pass or when its owner asks again. An
/// RPC that is only behind can't look like that: it has no final block at that height to differ.
pub async fn finalized<P: Provider>(p: &P, mined: TransactionReceipt) -> Result<TransactionReceipt, String> {
    let tx = mined.transaction_hash;
    let at = mined.block_number.ok_or("the receipt names no block")?;
    let t = std::time::Instant::now();
    loop {
        let head = p.get_block_by_number(BlockNumberOrTag::Finalized).await.map_err(|e| format!("reading the chain's finalized block: {e}"))?;
        let head = head.ok_or("the chain's RPC doesn't say which of its blocks are final")?.header;
        let (last, last_hash) = (head.number, head.hash);
        // The hash of the block the chain has at height `n` now.
        let canonical = move |n: u64| async move {
            if n == last {
                return Ok::<_, String>(Some(last_hash));
            }
            p.get_block_by_number(n.into()).await.map(|b| b.map(|b| b.header.hash)).map_err(|e| e.to_string())
        };
        let now = p.get_transaction_receipt(tx).await.map_err(|e| e.to_string())?;
        match now.as_ref().and_then(|r| Some((r.block_number?, r.block_hash?))) {
            Some((n, hash)) if n <= last && canonical(n).await? == Some(hash) => {
                if n != at {
                    eprintln!("chain: a reorg moved {tx:#x} from block {at} to block {n}, which is final");
                }
                return Ok(now.expect("matched above"));
            }
            Some(_) => {}
            None if at <= last && canonical(at).await? != mined.block_hash && p.get_transaction_by_hash(tx).await.map_err(|e| e.to_string())?.is_none() => {
                return Err(format!("it was mined in block {at}, but a reorg dropped that block and the write with it ({tx:#x})"));
            }
            None => {}
        }
        if t.elapsed() >= FINALITY_TIMEOUT {
            return Err(format!(
                "it was mined in block {at} ({tx:#x}) but isn't final after {}s: the chain's finalized block is {}. It may still count; look before sending it again",
                FINALITY_TIMEOUT.as_secs(),
                last
            ));
        }
        tokio::time::sleep(FINALITY_POLL).await;
    }
}

/// The error of a write the chain didn't take, prefixed with what the write was.
pub fn not_sent(what: &str, said: String) -> String {
    // With one write in flight at a time and the nonce read as each is sent, the chain never refuses one for its nonce.
    if ["nonce too low", "replacement transaction underpriced", "already known", "already imported"].iter().any(|w| said.contains(w)) {
        sut_unreachable!("an owner-key write was refused for its nonce", &serde_json::json!({ "what": what, "error": said }));
    }
    format!("{what}: {said}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key delegated by EIP-7702 to UnbrowseAccount sends a batch as one transaction of its own, through its
    /// delegate's self-only `execute`, and each call's sender is still the key: two mints only the key may make land
    /// in one transaction. A key with no delegate on a chain with no Multicall3From sends one write a call.
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn a_delegated_key_sends_a_batch_as_one_transaction() {
        delegated_batch().await.unwrap();
    }

    async fn delegated_batch() -> Result<(), String> {
        use crate::chain::{UnbrowseAccount, USDC};
        use alloy::sol_types::SolCall;
        let _one = crate::testchain::one_at_a_time().await;
        let anvil = crate::testchain::Anvil::start(crate::arc::LOCAL_CHAIN_ID).await;
        let key = PrivateKeySigner::random();
        let me = key.address();
        anvil.fund(me).await;
        let p = ProviderBuilder::new().wallet(key).connect_http(anvil.url().parse().unwrap());
        let usdc = mined!(USDC::deploy_builder(&p, 6), "deploy USDC").contract_address.unwrap();
        let mint = |n: u64| (usdc, alloy::primitives::Bytes::from(USDC::faucetCall { to: me, amount: alloy::primitives::U256::from(n) }.abi_encode()));
        let read = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        let sent = || async { read.get_transaction_count(me).await.unwrap() };

        let before = sent().await;
        assert_eq!(batch(&p, vec![mint(1), mint(2)], "two mints").await.unwrap().len(), 2, "no delegate, no Multicall3From: one write a call");
        assert_eq!(sent().await, before + 2);

        // A Multicall3From whose code is there but can't run (a devnet forking Arc has its code, not its precompile):
        // the batch is tried as a call, doesn't run, and goes one write a call.
        let reverts = alloy::primitives::Bytes::from_static(&[0x60, 0x00, 0x60, 0x00, 0xfd]);
        let _: serde_json::Value = p.raw_request("anvil_setCode".into(), (crate::arc::MULTICALL3_FROM, reverts)).await.unwrap();
        let before = sent().await;
        assert_eq!(batch(&p, vec![mint(1), mint(2)], "two mints").await.unwrap().len(), 2, "a Multicall3From that can't run: one write a call");
        assert_eq!(sent().await, before + 2);

        let delegate = mined!(UnbrowseAccount::deploy_builder(&p), "deploy the delegate").contract_address.unwrap();
        let designator = [&[0xef, 0x01, 0x00][..], delegate.as_slice()].concat();
        let _: serde_json::Value = p.raw_request("anvil_setCode".into(), (me, alloy::primitives::Bytes::from(designator))).await.unwrap();
        let before = sent().await;
        let receipts = batch(&p, vec![mint(3), mint(4)], "two mints").await.unwrap();
        assert_eq!((receipts.len(), receipts[0].status()), (1, true), "one transaction");
        assert_eq!(sent().await, before + 1);
        assert_eq!(USDC::new(usdc, &p).balanceOf(me).call().await.unwrap(), alloy::primitives::U256::from(13), "every mint ran, as the key");
        Ok(())
    }

    /// Arc's Multicall3From takes each call with no failure allowed, so one call that fails fails the batch.
    #[test]
    fn a_multicall3from_batch_lets_no_call_fail() {
        use alloy::sol_types::SolCall;
        let a = Address::repeat_byte(1);
        let data = aggregate3(&[(a, alloy::primitives::Bytes::from_static(b"\x01\x02"))]);
        let back = Multicall3From::aggregate3Call::abi_decode(&data).unwrap();
        assert_eq!(back.calls.len(), 1);
        assert_eq!((back.calls[0].target, back.calls[0].allowFailure, back.calls[0].callData.as_ref()), (a, false, &b"\x01\x02"[..]));
        assert_eq!(&data[..4], &alloy::primitives::keccak256("aggregate3((address,bool,bytes)[])")[..4], "Multicall3's selector");
    }

    /// An RPC that takes the connection and never answers, as a chain behind a partition that holds packets does: a
    /// read gives up within its bound instead of holding its caller for good.
    #[tokio::test]
    async fn a_chain_read_gives_up_on_an_rpc_that_never_answers() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap()).parse().unwrap();
        std::thread::spawn(move || {
            let held = silent.accept();
            std::thread::sleep(REQUEST_TIMEOUT * 3);
            drop(held);
        });
        let t = std::time::Instant::now();
        let read = tokio::time::timeout(REQUEST_TIMEOUT * 2, ProviderBuilder::new().connect_http(url).get_chain_id()).await;
        assert!(matches!(read, Ok(Err(_))), "the read ends in an error of its own, not the outer timeout: {read:?}");
        assert!(t.elapsed() < REQUEST_TIMEOUT + Duration::from_secs(5), "{:?}", t.elapsed());
    }

    // ---- on Anvil: `cargo test -p unbrowse-node-app rpc -- --ignored --nocapture` ----

    use crate::{chain, store, testchain};

    /// A devnet of the test's own, started the way a node starts one, forking nothing.
    async fn devnet(name: &str) -> (std::path::PathBuf, std::sync::Arc<crate::Node>) {
        let home = testchain::home(name);
        std::env::set_var("UNBROWSE_DEVNET_PORT", testchain::free_port().to_string());
        std::env::set_var("UNBROWSE_DEVNET_FORK", "none");
        let n = testchain::node(name);
        n.chain.start().await.expect("the devnet");
        (home, n)
    }

    /// Owner-key writes made at once (the claim loop, an owner's command, the address republish) each take a nonce of
    /// their own: none fails because another took its nonce.
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn owner_key_writes_never_share_a_nonce() {
        let _one = testchain::one_at_a_time().await;
        let (home, n) = devnet("nonce").await;
        let keys = n.keys.as_ref();
        let entry = |i: u8| format!("{:#x}", alloy::primitives::FixedBytes::<32>::repeat_byte(i));
        for round in 0..10u8 {
            let (a, b, c) = futures_util::future::join3(
                chain::set_fee(&n.chain, keys, 0.1 + f64::from(round), None),
                chain::set_fee(&n.chain, keys, 0.2 + f64::from(round), None),
                chain::hold_entry(&n.chain, keys, &entry(round + 1), true),
            )
            .await;
            assert!(a.is_ok() && b.is_ok() && c.is_ok(), "round {round}: {a:?} {b:?} {c:?}");
        }
        drop(n);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A write the chain takes and never mines is given up on within its bound, rather than holding its caller, and
    /// the next write goes through once the chain mines again.
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn background_pass_completes_after_chain_faults_stop() {
        let _one = testchain::one_at_a_time().await;
        let (home, n) = devnet("receipt").await;
        let p = ProviderBuilder::new().connect_http(chain::url());
        let _: serde_json::Value = p.raw_request("evm_setAutomine".into(), (false,)).await.unwrap();
        let t = std::time::Instant::now();
        let stuck = tokio::time::timeout(RECEIPT_TIMEOUT * 2, chain::set_fee(&n.chain, n.keys.as_ref(), 0.3, None)).await;
        assert!(matches!(stuck, Ok(Err(_))), "the write ends in an error of its own: {stuck:?}");
        assert!(t.elapsed() < RECEIPT_TIMEOUT + Duration::from_secs(10), "{:?}", t.elapsed());
        let _: serde_json::Value = p.raw_request("evm_setAutomine".into(), (true,)).await.unwrap();
        let _: serde_json::Value = p.raw_request("evm_mine".into(), ()).await.unwrap();
        chain::set_fee(&n.chain, n.keys.as_ref(), 0.4, None).await.expect("the next write, once the chain mines");
        assert_eq!(chain::fee_of(&n.chain, n.keys.as_ref()).await.unwrap(), 0.4);
        drop(n);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A node that boots while its live network's RPC doesn't answer starts its chain once it does, with no restart,
    /// and keeps looking for Settlement: an RPC that doesn't answer is told apart from a chain with no Settlement on
    /// it, and Settlement deployed later is taken.
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn boot_failures_heal_without_restart() {
        let _one = testchain::one_at_a_time().await;
        let home = testchain::home("boot");
        let anvil = testchain::Anvil::start(crate::arc::ARC_TESTNET.chain_id).await;
        let cut = testchain::Cut::to(anvil.port);
        let _env = testchain::Env::set(&[("UNBROWSE_CHAIN", crate::arc::ARC_TESTNET.name.into()), ("UNBROWSE_RPC", cut.url())]);
        let n = testchain::node("boot");
        // The network's file names a Settlement where there is none yet.
        let net = &crate::arc::ARC_TESTNET;
        let mut file = chain::network_file(net).unwrap();
        file.deployment = Some(chain::Deployment { settlement: alloy::primitives::Address::repeat_byte(0x5e), chain_id: net.chain_id, ..Default::default() });
        store::write_json(&chain::home_network_file(net), &file).unwrap();

        cut.set(false);
        let booting = tokio::spawn({
            let n = n.clone();
            async move { crate::start_chain(&n).await }
        });
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(n.chain_error.lock().unwrap().is_some(), "the chain's status says why it isn't up");
        cut.set(true);
        tokio::time::timeout(Duration::from_secs(30), booting).await.expect("the chain starts once its RPC answers").unwrap();
        assert!(n.chain_error.lock().unwrap().is_none());
        assert_eq!(n.chain.network().map(|net| net.name), Some(crate::arc::ARC_TESTNET.name));

        // No Settlement on this chain: the chain said so, and that is asked again rarely.
        assert!(matches!(n.chain.find_settlement().await, Err(chain::Missing::Absent(_))));
        // The RPC stops answering: that is no word on Settlement, and is asked again soon.
        cut.set(false);
        assert!(matches!(n.chain.find_settlement().await, Err(chain::Missing::Unreachable(_))));
        cut.set(true);
        // Settlement is deployed while the node runs: it is taken without a restart.
        let owner = chain::owner_address(n.keys.as_ref()).unwrap();
        anvil.fund(owner).await;
        // The network's file names its own USDC: a 6-decimal stand-in at its address, and some for the pool's seed.
        let circle = chain::stand_in_usdc(&anvil.url(), net.usdc, 6).await;
        chain::mint_stand_in(&anvil.url(), &circle, net.usdc, owner, 10.0).await;
        let Ok(chain::Mode::Live(l)) = chain::chosen() else { panic!("arc-testnet") };
        let seed = chain::PoolSeed { usdc: 10.0, unb: 10.0 };
        let (_, file) = chain::deploy_shared(&l, n.keys.as_ref(), Some(seed)).await.expect("deployed");
        n.chain.find_settlement().await.expect("Settlement found");
        assert_eq!(n.chain.deployed().unwrap().settlement, file.deployment.unwrap().settlement);

        drop(n);
        let _ = std::fs::remove_dir_all(&home);
    }
}
