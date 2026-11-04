//! The owner's settings (`settings.json`): what each is, its default, the checks a value passes before it is kept,
//! and where the node's API listens.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub map_while_browsing: bool,
    pub hold_routes: bool,
    pub signed_in_calls: bool,
    pub paused: bool,
    pub api_port: u16,
    /// The disk the node gives the network, in gigabytes: the bound of its store of route bodies (`body_bound`,
    /// `share::trim`), and of how many other contributors' routes it holds (`peers::max_held`).
    pub storage_gb: f64,
    pub excluded: Vec<String>,
    /// Which routes the node lists on the network by itself (`autolist.rs`). A settings file from before this
    /// setting reads the build's default; one from when it was a switch reads `true` as `used` and `false` as `off`.
    /// (The old `auto_buy` and `auto_buy_level`, which nothing read, are ignored when an old file has them.)
    #[serde(default = "crate::build_config::share_default")]
    pub share_routes: ShareMode,
    /// Whether the owner has been told, once, that the node shares what it learns and how to stop it.
    #[serde(default)]
    pub share_notice_seen: bool,
    /// Whether the owner has been shown which routes the node will share (`share_status`), which the first listing
    /// after sign-in waits for (R2.8).
    #[serde(default)]
    pub share_previewed: bool,
    /// When the node first told the owner which routes it will share, in its activity log and its output, without the
    /// owner having looked (`autolist::PREVIEW_GRACE_SECS` later, listing goes ahead).
    #[serde(default)]
    pub share_preview_told: Option<u64>,
    /// The most listing writes the node makes by itself in a day; `None` is the mode's own (`ShareMode::per_day`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_per_day: Option<u32>,
    /// Whether the node's calls may follow a public name to an address inside this network (an intranet whose
    /// public names resolve privately). Off: a name pointed inside is refused (`unbrowse_learn::egress`).
    #[serde(default)]
    pub private_network: bool,
    /// The version of TERMS.md and PRIVACY.md the owner was shown and acknowledged (`crate::node::TERMS_VERSION`), so the
    /// window shows a new version once. It no longer decides whether the node joins the network: `peer_network` does.
    #[serde(default)]
    pub terms_accepted: Option<String>,
    /// Whether the node advertises itself and joins the peer network. On unless the owner turns it off (in the window,
    /// or `unbrowse-node network off`); a settings file from before this setting reads as on.
    #[serde(default = "on")]
    pub peer_network: bool,
    /// Light mode (R7.18, R7.23): on the peer network the node only asks. It answers no lookups, and it seeds no body
    /// it fetched; the bodies of the routes it lists itself it still serves, as their contributor. Off unless the
    /// owner turns it on (`unbrowse-node network light`).
    #[serde(default)]
    pub light: bool,
    /// Whether the node fetches newer releases and restarts into them (`update.rs`).
    #[serde(default = "on")]
    pub auto_update: bool,
    /// Whether the node fetches its browser itself the first time something needs one (`browsers::ensure`): the
    /// browser program from its release and, when there is no Chromium here, Chrome for Testing. On unless the owner
    /// turns it off (`unbrowse browser fetch off`); off, a goal that needs the browser answers `browser_missing` until
    /// the owner runs `unbrowse browser install`.
    #[serde(default = "on")]
    pub fetch_browser: bool,
    /// The release channel the node updates on (`stable` or `canary`), or none to be placed by a hash of its identity
    /// (`update::choose`). `unbrowse-node update channel` sets it.
    #[serde(default)]
    pub update_channel: Option<String>,
    /// Whether the vault keeps website passkeys and signs in with them (`passkey.rs`): a site the node signs in to
    /// may get one. On unless the owner turns it off; `UNBROWSE_PASSKEYS` overrides it either way.
    #[serde(default = "on")]
    pub passkeys: bool,
    /// Sites the node never enrols a passkey on, nor signs in to with one (`passkey never <site>`).
    #[serde(default)]
    pub passkeys_never: Vec<String>,
    /// The chain the node runs on: `devnet`, its own Anvil, or a live Arc network by name (`chain::names`). Read when
    /// the node starts; `UNBROWSE_CHAIN` overrides it (`unbrowse-node chain`).
    #[serde(default = "devnet")]
    pub chain: String,
    /// The most the node pays, in USDC, to fetch one route another contributor lists: an entry whose fee is above it
    /// is passed over as if it weren't offered, so the node never pays more (R3.3). Agents spend up to it on their
    /// own, with nothing to approve. 0: the node pays for no fetch and uses only free entries and its own routes. A
    /// settings file from before this setting reads the default.
    #[serde(default = "max_fetch")]
    pub max_fetch_usdc: f64,
    /// On a live chain, what the node keeps its agents' fetches paid from: while the deposit is below this, Settlement's USDC the wallet holds (sent by an owner who has some) is moved in, up to it
    /// (`chain::top_up`). 0: the node never deposits by itself.
    #[serde(default = "deposit_floor")]
    pub deposit_floor_usdc: f64,
    /// Earn from routes I use (`agent.auto_stake`, spec §74, R6.35): the most UNB of the wallet's bond the node assigns
    /// across the routes its agents pay for, by paid use, rebalanced at each epoch close. 0, the default: off. The stake
    /// is backing: a fraud proof on an entry the agents checked through can take it and mark the wallet
    /// (`autostake::RISK`).
    #[serde(default)]
    pub auto_stake_unb: f64,
    /// `agent.check_budget`: the most USDC the node spends an epoch on check fetches for routes its agent picked to
    /// verify but doesn't use (spec §74.1 item 5).
    #[serde(default = "check_budget")]
    pub check_budget_usdc: f64,
    /// Where the deposit's USDC is also the chain's gas (`chain::gas_is_usdc`), the USDC a top-up always leaves in the
    /// wallet so the node can still pay its writes.
    #[serde(default = "gas_reserve")]
    pub gas_reserve_usdc: f64,
    /// The most of what a batch of receipt lines pays that its gas may cost before the node claims it by itself
    /// (`chain::claim_due`): 0.1 sends a claim once its gas is a tenth of what it pays. Lines too small to be worth
    /// it still go once their epoch is over, a whole epoch before their window closes, so none is lost by waiting; the
    /// owner's claim sends them whatever they pay.
    #[serde(default = "claim_gas_share")]
    pub claim_gas_share: f64,
    /// Whether the node is a domain witness (R4.15, `witness.rs`): with its bond filled it enlists, and it answers the
    /// requests that draw its wallet, staking part of the bond on each answer and paid a fee for it. On unless the
    /// owner turns it off (`unbrowse-node domain witness off`); off, it leaves the list.
    #[serde(default = "on")]
    pub witness: bool,
}

