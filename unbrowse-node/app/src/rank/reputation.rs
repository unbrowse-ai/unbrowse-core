//! Reputation from paid, passed uses (spec §5): which entry of a route is its default, which entries are unverified,
//! and which one gets an exploration pick. Every node computes it itself from the same chain events
//! (`chain::reputation_history`), read up to the chain's final block and counted over closed epochs only, so two nodes
//! that read one chain pick the same default and no node is trusted for a score.
//!
//! This is version 1 of the ranking function (R5.20). Its rules, as properties of the chain's own record:
//!
//! - **A use is a claimed line that passed, paid from a deposit.** Settlement claims only passed lines, each from its
//!   payer's deposit, so every claim on chain is a passed use.
//! - **A payer is linked to a contributor when the contributor reaches it.** That means it is the contributor, or the
//!   payment graph has a path from the contributor to it of at most `LINK_HOPS` edges (R5.18, R6.13). The edges are
//!   what the chain shows. A claimed line runs from its payer to the entry's contributor. USDC sent between two wallets
//!   Settlement knows runs from the sender to the receiver. An agent key runs both ways with each wallet that
//!   authorised it or paid through it. The use being judged runs from the payer to the contributor, the other way, so
//!   paying a stranger never links a payer to it. A contributor's money or keys reaching the payer do.
//! - **A payer's standing is earned only by paying strangers.** Its weight `w(j)` when it pays (R5.2) comes from its
//!   independent lines before that epoch: lines on entries of contributors it isn't linked to. It is zero for a payer
//!   with no record (§5 terms): fewer than `RECORD_LINES` such lines in the `RECORD_WINDOW` epochs before the use's
//!   epoch (`refund.min_lines`, `refund.window`; the old site and age counts were retired by spec §70). Otherwise it is
//!   the geometric mean of `x / (x + h)` over three things: the payer's age in epochs (h `AGE_HALF`), its spend in USDC
//!   (h `SPEND_HALF`) and its spread, the distinct routes and sites it paid for (h `SPREAD_HALF`). Each is increasing,
//!   and each must be there for any weight; `g`'s shape is the client's default while `rating.payer_weight` is OPEN. A
//!   ring that pays only itself earns no standing.
//! - **A passed use counts in shared reputation from any payer with standing** (R5.3), weighted by `w(j)`, unless the
//!   payer is serving a canary penalty or the line was a canary. Those sums are the entry's `P`, its pass rate and the
//!   incumbent default's evidence. **Switch evidence** (R5.18) is the same uses less those by payers linked to the
//!   entry's contributor: a challenger's `P_c` and `F_c`, and its counted uses. An entry with fewer than
//!   `UNVERIFIED_USES` counted uses is unverified (R3.36).
//! - **A failure counts only from a verified person** (R1.33, R5.4), at most once per person per route per epoch,
//!   weighted the same way, and in switch evidence only from one not linked to the contributor. No proof of
//!   personhood is chosen yet (R1.34), so the hook (`Personhood`) verifies nobody, and failures reach shared reputation
//!   from nobody. A failure this node saw demotes the entry in this node only, for `LOCAL_DEMOTION` (`Demoted`).
//! - **The pass rate** is `θ̂ = (a₀ + P) / (a₀ + b₀ + P + F)` (R5.16), with `P` and `F` each use's weight, decayed by
//!   `δ` per epoch (`decay`, a half-life of `HALF_LIFE` epochs). Volume enters only as evidence, never as a term.
//! - **The default** is a route's earliest live listing until a challenger shows `P(θ_c − θ_i > SWITCH_MARGIN) ≥
//!   SWITCH_CONFIDENCE` under the Beta posteriors, tested at every epoch (R5.17): any live entry may challenge, with no
//!   evidence floor, since the posterior already shrinks thin evidence. Ties keep the earlier listing. An entry that
//!   stops being live loses the default to the live entry with the best switch evidence, the earlier listing on a tie.
//! - **Exploration**: `EXPLORATION_SHARE` of read picks go to an unverified entry, chosen in proportion to its
//!   contributor's travelling pass rate (R3.4, R5.5): only uses on domains whose escrow a wallet other than the
//!   contributor claimed travel; uses on the contributor's own domain lift only its entries there, and uses on a
//!   domain nobody claimed count for nobody.
//! - **Canaries** are the disclosed operator's test calls (R5.8 to R5.10). A revealed set counts once its epoch has
//!   closed, when the operator committed to it first. A payer that passed a known-bad canary or failed a known-good one
//!   has no standing for `CANARY_PENALTY` epochs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::Duration;

use alloy::primitives::{keccak256, Address, B256};

