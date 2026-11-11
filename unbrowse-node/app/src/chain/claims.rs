//! The burn batch, then the agents' own receipts, running vouchers and claims (spec §27.1): what this node's agents
//! spent, kept on disk, and claimed from Settlement.

use super::*;

/// Runs Settlement's burn batch (R4.6) once this epoch's is due: it swaps the burn buffer, a capped share of the pool
/// at a time, for UNB, and burns it. Anyone may run it, and it repays its caller from the buffer
/// for a fixed gas at the base fee plus the batch margin (`fees.batch_margin`; there is no relayer, spec §79), so the node sends it as a write it pays for itself.
/// `None` when there is nothing to send: this epoch's batch has run, the buffer holds no
/// more than the repayment, the pool can't swap (the buffer waits), or the node can't pay the gas. When `when` is
/// `Worth`, as in the claim loop, the node waits a share of the epoch drawn from its own address, so the network's
/// nodes don't all send it at the epoch's first minute; the first to send runs it and the rest find it run.
pub async fn burn_batch(chain: &Chain, keys: &(dyn KeyStore + Sync), when: ClaimWhen) -> Result<Option<String>, String> {
    // Over a v4 pool Settlement's swaps are held to the mean of the adapter's samples; a sample is due every eighth of
    // its window, whether or not a batch runs, and costs only its gas.
    let _ = note_pool_price(chain, keys).await;
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let now: u64 = s.epoch().call().await.map_err(|e| e.to_string())?;
    if U256::from(now) < s.nextBurnEpoch().call().await.map_err(|e| e.to_string())? {
        return Ok(None);
    }
    if let ClaimWhen::Worth(_) = when {
        let length = d.blocks_per_epoch();
        let at = p.get_block_number().await.map_err(|e| e.to_string())?;
        if at % length < burn_offset(me, length) {
            return Ok(None);
        }
    }
    // A dry run sees a base fee of zero, where the batch repays nothing, so it passes on a buffer the repayment would
    // swallow and the batch would revert once mined, at the node's cost, on every pass of a quiet network.
    let block = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?;
    let base_fee = block.and_then(|b| b.header.base_fee_per_gas).unwrap_or(0);
    if !batch_pays(s.burnBuffer().call().await.map_err(|e| e.to_string())?, base_fee, d.usdc_decimals) {
        return Ok(None);
    }
    // A gas estimate runs at a base fee of zero too, skips the repayment's transfer, and comes in short of what the batch
    // takes once mined. The limit is set instead: what isn't used isn't paid.
    let call = s.burnBatch().gas(BURN_BATCH_GAS);
    if call.call().await.is_err() {
        return Ok(None);
    }
    if short_of(&call, me).await?.is_some() {
        return Ok(None);
    }
    let tx = send!(call, "the burn batch");
    log("Ran the burn batch", "claim", None, &tx, Some("repaid its gas from the burn buffer".into()));
    Ok(Some(tx))
}

/// Samples the v4 pool's price on its adapter (`V4UnbPool.poke`) once a sample is due (`sampleDue`, an eighth of the
/// adapter's averaging window since the last): Settlement's swaps through it are held to the samples' mean
/// (`steadyQuoteUnbOut`), so a node keeps the samples coming. The stand-in pool sees every change to its own price and
/// has no `sampleDue`: nothing is sent.
async fn note_pool_price(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    if d.pool == Address::ZERO {
        return Ok(None);
    }
    let p = as_signer(owner_signer(keys)?).await?;
    let a = V4UnbPool::new(d.pool, &p);
    if !a.sampleDue().call().await.unwrap_or(false) {
        return Ok(None);
    }
    let call = a.poke();
    if call.call().await.is_err() {
        return Ok(None);
    }
    let tx = send!(call, "noting the pool's price");
    log("Noted the v4 pool's price", "claim", None, &tx, Some("so Settlement's next swap through it can read it".into()));
    Ok(Some(tx))
}

/// Whether a burn batch sent at a block of base fee `base_fee` leaves anything of `buffer` to swap once it has repaid its
/// caller. The contract refuses a buffer no bigger than the repayment (`ZeroAmount`). The base fee can rise by an eighth
/// from one block to the next, so the batch is judged at that, not at the block just read.
pub fn batch_pays(buffer: U256, base_fee: u64, usdc_decimals: u8) -> bool {
    let next = U256::from(base_fee) + U256::from(base_fee) / U256::from(8u8);
    let gas = U256::from(BATCH_GAS * (10_000 + BATCH_MARGIN_BPS) / 10_000);
    let per_unit = U256::from(10u8).pow(U256::from(18u8.saturating_sub(usdc_decimals)));
    next * gas / per_unit < buffer
}

/// The gas a `burnBatch` is repaid for and the margin over it (`BATCH_GAS`, `BATCH_MARGIN_BPS` in `LeanSettlement.sol`).
const BATCH_GAS: u64 = 250_000;
const BATCH_MARGIN_BPS: u64 = 1_000;

/// The gas limit the node sends `burnBatch` with: well over the about 182,000 it takes through the stand-in pool, and
/// the 250,000 the contract repays (`BATCH_GAS` in `LeanSettlement.sol`).
pub(super) const BURN_BATCH_GAS: u64 = 400_000;

/// How far into an epoch of `length` seconds the claim loop lets `me` run the burn batch: a point in its first half,
/// drawn from the address, so that nodes spread out and one has usually run it before the next would.
pub fn burn_offset(me: Address, length: u64) -> u64 {
    let half = (length / 2).max(1);
    u64::from_be_bytes(me.0[12..20].try_into().unwrap_or_default()) % half
}

// ---- receipts, vouchers and claims (spec §27.1) ----

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub index: u64,
    pub route_id: String,
    pub amount: f64,
    pub passed: bool,
    pub claimed: bool,
    pub at: u64,
    /// The entry the line pays, by its on-chain id: another contributor's, whose body this node fetched. A line kept
    /// from before every line named its entry (when the node's agents still paid its own routes' fee) has none, and
    /// pays the entry its `route_id` names.
    #[serde(default)]
    pub entry: Option<FixedBytes<32>>,
    /// The holders the line names: the node that served the body, or none. Written with the line and never changed,
    /// so every voucher hashes it the same way and it can't be claimed once under each. A line kept from before names
    /// none.
    #[serde(default)]
    pub holders: Option<Vec<Address>>,
    /// The bounty stake and the report on it this line names, when the payer's call is its named call (R3.14, R8.26):
    /// written with the line, before any voucher covers it, and never changed. None names nothing, as every line kept
    /// from before did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounty: Option<[u64; 2]>,
    /// Its window closed with the line unpaid, and the owner was told (`tell_lapsed`): nothing can claim it now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lapsed: bool,
    /// Claimed, by the node's one RPC's word only (its receipt of the claim, or its reading of the line as spent), with
    /// nothing more standing behind it: not `claimed`, so it stays owed and is claimed again while its window is open,
    /// until a second RPC (or a chain on this machine) reads it spent (`spent_at`), and the owner is told
    /// (R5-CHAIN-1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unwitnessed: bool,
}

pub(super) fn receipts_path(agent: u32, epoch: u64) -> PathBuf {
    dir().join("receipts").join(format!("{agent}-{epoch}.json"))
}

/// An agent's receipt lines for a voucher epoch. A file that is there and doesn't read is an error, never an empty
/// ledger: lines already signed would be written over, and the cap and the deposit checked against nothing.
pub fn receipts(agent: u32, epoch: u64) -> Result<Vec<Receipt>, String> {
    store::read_json_strict(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS)
}

/// One writer at a time for the receipt and owed files. A change reads the file, makes itself and writes it back
/// while holding this, and is never held across a wait on the chain: a claim that waited on the chain merges what it
/// learned into the file as it stands then, so a line written while it waited is never written over.
pub(super) static LEDGER: Mutex<()> = Mutex::new(());

/// One claim pass at a time (the minute's loop, the owner's claim now), so two never submit the same lines.
pub(super) static CLAIMING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The receipt and owed files' lock: this process's, then the one every process on the chain's folder takes, held
/// together for one change. One that can't be taken is an error, and nothing is changed.
pub(super) fn ledger() -> Result<(std::sync::MutexGuard<'static, ()>, crate::store::FileHeld), String> {
    let one = LEDGER.locked();
    let file = crate::store::hold_money_file(&dir().join("ledger"), crate::store::MONEY_LOCK_WAIT)?;
    Ok((one, file))
}

/// What paid calls in flight have set aside, by (agent, voucher epoch): each took its place under the key's cap and
/// the payer's deposit before it fetched a body or reached the site (`reserve`), and gives it back when its line is
/// written or the call ends without one. Read and changed only while `LEDGER` is held, so two calls checked at once
/// each see the other's place.
pub(super) static HELD: Mutex<std::collections::BTreeMap<(u32, u64), f64>> = Mutex::new(std::collections::BTreeMap::new());

pub(super) fn held() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<(u32, u64), f64>> {
    HELD.locked()
}

/// Changes an agent's receipt lines for an epoch as the file holds them now, and writes them back.
pub(super) fn edit_receipts<T>(agent: u32, epoch: u64, change: impl FnOnce(&mut Vec<Receipt>) -> Result<T, String>) -> Result<T, String> {
    let _one = ledger()?;
    let mut all = receipts(agent, epoch)?;
    let out = change(&mut all)?;
    store::write_json(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS, &all)?;
    Ok(out)
}

