//! The node's payloads, as core.ts and the Rust core shape them. Every field
//! a screen reads is here; fields the node adds later are ignored, and a
//! field it leaves out takes its default.
const std = @import("std");

pub const Identity = struct { address: []const u8 = "", created: bool = false };
/// `terms_version` is the version the node asks its owner about; a node older than the question answers none.
pub const NodeInfo = struct { name: []const u8 = "this node", version: []const u8 = "", api_port: u16 = 7788, dev: bool = false, terms_version: []const u8 = "" };
/// The terms the owner is asked about, as the node carries them.
pub const TermsText = struct { version: []const u8 = "", terms: []const u8 = "", privacy: []const u8 = "" };
pub const Site = struct { host: []const u8 = "", walked: ?f64 = null };
pub const Session = struct { host: []const u8 = "", cookies: f64 = 0, updated: ?f64 = null };

pub const Settings = struct {
    map_while_browsing: bool = true,
    hold_routes: bool = false,
    signed_in_calls: bool = false,
    paused: bool = false,
    api_port: u16 = 7788,
    storage_gb: f64 = 0,
    excluded: []const []const u8 = &.{},
    /// Which routes the node lists by itself: "used" (those agents keep using), "all" or "off".
    share_routes: []const u8 = "used",
    /// The owner has seen, once, that the node shares what it learns and how to stop it.
    share_notice_seen: bool = false,
    /// The most routes listed by itself in a day; null is the mode's own.
    list_per_day: ?f64 = null,
    /// Calls may follow a public name to an address inside this network.
    private_network: bool = false,
    /// The version of the terms the owner acknowledged.
    terms_accepted: ?[]const u8 = null,
    /// The owner lets the node join the peer network.
    peer_network: bool = true,
    /// The node fetches newer releases and restarts into them.
    auto_update: bool = true,
    /// The vault keeps website passkeys and signs in with them: a site the node signs in to may get one (on unless
    /// the owner turns it off).
    passkeys: bool = true,
    /// Sites the node never enrols a passkey on, nor signs in to with one. Kept so a save from the window keeps them.
    passkeys_never: []const []const u8 = &.{},
    /// The most the node pays, in USDC, to fetch one route another contributor lists: agents spend up to it on their
    /// own, and a route that costs more is passed over. 0: only free routes and the node's own.
    max_fetch_usdc: f64 = 0.05,
    /// Earn from routes I use (spec §74): the most UNB of the bond the node stakes on the routes its agents pay for.
    /// 0, the default: off.
    auto_stake_unb: f64 = 0,
    /// The most USDC the node spends a day on checks of routes its agent picked to verify but doesn't use.
    check_budget_usdc: f64 = 0.10,
    /// The node takes the bounty steps for the owner as its agent judges (spec §88): off until the owner turns them on.
    bounty_auto: bool = false,
    /// The vault keeps cards' security codes, so agents pay where a checkout asks for one without the owner: off until
    /// the owner turns it on (#185), through its own command (`keep_card_codes`), never a settings save.
    keep_card_codes: bool = false,
};

/// Where the node's updates stand (update.rs).
pub const UpdateStatus = struct {
    running: []const u8 = "",
    /// This build updates itself, and the owner hasn't turned that off.
    enabled: bool = false,
    latest: ?[]const u8 = null,
    min_version: ?[]const u8 = null,
    /// Older than the network takes.
    outdated: bool = false,
    checking: bool = false,
    /// A newer version unpacked, which the node restarts into once no call is running.
    ready: ?[]const u8 = null,
    @"error": ?[]const u8 = null,
};

pub const RouteInput = struct { name: []const u8 = "", secret: bool = false, default: ?[]const u8 = null };
pub const Stats = struct { calls: f64 = 0, passed: f64 = 0, last_ms: ?f64 = null, last_at: ?f64 = null, last_error: ?[]const u8 = null };
pub const Listing = struct { entry_id: []const u8 = "", tx: []const u8 = "", listed_at: f64 = 0, live: bool = false };
pub const Route = struct {
    id: []const u8 = "",
    site: []const u8 = "",
    what: []const u8 = "",
    method: []const u8 = "",
    path: []const u8 = "",
    root: []const u8 = "",
    inputs: []const RouteInput = &.{},
    steps: f64 = 0,
    browser_assisted: bool = false,
    write: bool = false,
    provisional: bool = false,
    learned_at: f64 = 0,
    stats: Stats = .{},
    listing: ?Listing = null,
    /// Learned from the owner's own browsing: it acts as them, so it is never listed.
    yours: bool = false,
    /// The owner's say on sharing it: null follows the setting, false keeps it off, true shares it.
    share: ?bool = null,

    pub fn broken(r: Route) bool {
        return r.stats.calls > 0 and r.stats.last_error != null;
    }
};
pub const RouteChain = struct { id: []const u8 = "", listed: bool = false, live: bool = false, fee: f64 = 0, held: bool = false };