/// The ranking function's version (R5.20): two clients on the same version, reading the same chain, pick the same
/// default.
pub const VERSION: u32 = 1;
/// The Beta prior of the pass rate (R5.16, `ranking.prior_a`, `ranking.prior_b`).
pub const PRIOR_A: f64 = 2.0;
pub const PRIOR_B: f64 = 2.0;
/// What a challenger's pass rate must beat the default's by, and how sure the test must be (R5.17,
/// `ranking.switch_margin`, `ranking.switch_confidence`).
pub const SWITCH_MARGIN: f64 = 0.02;
pub const SWITCH_CONFIDENCE: f64 = 0.95;
/// How far along the payment graph a contributor's reach links a payer to it (R5.18, `ranking.link_hops`).
pub const LINK_HOPS: usize = 2;
/// Counted uses below which an entry is unverified (R3.36, `ranking.unverified_uses`).
pub const UNVERIFIED_USES: u64 = 30;
/// The share of read picks that go to an unverified entry (R3.4, `ranking.exploration_share`).
pub const EXPLORATION_SHARE: f64 = 0.05;
/// Epochs over which a use's weight halves (`rating.decay`: δ = 0.5^(1/7) ≈ 0.906 an epoch).
pub const HALF_LIFE: f64 = 7.0;
/// A payer with a record (§5 terms): at least `RECORD_LINES` paid lines over the last `RECORD_WINDOW` epochs
/// (`refund.min_lines`, `refund.window`).
pub const RECORD_LINES: u64 = 20;
pub const RECORD_WINDOW: u64 = 30;
/// Where each part of a payer's standing reaches half (`rating.payer_weight`): age in epochs, spend in USDC, spread in
/// distinct routes and sites paid for (R5.2).
pub const AGE_HALF: f64 = 7.0;
pub const SPEND_HALF: f64 = 0.5;
pub const SPREAD_HALF: f64 = 5.0;
/// Epochs a payer that misreported a canary has no standing (R5.10, `rating.canary_penalty`): the refund window.
pub const CANARY_PENALTY: u64 = 30;
/// Failures that count per verified person per route per epoch (R5.4, `rating.complaints_per_day`).
pub const COMPLAINTS_PER_DAY: usize = 1;
/// How long a failure that doesn't count in shared reputation demotes an entry in this node (`rating.local_demotion`).
pub const LOCAL_DEMOTION: Duration = Duration::from_secs(2 * 3600);
// One complaint per person per route per epoch is what `standings` keeps (`complained`).
const _: () = assert!(COMPLAINTS_PER_DAY == 1);
/// Cells of the grid the switch test integrates over: the margin is a whole number of them.
const GRID: usize = 5000;

/// δ: what a use's weight is multiplied by each epoch.
pub fn decay() -> f64 {
    0.5f64.powf(1.0 / HALF_LIFE)
}

/// What the chain shows about entries and their uses: the input every node reads the same way.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub entries: Vec<Listed>,
    pub uses: Vec<Use>,
    pub links: Vec<Link>,
    /// Failed uses the chain shows: failed lines claimed past their payer's free-failure cap (R4.22), which a claim
    /// marks failed. A failed line within the cap is never claimed, so it never reaches the chain.
    pub failures: Vec<Failure>,
    /// The disclosed canary operator (R5.9): the platform.
    pub canary_operator: Option<Address>,
    pub canary_commitments: Vec<CanaryCommitment>,
    pub canary_reveals: Vec<CanaryReveal>,
    /// Each site whose domain's escrow was claimed (`Domains.EscrowClaimed`), and the wallet that claimed it: what
    /// decides where a contributor's reputation travels (R5.5). A site missing here is unclaimed.
    pub escrow_claimed: HashMap<String, Address>,
}

/// An entry as its listing put it on the chain.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: B256,
    pub contributor: Address,
    /// The registrable site its domain is on. With what it does, it names the route it is an entry of.
    pub site: String,
    /// What it does, in its contributor's words.
    pub what: String,
    /// Its contributor's fee, in USDC.
    pub fee: f64,
    /// Where its listing sits on the chain: its block, then its log's place in the block. On a tie, the earlier
    /// listing keeps the default (R5.17).
    pub listed_at: (u64, u64),
    pub listed_epoch: u64,
    /// The epoch it stopped being live in (delisted, or its contributor left), if it has.
    pub ended_epoch: Option<u64>,
}

/// A claimed line: a passed use, paid from the payer's deposit.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub entry: B256,
    pub payer: Address,
    /// The agent key that signed the line's voucher.
    pub agent: Address,
    /// What it paid, in USDC.
    pub amount: f64,
    pub epoch: u64,
}

/// An edge of the payment graph that isn't a use.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// USDC sent from one wallet Settlement knows to another.
    Sent { from: Address, to: Address },
    /// An agent key a wallet authorised: the key is the wallet's.
    Key { wallet: Address, agent: Address },
}

/// A payer's report that a use of an entry failed.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub entry: B256,
    pub payer: Address,
    pub epoch: u64,
}