/// Runs `change` with the voucher epoch a change of `agent`'s payer takes effect from, at epoch `now`: this one if its
/// stream hasn't begun, else the next, since a stream keeps the payer its lines were checked against. A call in flight
/// has begun it as a line has: it took its place against that payer's deposit. A file that doesn't read may hold lines.
/// Under the lock `reserve` takes, so a place is either seen here or taken after the change, where the call sees it.
pub fn moving_payer<T>(agent: u32, now: u64, change: impl FnOnce(u64) -> T) -> T {
    // The places it reads are this process's own, and it writes no file: this process's lock is enough.
    let _one = LEDGER.locked();
    let empty = receipts(agent, now).is_ok_and(|r| r.is_empty()) && !held().contains_key(&(agent, now));
    change(if empty { now } else { now + 1 })
}

/// A paid call's place under the agent key's cap and the payer's deposit, taken before the call fetches a body or
/// reaches the site (`reserve`). Writing the call's line (`line`) spends it; dropped unspent, when the call ends
/// without a line, it is given back.
#[derive(Debug)]
pub struct Reserved {
    agent: u32,
    epoch: u64,
    amount: f64,
    spent: f64,
    cap: f64,
    deposit: f64,
    open: bool,
}

/// Takes the place one passed line of `amount` will need, for `agent` in voucher epoch `epoch`, or refuses the call
/// before it touches anything. The cap counts every line this node signed for that epoch, claimed or not, and every
/// place calls in flight hold, against the cap for that epoch; `spent` is what the contract has paid under that
/// epoch's vouchers (`agent_spend`), counted too in case lines this file doesn't hold were paid. The deposit counts
/// every unclaimed line and place in every epoch still claimable. All of it is read under the lock that writes lines,
/// so two calls checked at once can't both take the last room.
pub fn reserve(agent: u32, epoch: u64, amount: f64, spent: f64, cap: f64, deposit: f64) -> Result<Reserved, String> {
    let _one = ledger()?;
    let all = receipts(agent, epoch)?;
    let mut places = held();
    let in_flight = places.get(&(agent, epoch)).copied().unwrap_or(0.0);
    within_cap(&all, spent, cap, in_flight + amount)?;
    covered_by(&dir().join("receipts"), epoch, amount, deposit, &places, same_payer(agent, epoch))?;
    // Calls running at once each hold a place: the reservation is what keeps them from both taking the last room.
    sut_sometimes!(in_flight > 0.0, "a paid call took its place under the cap while another call held one", &serde_json::json!({ "agent": agent, "epoch": epoch }));
    *places.entry((agent, epoch)).or_default() += amount;
    Ok(Reserved { agent, epoch, amount, spent, cap, deposit, open: true })
}

impl Reserved {
    /// Writes the line of a use of another contributor's `entry`, naming the node that served its body (or none), in
    /// the place the call took, at the amount reserved, passed or failed: a failed line is free while its payer is
    /// within the free-failure cap and charged in full past it (R4.20, R4.22), so it keeps the room the call took. The
    /// place is given back either way. It is the only line a node writes: a route it learned itself is free to its own
    /// agents.
    pub fn network_line(self, entry: FixedBytes<32>, server: Option<Address>, passed: bool) -> Result<Receipt, String> {
        self.named_line(entry, server, passed, None)
    }

    /// The same, naming bounty stake `bounty.0` and report `bounty.1` on it when set: the line is then the payer's
    /// named call, which releases the stake once it is claimed, if it counts (R8.26, R4.33).
    pub fn named_line(mut self, entry: FixedBytes<32>, server: Option<Address>, passed: bool, bounty: Option<[u64; 2]>) -> Result<Receipt, String> {
        self.open = false;
        let _one = ledger()?;
        self.give_back();
        let written = write_line(self.agent, self.epoch, entry, server.into_iter().collect(), self.amount, passed, bounty, self.spent, self.cap, self.deposit);
        // The place was taken under the same lock before the call reached the site, so the cap and the deposit can't
        // refuse its line now: only a receipt file that can't be read or written can.
        if let Err(e) = &written {
            if e.contains("daily limit") || e.contains("doesn't cover") {
                sut_unreachable!("a reserved call's line was refused for the cap or the deposit after it ran", &serde_json::json!({ "agent": self.agent, "epoch": self.epoch, "passed": passed, "error": e }));
            }
        }
        written
    }

    /// Called with `LEDGER` held.
    fn give_back(&self) {
        let mut places = held();
        if let Some(h) = places.get_mut(&(self.agent, self.epoch)) {
            *h -= self.amount;
            if *h <= 1e-12 {
                places.remove(&(self.agent, self.epoch));
            }
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        if self.open {
            // Giving a place back changes only this process's places, never a file.
            let _one = LEDGER.locked();
            self.give_back();
        }
    }
}

/// Adds a receipt line for one paid detail fetch of the entry `route_id` names, its body served by no node the line
/// names. The cap and the deposit are enforced here, before anything is signed (FR-2): `deposit` is what the payer
/// can be drawn on for (`spendable`). A call that fetches a body reserves its place first (`reserve`) and writes its
/// line through it; this is the two at once.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn add_receipt(agent: u32, epoch: u64, route_id: &str, amount: f64, passed: bool, spent: f64, cap: f64, deposit: f64) -> Result<Receipt, String> {
    add_network_receipt(agent, epoch, test_entry(route_id), None, amount, passed, spent, cap, deposit)
}

/// Adds a receipt line for a use of another contributor's `entry`, whose body this node fetched and ran itself: it
/// names the node that served the body as the line's server, so the serving share pays it (R7.6). A try no node
/// served a body for names no server: it is a failed use of the entry, the request unanswered (R7.11).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn add_network_receipt(agent: u32, epoch: u64, entry: FixedBytes<32>, server: Option<Address>, amount: f64, passed: bool, spent: f64, cap: f64, deposit: f64) -> Result<Receipt, String> {
    reserve(agent, epoch, amount, spent, cap, deposit)?.network_line(entry, server, passed)
}

/// Whether a record of voucher epoch `e`, kept on disk, can still be claimed at epoch `now`: this epoch or the last.
/// An epoch the chain hasn't reached is another deployment's: a network's records outlive its deployments, and epochs
/// count blocks (R1.28), so one made on the old timestamp epochs reads as thousands of epochs ahead, for years.
pub fn claimable(e: u64, now: u64) -> bool {
    e <= now && e.saturating_add(1) >= now
}

/// The agent and voucher epoch a receipt file holds, from its name (`<agent>-<epoch>.json`).
pub(super) fn file_stream(name: &str) -> Option<(u32, u64)> {
    let (agent, epoch) = name.strip_suffix(".json")?.rsplit_once('-')?;
    Some((agent.parse().ok()?, epoch.parse().ok()?))
}

/// Which streams draw on the deposit `agent`'s stream of `epoch` draws on: a key can pay from the node's deposit or from
/// a wallet's that granted it, and by epoch (`Agent::payer_at`), so what one payer's keys signed is no claim on another's.
fn same_payer(agent: u32, epoch: u64) -> impl Fn(u32, u64) -> bool {
    let all = crate::agents::list();
    let payer = move |a: u32, e: u64| all.iter().find(|x| x.index == a).and_then(|x| x.payer_at(e));
    let mine = payer(agent, epoch);
    move |a, e| payer(a, e) == mine
}

/// What this node's agents have signed for and not yet seen claimed, in every voucher epoch still claimable at
/// `epoch`, from the receipts kept in `folder`, of the streams `counts` names: all of it can still be drawn from their
/// payer's deposit. A failed line counts too: past the free-failure cap it is charged as a passed one (R4.22), and which
/// failures are free is only settled when they are claimed. A file that doesn't read is an error: what it holds may be
/// drawn too, whoever's it is.
pub(super) fn unclaimed(folder: &std::path::Path, epoch: u64, counts: impl Fn(u32, u64) -> bool) -> Result<f64, String> {
    let files = match std::fs::read_dir(folder) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0.0),
        Err(e) => return Err(format!("{} doesn't read ({e})", folder.display())),
    };
    let mut owed = 0.0;
    for f in files {
        let f = f.map_err(|e| format!("{} doesn't read ({e})", folder.display()))?;
        let name = f.file_name();
        let stream = file_stream(&name.to_string_lossy());
        if !stream.is_some_and(|(a, e)| claimable(e, epoch) && counts(a, e)) {
            // A file by another name holds no stream, and one past its window (or another deployment's) can't be drawn.
            continue;
        }
        let lines: Vec<Receipt> = store::read_json_strict(&f.path(), &unbrowse_files::RECEIPTS)?;
        owed += lines.iter().filter(|r| !r.claimed).map(|r| r.amount).sum::<f64>();
    }
    Ok(owed)
}

/// The decimals of the USDC the deployment the node runs on counts in, as its lines are made in units of it
/// (`line_of`): what the cap and the deposit are judged in before a line is signed. Set when the deployment is taken.
static LINE_DECIMALS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(18);

pub(crate) fn set_line_decimals(decimals: u8) {
    LINE_DECIMALS.store(decimals, std::sync::atomic::Ordering::Relaxed);
}

fn line_decimals() -> u8 {
    LINE_DECIMALS.load(std::sync::atomic::Ordering::Relaxed)
}