pub const CallResult = struct { ok: bool = false, ms: f64 = 0, data: std.json.Value = .null, @"error": ?[]const u8 = null };

pub const Activity = struct {
    at: f64 = 0,
    who: []const u8 = "",
    site: []const u8 = "",
    what: []const u8 = "",
    kind: []const u8 = "",
    result: []const u8 = "",
    ms: ?f64 = null,
    unb: ?f64 = null,
    tx: ?[]const u8 = null,
    note: ?[]const u8 = null,
};

pub const Agent = struct {
    index: u32 = 0,
    name: []const u8 = "",
    address: []const u8 = "",
    cap_usdc: f64 = 0,
    expires: f64 = 0,
    created: f64 = 0,
    revoked: bool = false,
    tx: ?[]const u8 = null,
};
pub const AgentSpend = struct { index: u32 = 0, spent: f64 = 0, cap: f64 = 0 };
pub const NewAgent = struct { agent: Agent = .{}, setup: []const u8 = "" };

/// `code`: the Keychain keeps the login's one-time code key (two-step sign-in).
pub const Login = struct { site: []const u8 = "", account: []const u8 = "", kind: []const u8 = "derived", counter: f64 = 0, created: f64 = 0, code: bool = false };

/// What `wallet_restore` did: `previous` is the key it replaced, kept in the Keychain; null when the words were this
/// node's key already.
pub const Restored = struct { address: []const u8 = "", previous: ?[]const u8 = null };

pub const Deployment = struct { unb: []const u8 = "", settlement: []const u8 = "", chain_id: f64 = 0, block: f64 = 0 };
pub const ChainStatus = struct { up: bool = false, @"error": ?[]const u8 = null, rpc: []const u8 = "", network: []const u8 = "devnet", deployment: ?Deployment = null, settlement_missing: bool = false, payments: []const u8 = "starting" };
pub const Earned = struct { entries: f64 = 0, holding: f64 = 0, lines: f64 = 0, by_day: []const [2]f64 = &.{} };
pub const Wallet = struct {
    address: []const u8 = "",
    chain_id: f64 = 0,
    block: f64 = 0,
    epoch: f64 = 0,
    epoch_ends_in: f64 = 0,
    unb: []const u8 = "",
    settlement: []const u8 = "",
    held: f64 = 0,
    unb_held: f64 = 0,
    deposit: f64 = 0,
    pending_withdrawal: f64 = 0,
    withdraw_epoch: f64 = 0,
    /// The wallet's one entry bond, in UNB (spec §85): exactly its own stake on routes, cooling included, from zero;
    /// the part cooling off routes; and its UNB cooled out of the bond and free to take back.
    bond: f64 = 0,
    bond_cooling: f64 = 0,
    bond_free: f64 = 0,
    earned: Earned = .{},
    /// Earnings still vesting (locked) and those vested and withdrawable now, in USDC.
    vesting: f64 = 0,
    vested: f64 = 0,
    /// The node's detail fee, for every route it lists.
    fee: f64 = 0,
    pricing: Pricing = .{},
    /// How each fee is split, as the node states it (`chain::SPLIT`).
    split: Split = .{},
};
/// How the contract splits each fee, in percent. The node sends it with the wallet; these defaults are the contract's
/// (`CONTRIB_PCT`, `SITE_PCT`, `PLATFORM_PCT`, `HOLDERS_PCT` in LeanSettlement.sol, the burn the rest), shown only
/// until the node's answer arrives.
pub const Split = struct { contributor: f64 = 55, site: f64 = 30, platform: f64 = 5, serving: f64 = 5, burn: f64 = 5 };
/// How the node's fee moves: by hand, or with demand once an epoch between a floor and a ceiling.
pub const Pricing = struct { auto: bool = false, floor: f64 = 0.01, ceiling: f64 = 1, epoch: f64 = 0, block: f64 = 0, lines: f64 = 0 };
pub const BoardRow = struct { contributor: []const u8 = "", entries: f64 = 0, lines: f64 = 0, earned: f64 = 0, sites: f64 = 0 };
/// One live entry of a route, as the node ranks it from the chain (R3.36): `unverified` under the evidence floor,
/// `unavailable` when no node served it lately.
pub const EntryStanding = struct {
    id: []const u8 = "",
    contributor: []const u8 = "",
    fee: f64 = 0,
    yours: bool = false,
    default: bool = false,
    unverified: bool = true,
    unavailable: bool = false,
    counted_uses: f64 = 0,
    pass_rate: f64 = 0,
};
/// A route listed on the chain with its live entries, the default first.
pub const RouteEntries = struct { site: []const u8 = "", what: []const u8 = "", default: ?[]const u8 = null, entries: []const EntryStanding = &.{} };