/// The canary operator's commitment to an epoch's canary set, made before the epoch (R5.8).
#[derive(Clone, Debug, PartialEq)]
pub struct CanaryCommitment {
    pub epoch: u64,
    pub by: Address,
    pub hash: B256,
}

/// An epoch's canary set, revealed after the epoch closed.
#[derive(Clone, Debug, PartialEq)]
pub struct CanaryReveal {
    pub epoch: u64,
    pub by: Address,
    pub salt: B256,
    pub canaries: Vec<Canary>,
}

/// One canary: a fetch of a public route whose answer was known good or known bad, and what its payer reported.
#[derive(Clone, Debug, PartialEq)]
pub struct Canary {
    pub entry: B256,
    pub payer: Address,
    pub good: bool,
    pub passed: bool,
}

impl CanaryReveal {
    /// The hash the operator commits to before the epoch: Keccak-256 over the epoch (8 bytes, big-endian), the salt,
    /// then each canary's entry, payer, and known-good and passed bytes, in order.
    pub fn commitment(&self) -> B256 {
        let mut b = Vec::with_capacity(40 + self.canaries.len() * 54);
        b.extend_from_slice(&self.epoch.to_be_bytes());
        b.extend_from_slice(self.salt.as_slice());
        for c in &self.canaries {
            b.extend_from_slice(c.entry.as_slice());
            b.extend_from_slice(c.payer.as_slice());
            b.push(c.good as u8);
            b.push(c.passed as u8);
        }
        keccak256(b)
    }
}

impl Canary {
    /// Whether the payer reported it wrong: passed a known-bad answer, or failed a known-good one.
    pub fn misreported(&self) -> bool {
        self.good != self.passed
    }
}

/// Which payers are verified persons (R1.33). Which proofs count, and how a person is bound to a wallet, are OPEN
/// (R1.34): this is where they plug in.
pub trait Personhood {
    fn verified(&self, payer: Address) -> bool;
}

/// No proof of personhood is chosen yet: nobody is verified, so failures reach shared reputation from nobody.
pub struct NoProofYet;

impl Personhood for NoProofYet {
    fn verified(&self, _: Address) -> bool {
        false
    }
}

/// One entry's standing among its route's entries.
#[derive(Clone, Debug, PartialEq)]
pub struct Standing {
    pub entry: B256,
    pub contributor: Address,
    pub fee: f64,
    pub live: bool,
    pub counted_uses: u64,
    /// The decayed, weighted passes and failures (`P`, `F`).
    pub passes: f64,
    pub fails: f64,
    /// `θ̂`.
    pub pass_rate: f64,
    pub default: bool,
    pub unverified: bool,
    pub listed_at: (u64, u64),
}

/// A route's entries, the default first.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub site: String,
    pub what: String,
    pub default: Option<B256>,
    pub entries: Vec<Standing>,
}

/// Every route's standings at one epoch.
#[derive(Clone, Debug, Default)]
pub struct Standings {
    pub epoch: u64,
    pub routes: Vec<Route>,
    by_entry: HashMap<B256, (usize, usize)>,
    /// Each contributor's pooled passes and failures that may lift its entries (R5.5).
    contributors: HashMap<Address, Pooled>,
}

/// A contributor's reputation as it travels (R5.5): passes and failures on domains whose escrow another wallet
/// claimed, which lift its entries anywhere, and those on domains it claimed itself, which lift only its entries
/// there. Uses on a domain nobody claimed are in neither.
#[derive(Clone, Debug, Default)]
struct Pooled {
    travels: (f64, f64),
    own: HashMap<String, (f64, f64)>,
}

impl Standings {
    pub fn of(&self, entry: B256) -> Option<&Standing> {
        self.by_entry.get(&entry).map(|&(r, i)| &self.routes[r].entries[i])
    }

    /// Which route an entry is of, among `routes`, and its place in that route's order.
    pub fn place(&self, entry: B256) -> Option<(usize, usize)> {
        self.by_entry.get(&entry).copied()
    }

    #[cfg(test)]
    pub fn route_of(&self, entry: B256) -> Option<&Route> {
        self.by_entry.get(&entry).map(|&(r, _)| &self.routes[r])
    }

    /// Contributor `a`'s pass rate for an entry on `site` (R5.5): its passes and failures on domains whose escrow
    /// another wallet claimed, with those on `site` too when `a` claimed `site` itself. The prior's mean for one with
    /// no such evidence, so a new contributor still gets explored.
    pub fn contributor_rate(&self, a: Address, site: &str) -> f64 {
        let Some(c) = self.contributors.get(&a) else { return rate(0.0, 0.0) };
        let (p, f) = c.travels;
        let (op, of) = c.own.get(&site.to_lowercase()).copied().unwrap_or_default();
        rate(p + op, f + of)
    }
}