/// What the lines of every stream still claimable at `epoch` that `counts` (in `folder`) leave unclaimed, in units of a
/// USDC of `decimals`, each line rounded as its voucher carries it (`usdc_fee_units`).
fn unclaimed_units(folder: &std::path::Path, epoch: u64, decimals: u8, counts: impl Fn(u32, u64) -> bool) -> Result<U256, String> {
    let files = match std::fs::read_dir(folder) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(U256::ZERO),
        Err(e) => return Err(format!("{} doesn't read ({e})", folder.display())),
    };
    let mut owed = U256::ZERO;
    for f in files {
        let f = f.map_err(|e| format!("{} doesn't read ({e})", folder.display()))?;
        if !file_stream(&f.file_name().to_string_lossy()).is_some_and(|(a, e)| claimable(e, epoch) && counts(a, e)) {
            continue;
        }
        let lines: Vec<Receipt> = store::read_json_strict(&f.path(), &unbrowse_files::RECEIPTS)?;
        owed = lines.iter().filter(|r| !r.claimed).fold(owed, |t, r| t.saturating_add(usdc_fee_units(r.amount, decimals)));
    }
    Ok(owed)
}

/// Whether the payer's deposit still covers one more line of `amount`, on top of every line its agents signed
/// that can still be claimed (in `folder`) and every place a call in flight holds. A line past the deposit would make
/// the claim carrying it revert. Judged in the token's units, each line rounded as its voucher carries it and the
/// deposit rounded down, as the contract counts them: whole-token sums can round a line past the deposit under it.
pub(super) fn covered_by(folder: &std::path::Path, epoch: u64, amount: f64, deposit: f64, places: &std::collections::BTreeMap<(u32, u64), f64>, counts: impl Fn(u32, u64) -> bool) -> Result<(), String> {
    covered_by_in(line_decimals(), folder, epoch, amount, deposit, places, counts)
}

pub(super) fn covered_by_in(decimals: u8, folder: &std::path::Path, epoch: u64, amount: f64, deposit: f64, places: &std::collections::BTreeMap<(u32, u64), f64>, counts: impl Fn(u32, u64) -> bool) -> Result<(), String> {
    let up = |x: f64| usdc_fee_units(x, decimals);
    let held = places.iter().filter(|((a, e), _)| e + 1 >= epoch && counts(*a, *e)).fold(U256::ZERO, |t, (_, h)| t.saturating_add(up(*h)));
    let owed = unclaimed_units(folder, epoch, decimals, &counts)?.saturating_add(held);
    if owed.saturating_add(up(amount)) > usdc_units(deposit, decimals) {
        return Err(format!(
            "the balance this agent pays from (${}) doesn't cover this call on top of the ${} it already used: the owner adds funds in the Unbrowse app, under Money",
            crate::money::usdc(deposit),
            crate::money::usdc(usdc_f(owed, decimals))
        ));
    }
    Ok(())
}

/// Whether `extra` more fits under the key's cap for the epoch `all` holds the lines of: every line signed for it
/// counts, passed or failed, claimed or not, or the contract's `spent` plus the unclaimed ones if that is more (lines
/// paid that this file doesn't hold). A failed line counts because past the free-failure cap it is charged like a
/// passed one; a free one only holds room it never spends. A line past the cap is one the contract will never pay.
/// Judged in the token's units as the contract judges it: each line as its voucher carries it, the cap rounded down.
pub(super) fn within_cap(all: &[Receipt], spent: f64, cap: f64, extra: f64) -> Result<(), String> {
    within_cap_in(line_decimals(), all, spent, cap, extra)
}

pub(super) fn within_cap_in(decimals: u8, all: &[Receipt], spent: f64, cap: f64, extra: f64) -> Result<(), String> {
    let up = |x: f64| usdc_fee_units(x, decimals);
    let signed = all.iter().fold(U256::ZERO, |t, r| t.saturating_add(up(r.amount)));
    let pending = all.iter().filter(|r| !r.claimed).fold(U256::ZERO, |t, r| t.saturating_add(up(r.amount)));
    if signed.max(up(spent).saturating_add(pending)).saturating_add(up(extra)) > usdc_units(cap, decimals) {
        return Err(format!("this would pass this agent's daily limit of ${}: the owner can raise it in the Unbrowse app, under Money", crate::money::usdc(cap)));
    }
    Ok(())
}

/// Writes one line, with `LEDGER` held, at its real amount whether it passed or failed, and only within the cap and
/// the deposit, counting every other call's place: a failed line past the free-failure cap is charged in full.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_line(
    agent: u32,
    epoch: u64,
    entry: FixedBytes<32>,
    holders: Vec<Address>,
    amount: f64,
    passed: bool,
    bounty: Option<[u64; 2]>,
    spent: f64,
    cap: f64,
    deposit: f64,
) -> Result<Receipt, String> {
    let mut all = receipts(agent, epoch)?;
    {
        let places = held();
        within_cap(&all, spent, cap, places.get(&(agent, epoch)).copied().unwrap_or(0.0) + amount)?;
        covered_by(&dir().join("receipts"), epoch, amount, deposit, &places, same_payer(agent, epoch))?;
    }
    let r = Receipt {
        index: all.len() as u64,
        route_id: format!("remote:{entry:#x}"),
        amount,
        passed,
        claimed: false,
        at: store::now(),
        entry: Some(entry),
        holders: Some(holders),
        bounty,
        lapsed: false,
        unwitnessed: false,
    };
    all.push(r.clone());
    // A line is written only within the cap as it stands now (an owner may have lowered the cap under lines signed
    // before; a line kept from before failed lines carried their amount adds nothing).
    sut_always_less_than_or_equal_to!(
        all.iter().map(|r| r.amount).sum::<f64>(),
        cap + 1e-9,
        "a line never takes the epoch's signed total past the key's cap",
        &serde_json::json!({ "agent": agent, "epoch": epoch, "passed": passed })
    );
    store::write_json(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS, &all)?;
    Ok(r)
}

/// A receipt line as the contract hashes it, its amount in units of a USDC of `decimals`. A receipt holds the fee it
/// paid as whole USDC, as the chain said it, so the line's units are that fee's exactly, on a deployment of any
/// decimals: a receipt file kept from before decimals were recorded makes the same lines it always did.
pub(super) fn line_of(r: &Receipt, decimals: u8) -> LeanSettlement::Line {
    LeanSettlement::Line {
        index: U256::from(r.index),
        entryId: r.entry.unwrap_or_else(|| entry_id(&r.route_id)),
        amount: usdc_fee_units(r.amount, decimals),
        passed: r.passed,
        holders: r.holders.clone().unwrap_or_default(),
        bounty: r.bounty.map_or(U256::ZERO, |[id, rid]| super::naming(id, rid)),
    }
}

/// The Merkle leaf the contract computes for a line (`lineLeaf`): OpenZeppelin's double hash over the line, with
/// the holders packed as 32-byte words and the bounty it names last, so the voucher's signature covers the naming.
pub fn line_leaf(l: &LeanSettlement::Line) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    let packed: Vec<u8> = l.holders.iter().flat_map(|h| h.into_word().0).collect();
    keccak256(keccak256((l.index, l.entryId, l.amount, l.passed, keccak256(&packed), l.bounty).abi_encode_params()))
}

/// Submits this node's own passed, unclaimed lines on `entry` in agent `agent`'s stream for `epoch` as checks (R6.29):
/// each through the court's `check`, which claims it for its payees exactly as a claim does and counts it as this
/// wallet's check on the entry's route, carrying the entry's signed listing `listing` and its terms in full, so the
/// contract reads the listed price from them. A line under that price, or one the court refuses, is left for the
/// ordinary claim pass. Answers the last transaction sent.
pub async fn check_lines(
    chain: &Chain,
    keys: &(dyn KeyStore + Sync),
    agent: u32,
    epoch: u64,
    entry: FixedBytes<32>,
    listing: &crate::listing::SignedListing,
) -> Result<Option<String>, String> {
    let _claiming = CLAIMING.lock().await;
    let d = chain.deployed()?;
    let Some(run) = running_voucher(chain, keys, agent, epoch).await? else { return Ok(None) };
    let lines: Vec<Receipt> = receipts(agent, epoch)?.into_iter().take(run.lines.len()).collect();
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let terms = alloy::primitives::Bytes::from(listing.terms_bytes());
    let l = FraudCourt::Listing {
        routeId: listing.route_id.clone(),
        site: listing.site.clone(),
        contentId: listing.content_id.clone(),
        agentId: listing.agent_id.clone(),
        version: listing.version,
        supersedes: listing.supersedes.clone().unwrap_or_default(),
        terms: listing.terms_hash(),
    };
    let lsig = sig_bytes(&listing.sig)?;
    let price = court.listedPrice(entry, l.clone(), lsig.clone(), terms.clone()).call().await.map_err(|e| format!("the entry's signed listing lists no price a check can be held to: {e}"))?;
    let v = &run.voucher;
    // The payer is the staker. A line paid from this node's own deposit carries its own signature linking the two
    // (§73.5 item 5); one paid from the owner's wallet's deposit, which a key of this node's signed, is the wallet's
    // check and needs none (spec §76.2 item 2): the wallet stakes, and anyone may send its check.
    let staker = v.payer;
    let staker_sig = if staker == me {
        // The digest is made here, from the chain the node runs on and the route stakes the deployment check verified:
        // the root key signs no hash an RPC hands it, which could be any other authorisation of the wallet's.
        let chain_id = crate::rpc::signing_chain().ok_or("this node hasn't settled which chain it runs on, so nothing is signed")?;
        let digest = payer_digest(chain_id, stakes_of(&p, &d).await?, me, me);
        if court.payerDigest(me, me).call().await.map_err(|e| e.to_string())? != digest {
            return Err("the fraud court's payer digest isn't the one this node makes for its chain and stakes, so nothing was signed".into());
        }
        alloy::primitives::Bytes::from(owner_signer(keys)?.sign_hash_sync(&digest).map_err(|e| e.to_string())?.as_bytes().to_vec())
    } else {
        alloy::primitives::Bytes::new()
    };
    let fv = FraudCourt::Voucher { payer: v.payer, agent: v.agent, epoch: v.epoch, cumulative: v.cumulative, lines: v.lines, passedLines: v.passedLines, receiptsRoot: v.receiptsRoot };
    let mut tx = None;
    let mut done = Vec::new();
    for i in 0..lines.len() {
        let r = &run.lines[i];
        if !lines[i].passed || lines[i].claimed || r.entryId != entry || r.amount < price {
            continue;
        }
        let fl = FraudCourt::Line { index: r.index, entryId: r.entryId, amount: r.amount, passed: r.passed, holders: r.holders.clone(), bounty: r.bounty };
        let call = court.check(fv.clone(), run.sig.clone(), fl, run.proofs[i].clone(), staker, staker_sig.clone(), l.clone(), lsig.clone(), terms.clone());
        if call.call().await.is_err() {
            continue;
        }
        // The check claims the line, which may swap its withheld half through the pool (`gas::swap_limit`).
        let call = match crate::chain::gas::swap_limit(&call).await { Some(g) => call.gas(g), None => call };
        tx = Some(send!(call, "checking the route"));
        done.push(i);
    }
    edit_receipts(agent, epoch, |all| {
        for &i in &done {
            if let Some(r) = all.get_mut(i) {
                r.claimed = true;
            }
        }
        Ok(())
    })?;
    Ok(tx)
}