fn claim_gas_share() -> f64 {
    crate::chain::CLAIM_GAS_SHARE
}

/// A claim gas share the owner may set: a share of what a claim pays, zero or more. Zero claims only once lines fill
/// a batch or their epoch is over.
pub fn check_claim_gas_share(share: f64) -> Result<f64, String> {
    non_negative(share, "the share of a claim its gas may cost is a number, zero or more")
}

/// `x` when it is a number, zero or more; else `why`.
fn non_negative(x: f64, why: &str) -> Result<f64, String> {
    if x.is_finite() && x >= 0.0 {
        Ok(x)
    } else {
        Err(why.into())
    }
}

impl Settings {
    /// The claim gas share the node holds to. One it can't read (a file edited by hand) is the default.
    pub fn claim_gas_share(&self) -> f64 {
        check_claim_gas_share(self.claim_gas_share).unwrap_or(crate::chain::CLAIM_GAS_SHARE)
    }

    /// The verifying-by-use budget the node holds to; one it can't read is off.
    pub fn auto_stake(&self) -> f64 {
        check_auto_stake(self.auto_stake_unb).unwrap_or(0.0)
    }

    /// The check budget the node holds to; one it can't read spends nothing.
    pub fn check_budget(&self) -> f64 {
        check_check_budget(self.check_budget_usdc).unwrap_or(0.0)
    }