/// `θ̂` for `p` passes and `f` failures (R5.16): the Beta posterior's mean.
pub fn rate(p: f64, f: f64) -> f64 {
    (PRIOR_A + p) / (PRIOR_A + PRIOR_B + p + f)
}

/// `P(θ_c − θ_i > SWITCH_MARGIN)` for a challenger with passes and failures `c` against an incumbent with `i`, under
/// their Beta posteriors (R5.17). It integrates over a fixed grid, so every client gets the same number.
pub fn beats(c: (f64, f64), i: (f64, f64)) -> f64 {
    let m = (SWITCH_MARGIN * GRID as f64).round() as usize;
    let (pc, pi) = (mass(c), mass(i));
    let (mut below, mut total) = (0.0, 0.0);
    for k in m..GRID {
        let j = k - m;
        total += pc[k] * (below + 0.5 * pi[j]);
        below += pi[j];
    }
    total.clamp(0.0, 1.0)
}

/// The posterior's mass in each grid cell, summing to 1.
fn mass((p, f): (f64, f64)) -> Vec<f64> {
    let (a, b) = (PRIOR_A + p, PRIOR_B + f);
    let logs: Vec<f64> = (0..GRID)
        .map(|k| {
            let x = (k as f64 + 0.5) / GRID as f64;
            (a - 1.0) * x.ln() + (b - 1.0) * (1.0 - x).ln()
        })
        .collect();
    let top = logs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let cells: Vec<f64> = logs.iter().map(|l| (l - top).exp()).collect();
    let sum: f64 = cells.iter().sum();
    cells.into_iter().map(|c| c / sum).collect()
}

/// The route an entry is an entry of: its site and the words of what it does, in any order and case, as a goal
/// finds it (`unbrowse_learn::goal::words`).
fn route_key(site: &str, what: &str) -> (String, BTreeSet<String>) {
    (site.to_lowercase(), unbrowse_learn::goal::words(what))
}

/// The route `e` is an entry of. The chain keeps a hash of a site and none of the words, so an entry whose listing this
/// node hasn't read has neither here (`chain::reputation_history`): it stands alone until it does, or every such entry,
/// on every site, would be one route with one default.
fn route_of_entry(e: &Listed) -> (String, BTreeSet<String>) {
    match e.site.is_empty() && e.what.is_empty() {
        true => (String::new(), BTreeSet::from([format!("{:#x}", e.id)])),
        false => route_key(&e.site, &e.what),
    }
}

/// The payment graph: who each wallet reaches in one edge.
struct Graph(HashMap<Address, Vec<Address>>);

impl Graph {
    fn of(h: &History, contributor_of: &HashMap<B256, Address>) -> Graph {
        let mut out: HashMap<Address, BTreeSet<Address>> = HashMap::new();
        let mut edge = |a: Address, b: Address| {
            if a != b {
                out.entry(a).or_default().insert(b);
            }
        };
        for u in &h.uses {
            if let Some(&c) = contributor_of.get(&u.entry) {
                edge(u.payer, c);
            }
            edge(u.payer, u.agent);
            edge(u.agent, u.payer);
        }
        for l in &h.links {
            match *l {
                Link::Sent { from, to } => edge(from, to),
                Link::Key { wallet, agent } => {
                    edge(wallet, agent);
                    edge(agent, wallet);
                }
            }
        }
        Graph(out.into_iter().map(|(a, b)| (a, b.into_iter().collect())).collect())
    }

    /// Every wallet `from` reaches in at most `hops` edges, itself among them.
    fn within(&self, from: Address, hops: usize) -> HashSet<Address> {
        let mut seen = HashSet::from([from]);
        let mut queue = VecDeque::from([(from, 0)]);
        while let Some((a, d)) = queue.pop_front() {
            if d == hops {
                continue;
            }
            for &b in self.0.get(&a).into_iter().flatten() {
                if seen.insert(b) {
                    queue.push_back((b, d + 1));
                }
            }
        }
        seen
    }
}

/// Who each contributor reaches, worked out once per contributor.
struct Links {
    graph: Graph,
    near: HashMap<Address, HashSet<Address>>,
}

impl Links {
    fn linked(&mut self, payer: Address, contributor: Address) -> bool {
        let graph = &self.graph;
        self.near.entry(contributor).or_insert_with(|| graph.within(contributor, LINK_HOPS)).contains(&payer)
    }
}

/// A payer's independent lines so far.
#[derive(Default)]
struct Record {
    /// Lines by the epoch they were paid in: a record counts only the last `RECORD_WINDOW` epochs.
    lines: BTreeMap<u64, u64>,
    spend: f64,
    /// The distinct sites and routes it paid for (R5.2's spread).
    sites: HashSet<String>,
    routes: HashSet<usize>,
    first: Option<u64>,
}