/// One claim transaction: its lines, each with its voucher, signature and proof, and the signed listings it shows
/// for entries no claim has credited yet. Sent as `claimBatch` when it shows none, else as `Listings.showAndClaim`,
/// which credits each entry to the earliest listing shown of its body (R2.18) and then claims the lines; each listing
/// carries its terms in full, so a line paying another identity's entry at least its listed price is also its payer's
/// check (R6.29). Whoever sends it pays its gas; it pays whom the lines name.
#[derive(Clone, Default)]
pub(crate) struct Claim {
    vs: Vec<LeanSettlement::Voucher>,
    sigs: Vec<Bytes>,
    lines: Vec<LeanSettlement::Line>,
    proofs: Vec<Vec<FixedBytes<32>>>,
    shown: Vec<ListingsDigest::Shown>,
    terms: Vec<Bytes>,
}

impl Claim {
    pub(super) fn push(&mut self, v: &LeanSettlement::Voucher, sig: &Bytes, l: &LeanSettlement::Line, proof: &[FixedBytes<32>]) {
        self.vs.push(v.clone());
        self.sigs.push(sig.clone());
        self.lines.push(l.clone());
        self.proofs.push(proof.to_vec());
    }

    /// A claim of one line.
    pub(super) fn one(v: &LeanSettlement::Voucher, sig: &Bytes, l: &LeanSettlement::Line, proof: &[FixedBytes<32>]) -> Claim {
        let mut c = Claim::default();
        c.push(v, sig, l, proof);
        c
    }

    /// Adds, for each entry its lines pay that no claim has credited yet, the signed listing this node holds for it:
    /// its own, or the one it fetched the body under (`listing::held_listing`). An entry it holds none for is left as
    /// it is, and a line on it is refused (`UnknownEntry`) like any line the chain won't pay.
    ///
    /// A line pays whoever the chain credits its entry to when it is claimed. So for an entry already credited, the
    /// claim carries the earliest listing of the body this node holds when it comes before the credited one
    /// (`listing::earlier_held`): a copy credited first is moved off in the same call, and the line pays the listing
    /// the chain orders first, never the copy (R2.18). Once the credit is final the chain skips it, and it costs only
    /// its calldata.
    pub(super) async fn showing(mut self, chain: &Chain, p: &impl Provider, d: &Deployment) -> Result<Claim, String> {
        let s = LeanSettlement::new(d.settlement, p);
        let mut seen = std::collections::BTreeSet::new();
        for l in &self.lines {
            if !seen.insert(l.entryId) {
                continue;
            }
            let held = if s.entry(l.entryId).call().await.map_err(|e| e.to_string())?.contributor != Address::ZERO {
                let (_, block, leaf) = super::place_of(chain, l.entryId).await?;
                crate::listing::earlier_held(chain, l.entryId, (block, leaf)).await
            } else {
                crate::listing::held_listing(chain, l.entryId)
            };
            let Some(held) = held else { continue };
            self.shown.push(held.shown()?);
            self.terms.push(Bytes::from(held.listing.terms_bytes()));
        }
        Ok(self)
    }

    fn listings_voucher(v: &LeanSettlement::Voucher) -> ListingsDigest::Voucher {
        ListingsDigest::Voucher { payer: v.payer, agent: v.agent, epoch: v.epoch, cumulative: v.cumulative, lines: v.lines, passedLines: v.passedLines, receiptsRoot: v.receiptsRoot }
    }

    fn listings_line(l: &LeanSettlement::Line) -> ListingsDigest::Line {
        ListingsDigest::Line { index: l.index, entryId: l.entryId, amount: l.amount, passed: l.passed, holders: l.holders.clone(), bounty: l.bounty }
    }

    /// Whether the chain would take it now.
    pub(super) async fn takes<P: Provider + Clone>(&self, p: &P, d: &Deployment) -> bool {
        if self.shown.is_empty() {
            return LeanSettlement::new(d.settlement, p).claimBatch(self.vs.clone(), self.sigs.clone(), self.lines.clone(), self.proofs.clone()).call().await.is_ok();
        }
        let Ok(at) = listings_of(p, d).await else { return false };
        ListingsDigest::new(at, p)
            .showAndClaim(
                self.shown.clone(),
                self.terms.clone(),
                self.vs.iter().map(Self::listings_voucher).collect(),
                self.sigs.clone(),
                self.lines.iter().map(Self::listings_line).collect(),
                self.proofs.clone(),
            )
            .call()
            .await
            .is_ok()
    }

    /// Whether `me` can pay its gas now.
    pub(super) async fn fits<P: Provider + Clone>(&self, p: &P, d: &Deployment, me: Address) -> Result<(), String> {
        if self.shown.is_empty() {
            return can_send(&LeanSettlement::new(d.settlement, p).claimBatch(self.vs.clone(), self.sigs.clone(), self.lines.clone(), self.proofs.clone()), me).await;
        }
        let at = listings_of(p, d).await?;
        let ls = ListingsDigest::new(at, p);
        let call = ls.showAndClaim(
            self.shown.clone(),
            self.terms.clone(),
            self.vs.iter().map(Self::listings_voucher).collect(),
            self.sigs.clone(),
            self.lines.iter().map(Self::listings_line).collect(),
            self.proofs.clone(),
        );
        can_send(&call, me).await
    }

    /// Sends it, signed and paid for by `p`'s key.
    pub(super) async fn send<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(&self, p: &P, d: &Deployment, what: &str) -> Result<String, String> {
        if self.shown.is_empty() {
            let s = LeanSettlement::new(d.settlement, p);
            let call = s.claimBatch(self.vs.clone(), self.sigs.clone(), self.lines.clone(), self.proofs.clone());
            // A claim may swap its withheld half through the pool, the pool's first change in its block.
            let call = match crate::chain::gas::swap_limit(&call).await { Some(g) => call.gas(g), None => call };
            return Ok(send!(call, what));
        }
        let at = listings_of(p, d).await?;
        let ls = ListingsDigest::new(at, p);
        let call = ls.showAndClaim(
            self.shown.clone(),
            self.terms.clone(),
            self.vs.iter().map(Self::listings_voucher).collect(),
            self.sigs.clone(),
            self.lines.iter().map(Self::listings_line).collect(),
            self.proofs.clone(),
        );
        sut_reachable!("a claim showed the signed listing of an entry no claim had credited", &serde_json::json!({ "listings": self.shown.len() }));
        let call = match crate::chain::gas::swap_limit(&call).await { Some(g) => call.gas(g), None => call };
        Ok(send!(call, format!("{what}, showing {} listing{} at its first claim", self.shown.len(), if self.shown.len() == 1 { "" } else { "s" })))
    }
}


/// What a staker signs to link a payer's checks to its stake (`FraudCourt.payerDigest`): the EIP-191 hash of
/// ("unbrowse/check-payer", chain ID, route stakes, staker, payer), made from values the node holds.
pub fn payer_digest(chain_id: u64, stakes: Address, staker: Address, payer: Address) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    let h = keccak256(("unbrowse/check-payer".to_string(), U256::from(chain_id), stakes, staker, payer).abi_encode_params());
    alloy::primitives::eip191_hash_message(h)
}

/// The key the contract marks a claimed line spent under (`spentLine`).
pub fn spent_key(v: &LeanSettlement::Voucher, leaf: FixedBytes<32>) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    keccak256((v.payer, v.agent, v.epoch, leaf).abi_encode_params())
}

/// Whether the contract has line `key` spent at `head`, the head of the operation it is part of (`rpc::Head`), by more
/// than one RPC's word: `None` when no witness stands behind that head. A line is recorded claimed, or let go, only on
/// `Some(true)`: one RPC that says a line is paid, by a receipt it serves or a reading, never makes the node forget a
/// line (R5-CHAIN-1).
pub(crate) async fn spent_at(head: &crate::rpc::Head, p: &impl Provider, settlement: Address, key: FixedBytes<32>) -> Result<Option<bool>, String> {
    head.call(p, settlement, &<LeanSettlement::spentLineCall as alloy::sol_types::SolCall>::new((key,))).await
}