/// One event of the agent's eye: every kind's fields, those it lacks left at their defaults.
pub const Scored = struct { index: f64 = 0, method: []const u8 = "", host: []const u8 = "", path: []const u8 = "", score: f64 = 0, noise: bool = false };
pub const Eye = struct {
    kind: []const u8 = "",
    walk: []const u8 = "",
    url: []const u8 = "",
    goal: []const u8 = "",
    agent: []const u8 = "",
    n: f64 = 0,
    method: []const u8 = "",
    host: []const u8 = "",
    path: []const u8 = "",
    status: f64 = 0,
    bytes: f64 = 0,
    sort: []const u8 = "",
    exchanges: f64 = 0,
    candidates: []const Scored = &.{},
    index: f64 = 0,
    by: []const u8 = "",
    reasons: []const []const u8 = &.{},
    route: []const u8 = "",
    what: []const u8 = "",
    site: []const u8 = "",
    steps: f64 = 0,
    inputs: []const []const u8 = &.{},
    @"error": []const u8 = "",
};

pub const CallEvent = struct {
    /// The same on a call's start and end (0 from an older node).
    id: f64 = 0,
    phase: []const u8 = "",
    route: []const u8 = "",
    site: []const u8 = "",
    what: []const u8 = "",
    agent: []const u8 = "",
    agent_index: ?u32 = null,
    ok: ?bool = null,
    ms: ?f64 = null,
    paid_usdc: ?f64 = null,
    at: f64 = 0,
    /// Milliseconds since the epoch (0 from an older node: `at` then).
    at_ms: f64 = 0,
};

/// A picture of a walk is ready to fetch (`GET /owner/frame?walk=`).
pub const FrameNote = struct { walk: []const u8 = "", seq: f64 = 0, w: f64 = 0, h: f64 = 0, settled: bool = false };

/// A browser the node can drive (browsers.rs): a Chromium app here, or Chrome for Testing it downloaded.
pub const Browser = struct { name: []const u8 = "", path: []const u8 = "", downloaded: bool = false };
/// The browser in use, the owner's choice, the ones to choose from, and the download.
pub const Browsers = struct {
    using: ?[]const u8 = null,
    chosen: ?[]const u8 = null,
    found: []const Browser = &.{},
    downloading: bool = false,
    download_error: ?[]const u8 = null,
};

/// What a password import did. Rows it left out are counted by why, never listed: a row is a password.
pub const VaultImport = struct {
    added: f64 = 0,
    codes: f64 = 0,
    known: f64 = 0,
    skipped: []const struct { why: []const u8 = "", count: f64 = 0 } = &.{},
};

/// A site's browser the owner can take over (hands.rs): the page it shows, and whether the owner has it.
pub const HandsBrowser = struct { site: []const u8 = "", url: []const u8 = "", held: bool = false, walk: []const u8 = "" };
/// A payment with a card from the vault the owner is asked to approve (hands.rs `Pay`): the card and the site it goes
/// to, and for a route call, which has no page, what the route does and the values it sends.
pub const HandsPay = struct { card: []const u8 = "", merchant: []const u8 = "", route: ?[]const u8 = null, inputs: []const []const u8 = &.{} };
/// An agent asking for the owner on a site's page (`ask_owner`): what it needs, and until when it waits. `pay` when
/// it asks them to approve a payment.
pub const HandsAsk = struct { id: []const u8 = "", site: []const u8 = "", why: []const u8 = "", agent: []const u8 = "", asked_at: f64 = 0, expires_at: f64 = 0, pay: ?HandsPay = null };
pub const Hands = struct { browsers: []const HandsBrowser = &.{}, asks: []const HandsAsk = &.{}, watching: ?[]const u8 = null };
/// What the node says happened on a site's page: an ask, the owner taking it or giving it back, the page moving on.
pub const HandsEvent = struct { kind: []const u8 = "", site: []const u8 = "", url: []const u8 = "", ask: ?HandsAsk = null };