impl Record {
    /// Whether the payer has a record at `epoch` (§5 terms): at least `RECORD_LINES` lines in the `RECORD_WINDOW`
    /// epochs before it.
    fn has_record(&self, epoch: u64) -> bool {
        self.lines.range(epoch.saturating_sub(RECORD_WINDOW)..epoch).map(|(_, n)| n).sum::<u64>() >= RECORD_LINES
    }

    /// `w(j)` at `epoch` (R5.2): zero without a record, else the geometric mean of its age, spend and spread (distinct
    /// routes and sites paid for), each as `x / (x + h)`.
    fn weight(&self, epoch: u64) -> f64 {
        let Some(first) = self.first else { return 0.0 };
        if !self.has_record(epoch) {
            return 0.0;
        }
        let age = epoch.saturating_sub(first);
        let spread = (self.routes.len() + self.sites.len()) as f64;
        let s = |x: f64, h: f64| x / (x + h);
        (s(age as f64, AGE_HALF) * s(self.spend, SPEND_HALF) * s(spread, SPREAD_HALF)).cbrt()
    }
}

/// Every route's standings at epoch `now`, from history `h`, with `people` saying who is a verified person.
pub fn standings(h: &History, now: u64, people: &dyn Personhood) -> Standings {
    let entries = &h.entries;
    let index: HashMap<B256, usize> = entries.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let contributor_of: HashMap<B256, Address> = entries.iter().map(|e| (e.id, e.contributor)).collect();
    let mut links = Links { graph: Graph::of(h, &contributor_of), near: HashMap::new() };

    // Canary sets count once their epoch has closed, from the disclosed operator, matching the first commitment it
    // made for that epoch.
    let mut committed: BTreeMap<u64, B256> = BTreeMap::new();
    for c in &h.canary_commitments {
        if Some(c.by) == h.canary_operator {
            committed.entry(c.epoch).or_insert(c.hash);
        }
    }
    let mut canary_lines: HashSet<(Address, B256, u64)> = HashSet::new();
    let mut misreported: HashMap<Address, Vec<u64>> = HashMap::new();
    let mut revealed: HashSet<u64> = HashSet::new();
    for r in &h.canary_reveals {
        let counts = Some(r.by) == h.canary_operator && r.epoch < now && committed.get(&r.epoch) == Some(&r.commitment());
        if !counts || !revealed.insert(r.epoch) {
            continue;
        }
        for c in &r.canaries {
            canary_lines.insert((c.payer, c.entry, r.epoch));
            if c.misreported() {
                misreported.entry(c.payer).or_default().push(r.epoch);
            }
        }
    }
    let penalised = |payer: Address, epoch: u64| misreported.get(&payer).is_some_and(|at| at.iter().any(|&m| m <= epoch && epoch < m + CANARY_PENALTY));

    // The routes: entries grouped by site and the words of what they do, in listing order.
    let mut keys: Vec<(String, BTreeSet<String>)> = Vec::new();
    let mut members: Vec<Vec<usize>> = Vec::new();
    let mut route_of = vec![0usize; entries.len()];
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| (entries[i].listed_at, entries[i].id));
    for &i in &order {
        let key = route_of_entry(&entries[i]);
        let r = match keys.iter().position(|k| *k == key) {
            Some(r) => r,
            None => {
                keys.push(key);
                members.push(Vec::new());
                keys.len() - 1
            }
        };
        members[r].push(i);
        route_of[i] = r;
    }

    // The evidence, epoch by epoch, in one order whatever order the chain's logs came in: the weights and sums are the
    // same on every node.
    let mut uses: Vec<&Use> = h.uses.iter().filter(|u| index.contains_key(&u.entry)).collect();
    uses.sort_by(|a, b| (a.epoch, a.entry, a.payer, a.agent).cmp(&(b.epoch, b.entry, b.payer, b.agent)).then(a.amount.total_cmp(&b.amount)));
    let mut failures: Vec<&Failure> = h.failures.iter().filter(|f| index.contains_key(&f.entry)).collect();
    failures.sort_by_key(|f| (f.epoch, f.entry, f.payer));
    let mut records: HashMap<Address, Record> = HashMap::new();
    // epoch => (entry, weight, whether its payer isn't linked to the entry's contributor) for each use that counts in
    // shared reputation (R5.3), and for each failure that does (R5.4). The unlinked ones are also switch evidence
    // (R5.18).
    let mut passes_in: BTreeMap<u64, Vec<(usize, f64, bool)>> = BTreeMap::new();
    let mut fails_in: BTreeMap<u64, Vec<(usize, f64, bool)>> = BTreeMap::new();
    let (mut u, mut f) = (0, 0);
    let mut complained: HashSet<(Address, usize, u64)> = HashSet::new();
    while u < uses.len() || f < failures.len() {
        let epoch = match (uses.get(u), failures.get(f)) {
            (Some(a), Some(b)) => a.epoch.min(b.epoch),
            (Some(a), None) => a.epoch,
            (None, Some(b)) => b.epoch,
            (None, None) => break,
        };
        // Weights come from the record before this epoch; this epoch's lines join the record after.
        let mut joining = Vec::new();
        while let Some(x) = uses.get(u).filter(|x| x.epoch == epoch) {
            let i = index[&x.entry];
            let independent = !links.linked(x.payer, entries[i].contributor);
            let w = records.get(&x.payer).map_or(0.0, |r| r.weight(epoch));
            let canary = canary_lines.contains(&(x.payer, x.entry, epoch));
            if w > 0.0 && !canary && !penalised(x.payer, epoch) {
                passes_in.entry(epoch).or_default().push((i, w, independent));
            }
            if independent && !canary {
                joining.push((x.payer, x.amount, entries[i].site.clone(), route_of[i]));
            }
            u += 1;
        }
        while let Some(x) = failures.get(f).filter(|x| x.epoch == epoch) {
            let i = index[&x.entry];
            let w = records.get(&x.payer).map_or(0.0, |r| r.weight(epoch));
            let counts = people.verified(x.payer) && w > 0.0 && !penalised(x.payer, epoch) && complained.insert((x.payer, route_of[i], epoch));
            if counts {
                let independent = !links.linked(x.payer, entries[i].contributor);
                fails_in.entry(epoch).or_default().push((i, w, independent));
            }
            f += 1;
        }
        for (payer, amount, site, route) in joining {
            let r = records.entry(payer).or_default();
            *r.lines.entry(epoch).or_default() += 1;
            r.spend += amount;
            r.sites.insert(site);
            r.routes.insert(route);
            r.first.get_or_insert(epoch);
        }
    }

    // Replayed epoch by epoch, so the default's history is the chain's, not this node's: each epoch the evidence of
    // the one before it enters, decayed with the rest, and the default is tested.
    let delta = decay();
    let n = entries.len();
    // Shared reputation from every payer (R5.3), and the switch evidence from payers not linked to the contributor
    // (R5.18), with the uses it counts (R3.36).
    let (mut p, mut fl) = (vec![0.0f64; n], vec![0.0f64; n]);
    let (mut pu, mut fu, mut counted) = (vec![0.0f64; n], vec![0.0f64; n], vec![0u64; n]);
    let mut default: Vec<Option<usize>> = vec![None; keys.len()];
    let start = entries.iter().map(|e| e.listed_epoch).chain(uses.iter().map(|u| u.epoch)).chain(failures.iter().map(|f| f.epoch)).min();
    let live_at = |i: usize, e: u64| entries[i].listed_epoch <= e && entries[i].ended_epoch.is_none_or(|x| e < x);
    if let Some(start) = start.filter(|&s| s <= now) {
        for e in start..=now {
            for x in p.iter_mut().chain(fl.iter_mut()).chain(pu.iter_mut()).chain(fu.iter_mut()) {
                *x *= delta;
            }
            if let Some(closed) = e.checked_sub(1) {
                for &(i, w, unlinked) in passes_in.get(&closed).into_iter().flatten() {
                    p[i] += w;
                    if unlinked {
                        pu[i] += w;
                        counted[i] += 1;
                    }
                }
                for &(i, w, unlinked) in fails_in.get(&closed).into_iter().flatten() {
                    fl[i] += w;
                    if unlinked {
                        fu[i] += w;
                    }
                }
            }
            for (r, d) in default.iter_mut().enumerate() {
                let live: Vec<usize> = members[r].iter().copied().filter(|&i| live_at(i, e)).collect();
                *d = next_default(*d, &live, (&p, &fl), (&pu, &fu));
            }
        }
    }

    // Where each contributor's reputation travels (R5.5): from a domain another wallet claimed, to its entries on
    // every site; from its own domain, to its entries there only; from an unclaimed domain, nowhere.
    let mut contributors: HashMap<Address, Pooled> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let site = e.site.to_lowercase();
        let Some(&claimant) = h.escrow_claimed.get(&site) else { continue };
        let c = contributors.entry(e.contributor).or_default();
        let into = if claimant == e.contributor { c.own.entry(site).or_default() } else { &mut c.travels };
        into.0 += p[i];
        into.1 += fl[i];
    }
    let mut routes = Vec::with_capacity(keys.len());
    let mut by_entry = HashMap::new();
    for (r, key) in keys.iter().enumerate() {
        let mut standing: Vec<Standing> = members[r]
            .iter()
            .map(|&i| {
                let e = &entries[i];
                Standing {
                    entry: e.id,
                    contributor: e.contributor,
                    fee: e.fee,
                    live: live_at(i, now),
                    counted_uses: counted[i],
                    passes: p[i],
                    fails: fl[i],
                    pass_rate: rate(p[i], fl[i]),
                    default: default[r] == Some(i),
                    unverified: counted[i] < UNVERIFIED_USES,
                    listed_at: e.listed_at,
                }
            })
            .collect();
        standing.sort_by(shown_order);
        for (k, s) in standing.iter().enumerate() {
            by_entry.insert(s.entry, (r, k));
        }
        let first = &entries[members[r][0]];
        routes.push(Route { site: key.0.clone(), what: first.what.clone(), default: default[r].map(|i| entries[i].id), entries: standing });
    }
    Standings { epoch: now, routes, by_entry, contributors }
}