/// The voucher epoch the contract is in at the chain's final block, by more than one RPC's word (`rpc::read_witnessed`):
/// `None` when that can't be witnessed now. A line is let go as past its window only on a witnessed epoch, and every
/// witnessed epoch read is kept as the latest seen (`seen_epoch`).
pub(crate) async fn epoch_witnessed(p: &impl Provider, d: &Deployment) -> Result<Option<u64>, String> {
    match crate::rpc::Head::follow(p).await {
        Ok(head) => epoch_at(&head, p, d).await,
        Err(e) if crate::rpc::halted().is_some() => Err(e),
        Err(_) => Ok(None),
    }
}

/// `epoch_witnessed` at `head`, the head of the operation it is part of (`rpc::Head`). The epoch is what expiries and
/// windows closing are judged by, where a stale head would help an attacker, so it is the later of the two heads'
/// (R10-CHAIN-1): the contract's epoch read at the head both RPCs stand behind, or the epoch at the second RPC's own
/// finalized head (`Head::latest`; the contract's epoch is `block.number / epochBlocks`), whichever is later. The
/// second's head is within `anchor::HEAD_SKEW` of the agreed one, so it can move the epoch on by one at most.
pub(crate) async fn epoch_at(head: &crate::rpc::Head, p: &impl Provider, d: &Deployment) -> Result<Option<u64>, String> {
    let Some(read) = head.call(p, d.settlement, &LeanSettlement::epochCall {}).await? else { return Ok(None) };
    let e = later_epoch(read, head.latest(), d.blocks_per_epoch());
    note_seen_epoch(e);
    Ok(Some(e))
}

/// The rule for `epoch_at`, on plain values: `read` the epoch at the agreed head, `latest` the more advanced of the two
/// finalized heads, `blocks` an epoch's length. Never more than one epoch past `read`.
pub(crate) fn later_epoch(read: u64, latest: Option<u64>, blocks: u64) -> u64 {
    latest.map_or(read, |n| read.max((n / blocks.max(1)).min(read.saturating_add(1))))
}

/// The latest voucher epoch a witness stood behind on this chain (by its folder): a cache of `epoch-floor.json`.
static SEEN_EPOCH: Mutex<Option<(PathBuf, u64)>> = Mutex::new(None);

/// The floor kept on disk (`<chain>/epoch-floor.json`): the highest epoch a witness stood behind on this deployment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EpochFloor {
    pub epoch: u64,
}

fn floor_path() -> PathBuf {
    dir().join("epoch-floor.json")
}

/// Raises the witnessed floor to `e`, never lowers it, and keeps it on disk so it outlasts a restart (R8-CHAIN-2). A
/// floor that can't be written stays raised in memory for this run.
pub(crate) fn note_seen_epoch(e: u64) {
    let mut seen = SEEN_EPOCH.locked();
    let here = dir();
    let before = match seen.as_ref() {
        Some((d, at)) if *d == here => Some(*at),
        _ => read_floor(),
    };
    let at = before.map_or(e, |b| b.max(e));
    *seen = Some((here, at));
    if before != Some(at) {
        let _ = store::write_json(&floor_path(), &unbrowse_files::EPOCH_FLOOR, &EpochFloor { epoch: at });
    }
}

/// Forgets the floor held in memory, as a restart does, for a test.
#[cfg(test)]
pub(crate) fn forget_seen_in_memory() {
    *SEEN_EPOCH.locked() = None;
}

fn read_floor() -> Option<u64> {
    store::read_json_opt::<EpochFloor>(&floor_path(), &unbrowse_files::EPOCH_FLOOR).map(|f| f.epoch)
}

/// The latest voucher epoch a witness stood behind on this chain, kept across restarts (`epoch-floor.json`): what every
/// record kept by the epoch (served notes, spent vouchers, refusals, a tower's lines) is pruned by, and what no voucher
/// may be older than, never the one RPC's word (R7-CHAIN-2, R8-CHAIN-2). It may lag the chain, which only keeps a
/// record longer; it never goes back.
pub fn seen_epoch() -> Option<u64> {
    let mut seen = SEEN_EPOCH.locked();
    let here = dir();
    if let Some((d, at)) = seen.as_ref() {
        if *d == here {
            return Some(*at);
        }
    }
    let at = read_floor()?;
    *seen = Some((here, at));
    Some(at)
}

/// The floor for a decision that serves something (`network::verify_body_voucher`): 0 when none was ever witnessed, and
/// an error, never 0, when `epoch-floor.json` is there and doesn't read, so a lost floor serves nothing old.
pub fn epoch_floor() -> Result<u64, String> {
    let kept = store::read_json_strict::<EpochFloor>(&floor_path(), &unbrowse_files::EPOCH_FLOOR)?.epoch;
    Ok(seen_epoch().unwrap_or(0).max(kept))
}

/// Reads the epoch with a witness now, raising the floor (`seen_epoch`): the epoch read, `None` when no witness stood
/// behind a reading. An error, never ignored, when the read failed for a reason that stops writes (a second RPC that
/// disagrees): a caller deciding something on the chain's epoch refuses then.
pub async fn witness_epoch(chain: &Chain) -> Result<Option<u64>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    epoch_witnessed(&p, &d).await
}

/// `witness_epoch` at `head`, the head of the operation it is part of: a release follows one head and reads every
/// witnessed value of it there (`rpc::Head`).
pub async fn witness_epoch_at(chain: &Chain, head: &crate::rpc::Head) -> Result<Option<u64>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    epoch_at(head, &p, &d).await
}

/// Follows the chain's finalized head once, for an operation that reads several witnessed values (`rpc::Head`).
pub async fn follow_head(chain: &Chain) -> Result<crate::rpc::Head, String> {
    chain.deployed()?;
    crate::rpc::Head::follow(&ProviderBuilder::new().connect_http(url())).await
}

/// Whether `proof` takes `leaf` to `root` in a sorted-pair tree, as OpenZeppelin's `MerkleProof` checks it.
pub fn proves(root: FixedBytes<32>, leaf: FixedBytes<32>, proof: &[FixedBytes<32>]) -> bool {
    let up = proof.iter().fold(leaf, |h, p| {
        if h <= *p { keccak256([h.as_slice(), p.as_slice()].concat()) } else { keccak256([p.as_slice(), h.as_slice()].concat()) }
    });
    up == root
}

pub(super) mod typed {
    alloy::sol! {
        /// The running voucher as EIP-712 types it; the same struct as the contract's `Voucher`.
        struct Voucher { address payer; address agent; uint64 epoch; uint256 cumulative; uint64 lines; uint64 passedLines; bytes32 receiptsRoot; }
    }
}

/// The EIP-712 digest the agent key signs for a running voucher: the contract's `voucherDigest`, computed here.
pub fn voucher_digest(d: &Deployment, v: &LeanSettlement::Voucher) -> FixedBytes<32> {
    use alloy::sol_types::SolStruct;
    typed::Voucher {
        payer: v.payer,
        agent: v.agent,
        epoch: v.epoch,
        cumulative: v.cumulative,
        lines: v.lines,
        passedLines: v.passedLines,
        receiptsRoot: v.receiptsRoot,
    }
    .eip712_signing_hash(&domain(d))
}

/// Sorted-pair Merkle tree over already-hashed leaves (OpenZeppelin's MerkleProof convention). Returns the root
/// and each leaf's proof.
pub(crate) fn merkle(leaves: &[FixedBytes<32>]) -> (FixedBytes<32>, Vec<Vec<FixedBytes<32>>>) {
    let pair = |a: FixedBytes<32>, b: FixedBytes<32>| if a <= b { keccak256([a.as_slice(), b.as_slice()].concat()) } else { keccak256([b.as_slice(), a.as_slice()].concat()) };
    let mut proofs: Vec<Vec<FixedBytes<32>>> = vec![Vec::new(); leaves.len()];
    let mut level: Vec<(FixedBytes<32>, Vec<usize>)> = leaves.iter().enumerate().map(|(i, l)| (*l, vec![i])).collect();
    if level.is_empty() {
        return (FixedBytes::ZERO, proofs);
    }
    while level.len() > 1 {
        let mut next = Vec::new();
        for chunk in level.chunks(2) {
            if let [a, b] = chunk {
                for &i in &a.1 {
                    proofs[i].push(b.0);
                }
                for &i in &b.1 {
                    proofs[i].push(a.0);
                }
                next.push((pair(a.0, b.0), [a.1.clone(), b.1.clone()].concat()));
            } else {
                // An odd node is carried up a level unchanged.
                next.push(chunk[0].clone());
            }
        }
        level = next;
    }
    (level[0].0, proofs)
}

/// An agent's running voucher for an epoch, over every receipt line so far, signed by the agent key; with each
/// line and its proof.
pub struct Running {
    pub voucher: LeanSettlement::Voucher,
    pub sig: Bytes,
    pub lines: Vec<LeanSettlement::Line>,
    pub proofs: Vec<Vec<FixedBytes<32>>>,
}