/// Where one route stands for sharing (autolist.rs), flattened as the node sends it: `why` names the standing, and
/// the fields it carries are filled.
pub const ShareRoute = struct {
    id: []const u8 = "",
    why: []const u8 = "",
    share: ?bool = null,
    passed: f64 = 0,
    days: f64 = 0,
    runs: f64 = 0,
    days_needed: f64 = 0,
    runs_needed: f64 = 0,
    per_day: f64 = 0,
    poster: bool = false,
    host: []const u8 = "",
    reason: std.json.Value = .null,
    @"error": []const u8 = "",
};
pub const ShareStatus = struct { mode: []const u8 = "used", per_day: f64 = 0, listed_today: f64 = 0, routes: []const ShareRoute = &.{} };
/// What the node's key lacks for gas on a live chain.
pub const GasShort = struct { have: f64 = 0, need: f64 = 0, why: []const u8 = "", chain_id: f64 = 0 };
/// What the node's own key needs in USDC on a live chain (no sponsor, spec §76): `short` is null on the devnet and
/// whenever it can pay; `identity_usdc` is what its identity needs once; `fund_usdc` what to send for its deposit.
pub const Funding = struct { live: ?[]const u8 = null, short: ?GasShort = null, identity_usdc: ?f64 = null, deposit_floor_usdc: f64 = 0, fund_usdc: ?f64 = null };
/// One source's earnings, in USDC (`earnings`): credited, of it still vesting, ready to withdraw, withdrawn, withheld
/// into the bond, still to collect from a pool or a vault, and held with stake a fraud proof froze.
pub const EarningsLine = struct { earned: f64 = 0, vesting: f64 = 0, withdrawable: f64 = 0, withdrawn: f64 = 0, to_bond: f64 = 0, uncollected: f64 = 0, held: f64 = 0 };
/// What the wallet earned, by where it came from, and its own vesting and withdrawable totals.
pub const Earnings = struct { routes: EarningsLine = .{}, serving: EarningsLine = .{}, verifying: EarningsLine = .{}, vesting: f64 = 0, withdrawable: f64 = 0 };
/// One key the owner's wallet granted, on this node or another.
pub const WalletKey = struct { agent: []const u8 = "", cap_usdc: f64 = 0, expiry: f64 = 0, revoked: bool = false, spent_usdc: f64 = 0, this_node: bool = false, name: ?[]const u8 = null };
/// The owner's wallet, its deposit, every key it granted, and when its grant to this node's keys runs out, once that
/// is within a week (`owner_nodes`).
pub const OwnerNodes = struct { wallet: []const u8 = "", deposit_usdc: f64 = 0, keys: []const WalletKey = &.{}, renew_by: ?f64 = null, bond_unb: f64 = 0, vested_usdc: f64 = 0 };
/// A listing this node keeps for the owner's wallet to sign (`listings_to_sign`): the node lists under the wallet's
/// identity and doesn't hold its key. `what` says what signing it does, in plain words.
pub const ListingToSign = struct { id: []const u8 = "", site: []const u8 = "", description: []const u8 = "", wallet: []const u8 = "", what: []const u8 = "" };

/// The Money screen, in dollars (`money`): every sum a decimal string of USDC, but the security hold, in UNB.
pub const MoneyAgent = struct { index: u32 = 0, name: []const u8 = "", daily_limit: []const u8 = "0.00", spent_today: []const u8 = "0.00", pays_from: []const u8 = "node" };
pub const MoneyParts = struct { at_address: []const u8 = "0.00", kept_for_fees: []const u8 = "0.00", deposit: []const u8 = "0.00", account_deposit: ?[]const u8 = null, signed: []const u8 = "0.00" };
pub const MoneyEarnings = struct { available: []const u8 = "0.00", on_hold: []const u8 = "0.00", security_hold: []const u8 = "0.00" };
pub const Money = struct {
    balance: []const u8 = "0.00",
    available_to_spend: []const u8 = "0.00",
    needed_to_start: []const u8 = "0.00",
    add_funds_url: ?[]const u8 = null,
    payments: []const u8 = "starting",
    parts: MoneyParts = .{},
    agents: []const MoneyAgent = &.{},
    earnings: MoneyEarnings = .{},
};