/// The order a route's entries are shown and tried in: the default, then the live ones, then by pass rate, counted
/// uses, fee and listing.
fn shown_order(a: &Standing, b: &Standing) -> std::cmp::Ordering {
    b.default
        .cmp(&a.default)
        .then(b.live.cmp(&a.live))
        .then(b.pass_rate.total_cmp(&a.pass_rate))
        .then(b.counted_uses.cmp(&a.counted_uses))
        .then(a.fee.total_cmp(&b.fee))
        .then(a.listed_at.cmp(&b.listed_at))
}

/// The default after one epoch's test (R5.17), given the route's live entries in listing order, each entry's shared
/// evidence `all` (R5.3) and its switch evidence `unlinked` (R5.18). Any live entry may challenge: the incumbent keeps
/// the default unless a challenger's switch evidence beats the incumbent's evidence by the margin at the test's
/// confidence, and the most confident such challenger takes it. With no live incumbent (a new route, or a default that
/// stopped being live), the live entry with the best switch evidence takes it, the earlier listing on a tie, so a new
/// route's default is its earliest listing.
fn next_default(incumbent: Option<usize>, live: &[usize], all: (&[f64], &[f64]), unlinked: (&[f64], &[f64])) -> Option<usize> {
    let (pa, fa) = all;
    let (pu, fu) = unlinked;
    let best_by_rate = || live.iter().copied().fold(None, |best: Option<usize>, i| match best {
        Some(b) if rate(pu[b], fu[b]) >= rate(pu[i], fu[i]) => Some(b),
        _ => Some(i),
    });
    let Some(i) = incumbent.filter(|i| live.contains(i)) else { return best_by_rate() };
    let held = (pa[i], fa[i]);
    let mut winner: Option<(usize, f64)> = None;
    for &c in live {
        // A challenger whose pass rate isn't above the default's can't be ahead of it by the margin.
        if c == i || rate(pu[c], fu[c]) <= rate(held.0, held.1) {
            continue;
        }
        let sure = beats((pu[c], fu[c]), held);
        if sure >= SWITCH_CONFIDENCE && winner.is_none_or(|(_, w)| sure > w) {
            winner = Some((c, sure));
        }
    }
    Some(winner.map_or(i, |(c, _)| c))
}