/// The running voucher over `lines`, unsigned. Its total is every line's own units, failed lines included, so it
/// covers each line it signs, and a failed line past the free-failure cap can be charged (R4.22); a free failure is
/// never charged, because the contract takes a failed line only past the cap. It counts every line and the passed
/// ones (R3.13), the counts the contract judges the cap by (R4.21).
pub fn voucher_over(payer: Address, agent: Address, epoch: u64, lines: &[LeanSettlement::Line], root: FixedBytes<32>) -> LeanSettlement::Voucher {
    let cumulative = lines.iter().fold(U256::ZERO, |t, l| t.saturating_add(l.amount));
    let passed = lines.iter().filter(|l| l.passed).count();
    LeanSettlement::Voucher { payer, agent, epoch, cumulative, lines: lines.len() as u64, passedLines: passed as u64, receiptsRoot: root }
}

/// Signs the agent's running voucher for `epoch`, over the lines written so far: one written since waits for the
/// next voucher. Every line names its holders as it is written; one kept from before names none, as it always did.
pub async fn running_voucher(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64) -> Result<Option<Running>, String> {
    let d = chain.deployed()?;
    let receipts = receipts(agent, epoch)?;
    if receipts.is_empty() {
        return Ok(None);
    }
    let me = payer_of(keys, agent, epoch)?;
    let agent_key = agent_signer(keys, agent)?;
    let lines: Vec<_> = receipts.iter().map(|r| line_of(r, d.usdc_decimals)).collect();
    let (root, proofs) = merkle(&lines.iter().map(line_leaf).collect::<Vec<_>>());
    let voucher = voucher_over(me, agent_key.address(), epoch, &lines, root);
    let sig = agent_key.sign_hash_sync(&voucher_digest(&d, &voucher)).map_err(|e| e.to_string())?;
    Ok(Some(Running { voucher, sig: Bytes::from(sig.as_bytes().to_vec()), lines, proofs }))
}

/// The most lines one claim transaction carries. By `CLAIM_GAS` 40 lines paying one contributor and one server take
/// about 3.1 million gas, well under a block, so a backlog is paid in several transactions rather than never.
pub const CLAIM_BATCH: usize = 40;

/// What a claim transaction takes in gas: once for the call, once more for each line it carries, and once for each
/// wallet it pays. A claim settles each earner once however many of its lines pay that earner (the withheld half of a
/// listing wallet's claim bought through the pool in one swap and staked on the claim's routes, R6.9, the rest vested
/// in one write), and buys the burn share in one
/// swap, so a line in a batch costs a fraction of a claim of one line.
#[derive(Clone, Copy, Debug)]
pub struct ClaimGas {
    pub call: u64,
    pub line: u64,
    pub earner: u64,
}

impl ClaimGas {
    /// The gas a claim of `lines` paying `earners` wallets takes. A claim costs as much paying one wallet as two
    /// (measured: a line naming no server, 314,594 gas, beside 314,665 for one naming one), since every claim also
    /// buys the burn and the withheld share through the pool: it is counted at two at least, so a batch is never sized
    /// for less gas than it takes.
    pub fn of(self, lines: usize, earners: usize) -> u64 {
        self.call.saturating_add(self.line.saturating_mul(lines as u64)).saturating_add(self.earner.saturating_mul(earners.max(2) as u64))
    }
}

/// The node's claim gas model, measured: the receipts' `gasUsed` of claims the node itself sent on local Anvil
/// (`claim_gas_is_a_call_plus_its_lines`, which fails if a claim takes more than this or the model drifts far above
/// it). One contributor that lists, so each claim withholds half of its share, swaps it and stakes it on the route
/// (R6.9, spec §85), and one server, each line counted by the free-failure cap (`FailureCap.count`, which reads both
/// parties' controllers): 377,265 gas for 1 line, 974,489 for 10 and 3,017,835 for 40 (about 68,400 a line past the
/// twentieth). Ten contributors and one server: 2,245,025 for 10 lines, some 141,000 for each wallet past the first two
/// (11 November 2026, with the pool's price window, `UnbPool.WINDOW_BLOCKS`, and the swap's `LowGas` check; the model
/// sits 1.0% to 2.2% above each). An earner's very first claim writes its storage fresh and costs about 320,000
/// more, and its next, the first to renew the stake the first withheld onto its route, about 70,000 more, once each
/// per route; the model leaves those out, and the write's own estimate, checked as it is sent, shrinks a batch that
/// can't pay for them (`claim`). A first claim that shows a listing (`showAndClaim`) costs more again, once a body.
pub const CLAIM_GAS: ClaimGas = ClaimGas { call: 28_000, line: 69_000, earner: 142_000 };

/// The most wallets the lines can pay: each entry's contributor and each server named, counted once each. An entry
/// is counted as a wallet of its own though two may share a contributor, so this is never below the true number.
pub fn earners<'a>(lines: impl IntoIterator<Item = &'a LeanSettlement::Line>) -> usize {
    let (mut entries, mut servers) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for l in lines {
        entries.insert(l.entryId);
        servers.extend(l.holders.iter().copied());
    }
    entries.len() + servers.len()
}

/// The share of what a batch pays its gas may cost before the claim loop sends it, until the owner says otherwise.
pub const CLAIM_GAS_SHARE: f64 = 0.10;

/// How the node sends a stream's claim: now, as the owner asks, or once it is worth sending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClaimWhen {
    /// Every line that can be paid, at once (the owner's `claim_now`).
    Now,
    /// Once the lines are worth their gas: at most this share of what they pay (`claim_due`).
    Worth(f64),
}

/// Whether a stream of `lines` paying `earners` wallets and `pays` USDC in all is sent now, at a gas price of
/// `price` (wei, in the chain's native coin, which on Arc is USDC). Once its gas is at most `share` of what the lines
/// pay; once the lines fill a batch, since more lines would only start another; and whatever they pay once the stream
/// is `closed`, so that no line is lost by waiting.
pub fn claim_due(lines: usize, earners: usize, pays: f64, price: u128, share: f64, closed: bool) -> bool {
    if lines == 0 {
        return false;
    }
    let gas = gas_f(U256::from(price) * U256::from(CLAIM_GAS.of(lines.min(CLAIM_BATCH), earners)));
    closed || lines >= CLAIM_BATCH || gas <= share * pays
}

/// The most lines one claim may carry that `have` (wei) pays for at a gas price of `price`, by `CLAIM_GAS` at twice
/// the price, as each write is checked (`short_of`), up to `CLAIM_BATCH`; `earners(n)` is how many wallets the first
/// `n` lines pay. Zero when it can't pay for one.
pub fn claim_fits(have: U256, price: u128, earners: impl Fn(usize) -> usize) -> usize {
    let at = U256::from(price) * U256::from(2u64);
    (1..=CLAIM_BATCH).rev().find(|&n| at * U256::from(CLAIM_GAS.of(n, earners(n))) <= have).unwrap_or(0)
}

/// The gas the node keeps for its claims, in wei: what a full batch paying one contributor and one server takes at
/// twice the gas price. A deposit never moves it out of the wallet (`deposit`, `top_up`), so the node can always
/// claim what its agents signed; a batch paying more wallets than that is sent in smaller ones.
pub fn claim_reserve(price: u128) -> U256 {
    U256::from(price) * U256::from(CLAIM_GAS.of(CLAIM_BATCH, 2)) * U256::from(2u64)
}

/// How many of `lines` the next claim `p` signs may carry: on a live network, what the signer's gas pays for, so a short balance sends a smaller batch rather than none; an error
/// saying where to get gas when it can't pay for one. The devnet's Anvil tops the signer up, so a full batch there.
pub(super) async fn claim_size(p: &impl Provider, me: Address, _d: &Deployment, lines: &[LeanSettlement::Line]) -> Result<usize, String> {
    let Some(l) = live() else { return Ok(CLAIM_BATCH.min(lines.len())) };
    // The price now, not one held from before: the batch is sized for a write sent now.
    let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
    let have = p.get_balance(me).await.map_err(|e| e.to_string())?;
    let first = |n: usize| earners(&lines[..n.min(lines.len())]);
    match claim_fits(have, price, first).min(lines.len()) {
        0 => Err(needs_gas(l.net, me, have, U256::from(price) * U256::from(CLAIM_GAS.of(1, first(1))) * U256::from(2u64))),
        n => Ok(n),
    }
}

/// The unsettled lines a claim sends: every passed one, and the first `charge` failed ones, the failures past the
/// payer's free-failure cap. Which failures are charged is the payer's to pick: the contract charges only how many are
/// past the cap, whichever they are, so the oldest go.
pub(super) fn chargeable(unsettled: &[Receipt], charge: usize) -> Vec<Receipt> {
    let mut failed = 0;
    unsettled
        .iter()
        .filter(|r| {
            r.passed || {
                failed += 1;
                failed <= charge
            }
        })
        .cloned()
        .collect()
}

/// The free-failure cap's address (`LeanSettlement.failures`).
pub(super) async fn failure_cap(p: &impl Provider, settlement: Address) -> Result<Address, String> {
    LeanSettlement::new(settlement, p).failures().call().await.map_err(|e| e.to_string())
}

/// How many of `v`'s payer's failed lines a claim under `v` may charge now (`FailureCap.chargeableFailures`, at
/// Settlement's `failures()`), counting `v`'s own counts as the claim would.
pub(super) async fn chargeable_failures(p: &impl Provider, settlement: Address, v: &LeanSettlement::Voucher) -> Result<U256, String> {
    let cap = failure_cap(p, settlement).await?;
    FailureCap::new(cap, p).chargeableFailures(v.payer, v.agent, v.epoch, v.lines, v.passedLines).call().await.map_err(|e| e.to_string())
}