    /// The per-fetch maximum the node holds to. One that isn't a sum of money (a file edited by hand) pays nothing:
    /// a maximum the node can't read is never one it pays past.
    pub fn max_fetch(&self) -> f64 {
        check_max_fetch(self.max_fetch_usdc).unwrap_or(0.0)
    }

    /// The listing writes a day the node makes by itself.
    pub fn list_per_day(&self) -> u32 {
        if self.share_routes == ShareMode::Off {
            return 0;
        }
        self.list_per_day.unwrap_or(self.share_routes.per_day())
    }
}

/// The gas a top-up leaves in the wallet until the owner says otherwise. A top-up never leaves less than a full claim
/// batch takes at the gas price then (`chain::claim_reserve`, about 0.15 USDC at 25 gwei), whatever this says.
pub const GAS_RESERVE_USDC: f64 = 0.25;

fn gas_reserve() -> f64 {
    GAS_RESERVE_USDC
}

/// What a node keeps its deposit topped up to from its wallet until its owner says otherwise.
pub const DEPOSIT_FLOOR_USDC: f64 = 0.5;

fn deposit_floor() -> f64 {
    DEPOSIT_FLOOR_USDC
}

fn on() -> bool {
    true
}

/// What a node pays at most for one fetch until its owner says otherwise.
pub const MAX_FETCH_USDC: f64 = 0.05;

fn max_fetch() -> f64 {
    MAX_FETCH_USDC
}

/// A per-fetch maximum the owner may set: a sum of USDC, zero or more.
pub fn check_max_fetch(usdc: f64) -> Result<f64, String> {
    non_negative(usdc, "the most the node pays to fetch one route is a sum of USDC, zero or more")
}

/// A check budget the owner may set: a sum of USDC an epoch, zero or more.
pub fn check_check_budget(usdc: f64) -> Result<f64, String> {
    non_negative(usdc, "the check budget is a sum of USDC, zero or more")
}

/// What the node spends at most an epoch on checks for picked routes until its owner says otherwise.
pub const CHECK_BUDGET_USDC: f64 = 0.10;

fn check_budget() -> f64 {
    CHECK_BUDGET_USDC
}

/// A verifying-by-use budget the owner may set: UNB, zero (off) or more.
pub fn check_auto_stake(unb: f64) -> Result<f64, String> {
    non_negative(unb, "the most the node stakes on routes its agents use is an amount of UNB, zero (off) or more")
}

/// Which routes the node lists by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareMode {
    /// The routes this node's agents keep using (`autolist::earned`): listing costs no gas, but what is shared is
    /// paced, so it goes to routes that have shown they are worth listing.
    Used,
    /// Every route the node learns, once it has run successfully once.
    All,
    /// None. What is listed stays listed until the owner delists it.
    Off,
}

impl ShareMode {
    /// The listing writes a day the node makes by itself when the owner sets no number: few when it lists what is
    /// used, more when the owner opted in to listing everything.
    pub fn per_day(self) -> u32 {
        match self {
            ShareMode::Used => 5,
            ShareMode::All => 20,
            ShareMode::Off => 0,
        }
    }
}

impl<'de> Deserialize<'de> for ShareMode {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Said {
            Switch(bool),
            Mode(String),
        }
        match Said::deserialize(d)? {
            Said::Switch(true) => Ok(ShareMode::Used),
            Said::Switch(false) => Ok(ShareMode::Off),
            Said::Mode(m) => crate::build_config::share_mode(Some(m.trim())).ok_or_else(|| serde::de::Error::custom(format!("share_routes is used, all or off, not {m}"))),
        }
    }
}