/// A candidate's order in a pick, and whether an exploration pick put an unverified entry first.
pub struct Pick<T> {
    pub order: Vec<T>,
    pub explored: Option<B256>,
}

/// How a candidate is known to a pick: its entry, its contributor, the registrable site it is on, and its fee.
pub struct Candidate {
    pub entry: B256,
    pub contributor: Address,
    pub site: String,
    pub fee: f64,
}

/// The order to try `found` in for one goal (R3.4, R3.8, R5.4): the route's default first, then the rest as they're
/// shown. For a goal that only reads, `draws.0` below `EXPLORATION_SHARE` puts one unverified entry first instead,
/// chosen by `draws.1` in proportion to its contributor's pass rate for its site (R5.5, `contributor_rate`), when there
/// is a verified entry to explore away from. An entry demoted here (`demoted`) goes last, whatever it is. An entry the chain doesn't show yet is
/// unverified, with no evidence.
pub fn order<T>(s: &Standings, found: Vec<T>, of: impl Fn(&T) -> Candidate, reads: bool, draws: (f64, f64), demoted: impl Fn(B256) -> bool) -> Pick<T> {
    let standing = |c: &Candidate| {
        s.of(c.entry).cloned().unwrap_or(Standing {
            entry: c.entry,
            contributor: c.contributor,
            fee: c.fee,
            live: true,
            counted_uses: 0,
            passes: 0.0,
            fails: 0.0,
            pass_rate: rate(0.0, 0.0),
            default: false,
            unverified: true,
            listed_at: (u64::MAX, u64::MAX),
        })
    };
    let mut ranked: Vec<(Standing, String, T)> = found
        .into_iter()
        .map(|t| {
            let c = of(&t);
            let mut st = standing(&c);
            // The fee a candidate is offered at now is the one it costs.
            st.fee = c.fee;
            (st, c.site, t)
        })
        .collect();
    ranked.sort_by(|a, b| shown_order(&a.0, &b.0));
    let mut explored = None;
    let some_verified = ranked.iter().any(|(st, _, _)| !st.unverified);
    let unverified: Vec<usize> = (0..ranked.len()).filter(|&k| ranked[k].0.unverified).collect();
    if reads && draws.0 < EXPLORATION_SHARE && some_verified && !unverified.is_empty() {
        let weights: Vec<f64> = unverified.iter().map(|&k| s.contributor_rate(ranked[k].0.contributor, &ranked[k].1)).collect();
        let total: f64 = weights.iter().sum();
        let mut at = draws.1.clamp(0.0, 1.0) * total;
        let mut chosen = *unverified.last().unwrap();
        for (k, w) in unverified.iter().zip(&weights) {
            if at < *w {
                chosen = *k;
                break;
            }
            at -= w;
        }
        let picked = ranked.remove(chosen);
        explored = Some(picked.0.entry);
        ranked.insert(0, picked);
    }
    let (fresh, failed): (Vec<_>, Vec<_>) = ranked.into_iter().partition(|(st, _, _)| !demoted(st.entry));
    if explored.is_some_and(&demoted) {
        explored = None;
    }
    Pick { order: fresh.into_iter().chain(failed).map(|(_, _, t)| t).collect(), explored }
}