/// The owner's wallet linked to this node, and a sign-in waited on.
pub const OwnerLink = struct { owner: ?[]const u8 = null, waiting: bool = false, @"error": ?[]const u8 = null };

/// The node's resources the window reads, each a command with no arguments
/// (activity takes its limit).
pub const Res = enum {
    node_info,
    identity,
    settings,
    chain_status,
    routes,
    sites,
    activity,
    wallet,
    agents_spend,
    agents_list,
    routes_on_chain,
    sessions,
    vault_list,
    card_limits,
    board,
    entries,
    browsers,
    update_status,
    hands,
    share_status,
    funding,
    link_status,
    earnings,
    owner_nodes,
    listings_to_sign,
    money,
    terms_text,

    pub fn Type(comptime r: Res) type {
        return switch (r) {
            .node_info => NodeInfo,
            .identity => Identity,
            .settings => Settings,
            .chain_status => ChainStatus,
            .routes => []const Route,
            .sites => []const Site,
            .activity => []const Activity,
            .wallet => Wallet,
            .agents_spend => []const AgentSpend,
            .agents_list => []const Agent,
            .routes_on_chain => []const RouteChain,
            .sessions => []const Session,
            .vault_list => []const Login,
            .card_limits => []const CardLimit,
            .board => []const BoardRow,
            .entries => []const RouteEntries,
            .browsers => Browsers,
            .update_status => UpdateStatus,
            .hands => Hands,
            .share_status => ShareStatus,
            .funding => Funding,
            .link_status => OwnerLink,
            .earnings => Earnings,
            .owner_nodes => OwnerNodes,
            .listings_to_sign => []const ListingToSign,
            .money => Money,
            .terms_text => TermsText,
        };
    }

    pub fn body(r: Res) []const u8 {
        return if (r == .activity) "{\"limit\":500}" else "{}";
    }
};

/// What agents may pay with a card on a site without asking the owner (spec §103).
pub const CardLimit = struct {
    card: []const u8 = "",
    site: []const u8 = "",
    per_payment: f64 = 0,
    per_day: f64 = 0,
    spent: f64 = 0,
};

/// One route an `unbrowse://` link names: this node's own, or another's (`listed_as`, in its lister's words).
pub const LinkRoute = struct {
    pub const Listed = struct { site: []const u8 = "", what: []const u8 = "" };
    id: []const u8 = "",
    what: []const u8 = "",
    remote: bool = false,
    fee: f64 = 0,
    contributor: []const u8 = "",
    listed_as: Listed = .{},
};

/// What the node answers for a link.
pub const LinkPreview = struct {
    link: []const u8 = "",
    site: []const u8 = "",
    routes: []const LinkRoute = &.{},
    unavailable: ?[]const u8 = null,
};

pub const parse_options: std.json.ParseOptions = .{ .ignore_unknown_fields = true, .allocate = .alloc_always };

test "parse a route and an eye event" {
    var arena: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    const rs = try std.json.parseFromSliceLeaky([]const Route, a,
        \\[{"id":"r1","site":"hn","what":"Search stories","method":"GET","path":"/api","root":"x","inputs":[{"name":"q","secret":false,"default":null}],
        \\"steps":1,"browser_assisted":false,"write":false,"provisional":true,"learned_at":1,"stats":{"calls":2,"passed":1,"last_ms":120,"last_at":5,"last_error":"502"},"listing":null,"extra":1}]
    , parse_options);
    try std.testing.expect(rs[0].broken());
    try std.testing.expectEqualStrings("q", rs[0].inputs[0].name);
    const e = try std.json.parseFromSliceLeaky(Eye, a, "{\"kind\":\"seen\",\"walk\":\"w\",\"n\":3,\"method\":\"GET\",\"host\":\"h\",\"path\":\"/p\",\"status\":200,\"bytes\":10,\"sort\":\"data\"}", parse_options);
    try std.testing.expectEqualStrings("data", e.sort);
}