fn devnet() -> String {
    crate::chain::DEVNET.into()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            map_while_browsing: true,
            hold_routes: false,
            signed_in_calls: true,
            paused: false,
            api_port: 7788,
            storage_gb: 4.0,
            excluded: Vec::new(),
            share_routes: crate::build_config::share_default(),
            share_notice_seen: false,
            share_previewed: false,
            share_preview_told: None,
            list_per_day: None,
            private_network: false,
            terms_accepted: None,
            peer_network: true,
            light: false,
            auto_update: true,
            fetch_browser: true,
            update_channel: None,
            passkeys: true,
            passkeys_never: Vec::new(),
            chain: crate::build_config::default_chain().into(),
            max_fetch_usdc: MAX_FETCH_USDC,
            deposit_floor_usdc: DEPOSIT_FLOOR_USDC,
            auto_stake_unb: 0.0,
            check_budget_usdc: CHECK_BUDGET_USDC,
            gas_reserve_usdc: GAS_RESERVE_USDC,
            claim_gas_share: crate::chain::CLAIM_GAS_SHARE,
            witness: true,
        }
    }
}

pub fn settings_path() -> PathBuf {
    home().join("settings.json")
}

pub fn load_settings() -> Settings {
    read_json(&settings_path(), &unbrowse_files::SETTINGS)
}

/// Whether the settings file reads: a node never runs on the defaults in place of a file a newer node wrote, since
/// those could turn back on what the owner turned off there.
pub fn settings_readable() -> Result<(), String> {
    match unbrowse_files::SETTINGS.read_at::<serde_json::Value>(&settings_path()) {
        Err(r) if r.is_newer() => Err(r.message(&settings_path())),
        _ => Ok(()),
    }
}