/// Two numbers in [0, 1) for a pick: whether it explores, and which unverified entry.
pub fn draws() -> (f64, f64) {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the OS gives no randomness");
    let unit = |x: [u8; 8]| (u64::from_le_bytes(x) >> 11) as f64 / (1u64 << 53) as f64;
    (unit(b[..8].try_into().unwrap()), unit(b[8..].try_into().unwrap()))
}

/// Entries that failed in this node, and when, in seconds (R5.4): a failure that doesn't count in shared reputation
/// demotes the entry here only, for `LOCAL_DEMOTION`. Kept under the node's home like the dark set, so a restart inside
/// those two hours doesn't pick the entry first again.
#[derive(Clone, Debug, Default)]
pub struct Demoted {
    entries: HashMap<B256, u64>,
    /// The file they are kept in, if any.
    kept: Option<std::path::PathBuf>,
}

/// One demotion, as the file keeps it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct KeptDemotion {
    entry: B256,
    at: u64,
}

impl Demoted {
    /// The demotions kept at `path` (`unbrowse_net::load_kept`), saved there on every change.
    pub fn open(path: std::path::PathBuf) -> Demoted {
        let entries = unbrowse_net::load_kept::<KeptDemotion>(&path, &unbrowse_files::DEMOTED).into_iter().map(|k| (k.entry, k.at)).collect();
        Demoted { entries, kept: Some(path) }
    }

    /// `entry` failed at `now`. Those whose time has run out go, so the file holds two hours of failures.
    pub fn demote(&mut self, entry: B256, now: u64) {
        self.entries.retain(|_, at| now.saturating_sub(*at) < LOCAL_DEMOTION.as_secs());
        self.entries.insert(entry, now);
        let Some(path) = &self.kept else { return };
        let items: Vec<KeptDemotion> = self.entries.iter().map(|(e, at)| KeptDemotion { entry: *e, at: *at }).collect();
        unbrowse_net::save_kept(path, &unbrowse_files::DEMOTED, &items);
    }

    pub fn demoted(&self, entry: B256, now: u64) -> bool {
        self.entries.get(&entry).is_some_and(|at| now.saturating_sub(*at) < LOCAL_DEMOTION.as_secs())
    }
}

/// Test only: a history in which `entries` of one route are listed in order at epoch 1, and forty payers with records
/// use `default` in epochs 5 to 10, so it takes the default from the earliest listing by epoch 11 (R5.17).
#[cfg(test)]
pub(crate) fn history_with_default(site: &str, what: &str, entries: &[(B256, Address)], default: B256) -> History {
    let at = |n: u64| Address::from_word(B256::from(alloy::primitives::U256::from(n)));
    let mut h = History::default();
    let mut list = |id: B256, contributor: Address, site: &str, what: &str, n: u64| {
        h.entries.push(Listed { id, contributor, site: site.into(), what: what.into(), fee: 0.01, listed_at: (n, 0), listed_epoch: 1, ended_epoch: None })
    };
    let strangers: Vec<B256> = (0..3u64).map(|k| B256::from(alloy::primitives::U256::from(900 + k))).collect();
    for (k, id) in strangers.iter().enumerate() {
        list(*id, at(90 + k as u64), &format!("{k}.stranger.example"), "list things", k as u64);
    }
    for (k, (id, contributor)) in entries.iter().enumerate() {
        list(*id, *contributor, site, what, 10 + k as u64);
    }
    for j in 10_000..10_040u64 {
        let agent = at(j + 1_000_000);
        for e in 0..3 {
            for k in 0..7 {
                h.uses.push(Use { entry: strangers[k % 3], payer: at(j), agent, amount: 0.01, epoch: e });
            }
        }
        for e in 5..=10 {
            h.uses.push(Use { entry: default, payer: at(j), agent, amount: 0.01, epoch: e });
        }
    }
    h
}

#[cfg(test)]
mod tests;