/// Whether one more failed line of `payer` in a voucher for `epoch` would be free by the counts claimed so far
/// (`FailureCap.failFree`, R4.21): what a server reads before it releases a body (R7.5).
pub async fn fail_free(chain: &Chain, payer: Address, epoch: u64) -> Result<bool, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let cap = failure_cap(&p, d.settlement).await?;
    FailureCap::new(cap, &p).failFree(payer, epoch).call().await.map_err(|e| e.to_string())
}

/// The lines this node already said the chain won't pay, so each is told once (`claim`).
pub(super) static UNPAYABLE: Mutex<std::collections::BTreeSet<(u32, u64, u64)>> = Mutex::new(std::collections::BTreeSet::new());

/// Signs this epoch's running voucher for an agent and claims every passed line not yet spent, including lines for
/// calls other nodes served: anyone may submit a line, and it pays whom it names. A line its payee already claimed is
/// marked claimed and skipped. Each line is tried alone, and in order the lines must fit together what the deposit,
/// the key's cap for the epoch and the voucher still allow, since a batch is all or nothing: one the chain refuses
/// is left out and told, and one the deposit no longer covers is left for a later try, so neither keeps the others
/// from being paid. The rest go in batches of at most `CLAIM_BATCH`, or fewer when the node's gas pays for fewer
/// (`claim_size`), and a batch the chain would refuse whole is claimed line by line.
///
/// `when` says whether the lines go now (the owner asked) or only once they are worth their gas (`claim_due`): a
/// stream whose epoch is over takes no more lines, so waiting can't make it cheaper, and it is claimed on the first
/// pass after, a whole epoch before its window closes.
pub async fn claim(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64, when: ClaimWhen) -> Result<Option<String>, String> {
    let _claiming = CLAIMING.lock().await;
    let d = chain.deployed()?;
    let unsettled: Vec<Receipt> = receipts(agent, epoch)?.into_iter().filter(|r| !r.claimed).collect();
    if unsettled.is_empty() {
        return Ok(None);
    }
    let Some(run) = running_voucher(chain, keys, agent, epoch).await? else { return Ok(None) };
    let v = &run.voucher;
    // How many failed lines the chain would charge now, counting this voucher's counts: none while the payer is within
    // its cap, so a stream of free failures sends nothing.
    let charge = if unsettled.iter().any(|r| !r.passed) {
        let read = ProviderBuilder::new().connect_http(url());
        usize::try_from(chargeable_failures(&read, d.settlement, v).await?).unwrap_or(usize::MAX)
    } else {
        0
    };
    let open: Vec<Receipt> = chargeable(&unsettled, charge);
    if open.is_empty() {
        return Ok(None);
    }
    if let ClaimWhen::Worth(share) = when {
        let read = ProviderBuilder::new().connect_http(url());
        let now: u64 = LeanSettlement::new(d.settlement, &read).epoch().call().await.map_err(|e| e.to_string())?;
        let price = crate::chain::gas_price(&read).await?;
        let owed: Vec<_> = open.iter().map(|r| line_of(r, d.usdc_decimals)).collect();
        let worth = claim_due(open.len(), earners(&owed), open.iter().map(|r| r.amount).sum(), price, share, epoch < now);
        // Each payee claims its own lines (R3.22): the serving node claims the lines it served as soon as they are
        // worth its gas (`claim_owed`). The payer's claim is the backstop, sent once the stream's window is half over
        // (`backstop_due`), for whatever no payee claimed: the lines that pay a wallet that only earns and has no gas,
        // whose first claim carries its listing (`showAndClaim`, spec §76 item 2), and lines whose receipt never
        // reached their payee.
        let (at, length) = (chain_block(chain).await?, d.blocks_per_epoch());
        let due = worth && backstop_due(epoch, at, length);
        // Passed lines are claimed within their window: the backstop never holds back a stream past half its last epoch.
        sut_always!(due || !backstop_due(epoch, at, length), "a stream past its backstop is never held back for its gas", &serde_json::json!({ "agent": agent, "epoch": epoch, "now": now, "lines": open.len() }));
        if !due {
            sut_reachable!("a payer's claim waited for its payees to claim first", &serde_json::json!({ "agent": agent, "epoch": epoch, "lines": open.len() }));
            return Ok(None);
        }
    }
    let lines: Vec<Receipt> = receipts(agent, epoch)?.into_iter().take(run.lines.len()).collect();
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let (mut todo, mut spent, mut refused, mut unlisted, mut one_rpc) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let picked: std::collections::BTreeSet<u64> = open.iter().map(|r| r.index).collect();
    // Passed lines first, then the failed ones past the cap: a batch takes the voucher's counts on its first line.
    let mut open: Vec<usize> = (0..lines.len()).filter(|&i| !lines[i].claimed && picked.contains(&lines[i].index)).collect();
    open.sort_by_key(|&i| !lines[i].passed);
    let paid = s.claimedOf(v.payer, v.agent, v.epoch).call().await.map_err(|e| e.to_string())?;
    let cap = s.termsFor(v.payer, v.agent, v.epoch).call().await.map_err(|e| e.to_string())?.capPerEpoch;
    // A line draws on the payer's whole deposit.
    let mut room = s.account(v.payer).call().await.map_err(|e| e.to_string())?.balance;
    let mut under_cap = cap.saturating_sub(paid);
    let mut under_voucher = v.cumulative.saturating_sub(paid);
    // One head for the screening below (`rpc::Head`): one `anchor::advance`, every witnessed reading of it there.
    let mut head = crate::rpc::Head::follow(&p).await?;
    for i in open {
        // A long pass follows a new head once this one is past its life (`rpc::HEAD_LIFE`).
        head.renew(&p).await?;
        let l = &run.lines[i];
        let key = spent_key(v, line_leaf(l));
        if s.spentLine(key).call().await.map_err(|e| e.to_string())? {
            // Marked claimed only once the claim that spent it is final, and more than one RPC's word says so. One in a
            // block that isn't final yet (a claim given up on before its block was) is neither marked nor sent again: a
            // later pass marks it, or claims it again if a reorg drops that block. One only the node's one RPC reads as
            // spent is kept owed, as unwitnessed: claimed again on any pass that reads it unspent.
            match spent_at(&head, &p, d.settlement, key).await? {
                Some(true) => spent.push(i),
                Some(false) => {}
                None => {
                    if s.spentLine(key).block(crate::rpc::SETTLED).call().await.map_err(|e| e.to_string())? {
                        one_rpc.push(i);
                    }
                }
            }
        } else if l.amount > room {
            // The deposit may grow again before the window closes: left for a later try.
        } else if l.amount <= under_cap && l.amount <= under_voucher && Claim::one(v, &run.sig, l, &run.proofs[i]).showing(chain, &p, &d).await?.takes(&p, &d).await {
            room -= l.amount;
            under_cap -= l.amount;
            under_voucher -= l.amount;
            todo.push(i);
        } else if l.passed && unshown(chain, &s, &run.lines[i]).await? {
            unlisted.push(i);
        } else if l.passed {
            refused.push(i);
        }
        // A failed line the chain no longer charges (another claim took the payer's excess first) is free: left alone.
    }
    // Only the lines this pass settled change, in the file as it stands now: claimed where more than one RPC's word
    // reads them spent, unwitnessed (and still owed) where only the one RPC does.
    let mark = |settled: &[usize], witnessed: bool| {
        edit_receipts(agent, epoch, |all| {
            mark_lines(all, settled, witnessed);
            Ok(())
        })
    };
    mark(&spent, true)?;
    mark(&one_rpc, false)?;
    // Told of lines newly unwitnessed, not again on every pass that still reads them so.
    let mut unwitnessed = one_rpc.iter().filter(|&&i| !lines[i].unwitnessed).count();
    tell_unpayable(agent, epoch, &refused.iter().map(|&i| &lines[i]).collect::<Vec<_>>(), PAST_THE_CAP);
    tell_unpayable(agent, epoch, &unlisted.iter().map(|&i| &lines[i]).collect::<Vec<_>>(), NO_LISTING);
    let (mut tx, mut claimed, mut total, mut failed) = (None, 0usize, 0.0, None);
    let batch_of = |part: &[usize]| {
        let mut c = Claim::default();
        for &i in part {
            c.push(v, &run.sig, &run.lines[i], &run.proofs[i]);
        }
        c.showing(chain, &p, &d)
    };
    let mut rest = &todo[..];
    while !rest.is_empty() {
        // Sized as each batch goes, from the gas left after the last: by the model, then halved while the batch's own
        // estimate is more than the node can pay.
        let ahead: Vec<_> = rest.iter().map(|&i| run.lines[i].clone()).collect();
        let mut size = match claim_size(&p, me, &d, &ahead).await {
            Ok(n) => n,
            Err(e) => {
                failed.get_or_insert(e);
                break;
            }
        };
        while size > 1 && batch_of(&rest[..size]).await?.fits(&p, &d, me).await.is_err() {
            size /= 2;
        }
        let (batch, after) = rest.split_at(size);
        rest = after;
        let whole: Vec<Vec<usize>> = if batch_of(batch).await?.takes(&p, &d).await { vec![batch.to_vec()] } else { batch.iter().map(|&i| vec![i]).collect() };
        for part in whole {
            let c = batch_of(&part).await?;
            let sent = c.send(&p, &d, if part.len() == 1 { "claiming a line" } else { "claiming" }).await;
            match sent {
                Ok(t) => {
                    // The claim's receipt is the one RPC's word: each line is claimed once the contract reads it spent
                    // by more than that, and unwitnessed until then.
                    let (mut seen, mut unseen) = (Vec::new(), Vec::new());
                    // A head followed after this claim went, once for the lines it paid.
                    let after = crate::rpc::Head::follow(&p).await?;
                    for &i in &part {
                        let key = spent_key(v, line_leaf(&run.lines[i]));
                        if spent_at(&after, &p, d.settlement, key).await? == Some(true) { seen.push(i) } else { unseen.push(i) }
                    }
                    mark(&seen, true)?;
                    mark(&unseen, false)?;
                    unwitnessed += unseen.iter().filter(|&&i| !lines[i].unwitnessed).count();
                    claimed += part.len();
                    total += part.iter().map(|&i| lines[i].amount).sum::<f64>();
                    tx = Some(t);
                }
                // A claim that left the node and may still land says nothing about the line: the next pass reads it.
                Err(e) if part.len() == 1 && !crate::rpc::unsettled(&e) => {
                    tell_unpayable(agent, epoch, &[&lines[part[0]]], PAST_THE_CAP);
                    failed.get_or_insert(e);
                }
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
    }
    if let Some(tx) = &tx {
        store::log_activity(&Activity {
            at: store::now(),
            who: "Node".into(),
            site: "Settlement".into(),
            what: format!("Claimed {claimed} receipt line{}", if claimed == 1 { "" } else { "s" }),
            kind: "claim".into(),
            result: "done".into(),
            ms: None,
            unb: Some(total),
            tx: Some(tx.clone()),
            note: Some(format!("Split on chain (USDC): {}", SPLIT.said())),
        });
    }
    if unwitnessed > 0 {
        tell_unwitnessed(&format!("{unwitnessed} receipt line{} of agent {agent}, epoch {epoch}", if unwitnessed == 1 { "" } else { "s" }));
    }
    match (tx, failed) {
        (None, Some(e)) => Err(e),
        (tx, _) => Ok(tx),
    }
}

/// Records the lines `settled` (by place) as a claim pass found them paid: claimed where more than one RPC's word reads
/// them spent (`witnessed`), and otherwise unwitnessed, which leaves them owed: counted against the deposit, picked by
/// the next claim pass and handed to towers like any unclaimed line (R5-CHAIN-1). A line claimed stays claimed.
pub(crate) fn mark_lines(all: &mut [Receipt], settled: &[usize], witnessed: bool) {
    for &i in settled {
        if let Some(r) = all.get_mut(i) {
            r.claimed |= witnessed;
            r.unwitnessed = !r.claimed;
        }
    }
}

/// What the owner is told of lines claimed on the node's one RPC's word (`what` names them).
pub(crate) const UNWITNESSED: &str = "only this node's one RPC says they are paid, so they are kept as owed and claimed again while their window is open, and nothing forgets them. Name a second RPC run by another operator (check_rpc in Settings) to have them read and settled";

/// Tells the owner that `what` was newly claimed on one RPC's word only (`UNWITNESSED`).
pub(crate) fn tell_unwitnessed(what: &str) {
    store::log_activity(&Activity {
        at: store::now(),
        who: "Node".into(),
        site: "Settlement".into(),
        what: format!("Claimed {what}, unwitnessed"),
        kind: "claim".into(),
        result: "unwitnessed".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("{}: {UNWITNESSED}", what)),
    });
}

/// What the owner is told of a line the chain refuses alone.
const PAST_THE_CAP: &str = "Claiming it alone is refused (past the key's cap or the voucher), so it is left out and every other line is paid";
/// What the owner is told of a line on an entry nothing has shown yet: the cap has nothing to do with it, and it can
/// still be paid.
const NO_LISTING: &str = "The chain has no entry for it yet and this node doesn't hold the signed listing that shows one, so it can't be claimed from here; every other line is paid, and the entry's own node can still show it";

/// Whether line `l` pays an entry the chain doesn't hold, whose listing this node can't show for it (`Claim::showing`).
async fn unshown(chain: &Chain, s: &LeanSettlement::LeanSettlementInstance<impl Provider>, l: &LeanSettlement::Line) -> Result<bool, String> {
    let contributor = s.entry(l.entryId).call().await.map_err(|e| e.to_string())?.contributor;
    Ok(contributor == Address::ZERO && crate::listing::held_listing(chain, l.entryId).is_none())
}

/// What a stream that closed still owes, in USDC: `lines` less what the chain paid under it (`paid`). A tower's claim
/// pays a line this node never saw go, so its own marks alone would call that line lost.
pub fn left_unpaid(lines: &[Receipt], paid: f64) -> f64 {
    (lines.iter().filter(|r| r.passed).map(|r| r.amount).sum::<f64>() - paid).max(0.0)
}

/// Whether a line of voucher epoch `epoch` can no longer be claimed at epoch `now`: its window is `epoch` and `epoch + 1`.
pub fn window_closed(epoch: u64, now: u64) -> bool {
    epoch.saturating_add(1) < now
}

/// The chain's folder and the epoch `tell_lapsed` last looked in: at most once an epoch, as windows close by the epoch.
static LAPSED_AT: Mutex<Option<(PathBuf, u64)>> = Mutex::new(None);

/// Marks the passed lines whose window closed unclaimed, and tells the owner once a stream what they leave unpaid. The
/// claim pass only visits the two epochs still open, so a node that was away through a window would otherwise say
/// nothing of lines that can never be paid. What the chain paid under the stream decides it: a tower may have claimed
/// them all, and then they are marked claimed.
pub async fn tell_lapsed(chain: &Chain, keys: &(dyn KeyStore + Sync), now: u64) -> Result<(), String> {
    let looked = (dir(), now);
    if LAPSED_AT.locked().replace(looked.clone()).as_ref() == Some(&looked) {
        return Ok(());
    }
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let Ok(files) = std::fs::read_dir(dir().join("receipts")) else { return Ok(()) };
    let agents = crate::agents::list();
    for f in files.flatten() {
        let Some((agent, epoch)) = file_stream(&f.file_name().to_string_lossy()).filter(|(_, e)| window_closed(*e, now)) else { continue };
        let lines = receipts(agent, epoch)?;
        // Lines kept unwitnessed are read again: a second RPC named since settles them.
        if !lines.iter().any(|r| r.passed && !r.claimed && !r.lapsed) {
            continue;
        }
        let Some(key) = agents.iter().find(|a| a.index == agent).and_then(|a| a.address.parse::<Address>().ok()) else { continue };
        let payer = payer_of(keys, agent, epoch)?;
        // What the chain paid under the stream decides it, read with a witness (`rpc::read_witnessed`). With none, the
        // one RPC's total is never taken, either way: no line is marked lapsed or paid, each is kept unwitnessed, and
        // the stream is read again an epoch later (R5-CHAIN-1, R6-CHAIN-1).
        let call = LeanSettlement::claimedOfCall { payer, agent: key, epoch_: epoch };
        let paid = match crate::rpc::read_witnessed(&p, d.settlement, alloy::sol_types::SolCall::abi_encode(&call).into()).await? {
            Some(got) => Some(d.usdc_f(<LeanSettlement::claimedOfCall as alloy::sol_types::SolCall>::abi_decode_returns(&got).map_err(|e| e.to_string())?)),
            None => None,
        };
        let unpaid = paid.map(|paid| left_unpaid(&lines, paid));
        edit_receipts(agent, epoch, |all| {
            settle_lapsed(all, unpaid);
            Ok(())
        })?;
        let Some(unpaid) = unpaid else { continue };
        if unpaid > 1e-12 {
            store::log_activity(&Activity {
                at: store::now(),
                who: "Node".into(),
                site: "Settlement".into(),
                what: format!("Receipt lines of epoch {epoch} were never claimed (agent {agent})"),
                kind: "claim".into(),
                result: "failed".into(),
                ms: None,
                unb: Some(unpaid),
                tx: None,
                note: Some("Their claim window closed with neither this node nor a watchtower claiming them, so what they owed the route's contributor, site and server can't be paid now. Nothing was drawn from your deposit for them".into()),
            });
        }
    }
    Ok(())
}

/// Records what a closed stream's passed, unclaimed lines came to, from `unpaid`: what the chain's witnessed total
/// (`claimedOf`) leaves of them unpaid, or `None` when no witness stood behind a reading. Something left unpaid marks
/// them lapsed, nothing left marks them claimed, and no witnessed reading marks neither: they are kept unwitnessed and
/// read again (R6-CHAIN-1).
pub(crate) fn settle_lapsed(all: &mut [Receipt], unpaid: Option<f64>) {
    for r in all.iter_mut().filter(|r| r.passed && !r.claimed) {
        match unpaid {
            Some(u) if u > 1e-12 => r.lapsed = true,
            Some(_) => {
                r.claimed = true;
                r.unwitnessed = false;
            }
            None => r.unwitnessed = true,
        }
    }
}

/// Tells the owner, once a line, that the chain won't pay a line this node signed, and `why`. The other lines are paid
/// without it.
pub(super) fn tell_unpayable(agent: u32, epoch: u64, refused: &[&Receipt], why: &str) {
    let mut told = UNPAYABLE.locked();
    for r in refused {
        if !told.insert((agent, epoch, r.index)) {
            continue;
        }
        store::log_activity(&Activity {
            at: store::now(),
            who: "Node".into(),
            site: "Settlement".into(),
            what: format!("A receipt line the chain won't pay (agent {agent}, epoch {epoch}, line {})", r.index),
            kind: "claim".into(),
            result: "failed".into(),
            ms: None,
            unb: Some(r.amount),
            tx: None,
            note: Some(why.into()),
        });
    }
}