/// The port the node's API listens on: `UNBROWSE_PORT` when it names one (a second node on one machine, a node an SDK
/// starts beside the owner's), else the owner's `api_port`.
pub fn api_port() -> u16 {
    std::env::var("UNBROWSE_PORT").ok().and_then(|p| p.trim().parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or_else(|| load_settings().api_port)
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    write_json(&settings_path(), &unbrowse_files::SETTINGS, s)
}

#[cfg(test)]
mod max_fetch_tests {
    use super::*;

    /// A settings file written before the per-fetch maximum reads it as the default, and keeps everything else it says.
    #[test]
    fn a_settings_file_from_before_reads_the_default_maximum() {
        let home = scratch_home("settings-old");
        let mut old = serde_json::to_value(Settings { paused: true, ..Settings::default() }).unwrap();
        old.as_object_mut().unwrap().remove("max_fetch_usdc");
        std::fs::write(home.join("settings.json"), old.to_string()).unwrap();
        let s = load_settings();
        assert!(s.paused, "the rest of the file is read");
        assert_eq!((s.max_fetch_usdc, s.max_fetch()), (MAX_FETCH_USDC, 0.05));
    }

    /// A settings file from when a node could decline fetches paid from trial credit still reads, its
    /// `serve_credit_fetches` left unread and everything else kept.
    #[test]
    fn a_settings_file_that_names_serving_credit_fetches_still_reads() {
        let home = scratch_home("settings-credit");
        let mut old = serde_json::to_value(Settings { paused: true, max_fetch_usdc: 0.02, ..Settings::default() }).unwrap();
        old.as_object_mut().unwrap().insert("serve_credit_fetches".into(), serde_json::json!(false));
        std::fs::write(home.join("settings.json"), old.to_string()).unwrap();
        let s = load_settings();
        assert!(s.paused, "the rest of the file is read");
        assert_eq!(s.max_fetch_usdc, 0.02);
        assert!(serde_json::to_value(&s).unwrap().get("serve_credit_fetches").is_none(), "and the setting is gone when it is saved");
    }

    /// The maximum is a sum of USDC, zero or more; one that isn't (edited by hand) pays for nothing.
    #[test]
    fn a_maximum_that_isnt_money_pays_nothing() {
        assert_eq!(check_max_fetch(0.0), Ok(0.0));
        assert_eq!(check_max_fetch(1.25), Ok(1.25));
        for bad in [-0.01, f64::NAN, f64::INFINITY] {
            assert!(check_max_fetch(bad).is_err(), "{bad}");
            assert_eq!(Settings { max_fetch_usdc: bad, ..Settings::default() }.max_fetch(), 0.0, "{bad}");
        }
    }
}

#[cfg(test)]
mod settings_tests {
    use super::{Settings, ShareMode};

    /// A settings file written before a setting existed keeps every value it has, and the new one starts off.
    #[test]
    fn an_older_settings_file_keeps_its_values() {
        let old = r#"{"map_while_browsing":false,"hold_routes":true,"signed_in_calls":true,"paused":true,"api_port":7790,"storage_gb":2.0,"excluded":["a.example"],"auto_buy":false,"auto_buy_level":5.0}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.paused && s.hold_routes && !s.map_while_browsing);
        assert_eq!(s.api_port, 7790);
        assert!(!s.private_network);
        assert_eq!(s.chain, "devnet", "a node from before the setting stays on its devnet");
    }

    /// The dead `auto_buy` switch is gone; a file that still has it reads, and saving it again drops it.
    #[test]
    fn an_old_file_with_auto_buy_still_reads() {
        let old = r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[],"auto_buy":true,"auto_buy_level":10000.0}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        let again = serde_json::to_string(&s).unwrap();
        assert!(!again.contains("auto_buy"), "{again}");
    }

    /// Sharing was a switch before it had modes: on reads as `used`, off as `off`, and a file from before either reads
    /// the build's default. A fresh install takes the build's defaults; a file the owner has keeps what it says.
    #[test]
    fn old_share_switches_and_fresh_installs_read_as_they_should() {
        let with = |v: &str| -> Settings { serde_json::from_str(&format!(r#"{{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[],"share_routes":{v}}}"#)).unwrap() };
        assert_eq!(with("true").share_routes, ShareMode::Used);
        assert_eq!(with("false").share_routes, ShareMode::Off);
        assert_eq!(with(r#""all""#).share_routes, ShareMode::All);
        assert_eq!(with(r#""off""#).share_routes, ShareMode::Off);
        assert!(serde_json::from_str::<Settings>(r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[],"share_routes":"everything"}"#).is_err());
        let before: Settings = serde_json::from_str(r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[]}"#).unwrap();
        assert_eq!(before.share_routes, crate::build_config::share_default());
        assert_eq!(before.chain, "devnet", "an existing file never moves chain because the build's default did");
        let fresh = Settings::default();
        assert_eq!((fresh.chain.as_str(), fresh.share_routes), (crate::build_config::default_chain(), crate::build_config::share_default()));
        assert!(!fresh.share_notice_seen);
        // Written and read again, the mode is its name.
        let back: Settings = serde_json::from_str(&serde_json::to_string(&with("true")).unwrap()).unwrap();
        assert_eq!(back.share_routes, ShareMode::Used);
        assert!(serde_json::to_string(&with("true")).unwrap().contains(r#""share_routes":"used""#));
    }

    /// Joining the peer network is opt-out: a node is on it unless its owner turned it off, an older settings file
    /// (from before the setting, or with the terms never acknowledged) included.
    #[test]
    fn a_node_joins_the_network_unless_its_owner_opts_out() {
        assert!(Settings::default().peer_network);
        let old: Settings = serde_json::from_str(r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[],"auto_buy":true,"auto_buy_level":10000.0,"terms_accepted":null}"#).unwrap();
        assert!(old.peer_network, "a file from before the setting reads as on");
        let off: Settings = serde_json::from_str(r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[],"auto_buy":true,"auto_buy_level":10000.0,"peer_network":false}"#).unwrap();
        assert!(!off.peer_network, "an owner who opted out stays out");
    }
}
