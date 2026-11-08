//! The owner's commands: everything the window does, over `POST /owner/{command}` behind the owner's token. Each is
//! one entry here, with what it takes and what it answers (`apischema`), whether the web window's page may send it
//! (`window/src/door_commands.zig` is written from that), and the SDK methods that reach it. `owner()` runs them from
//! this list and `agent-api.json` is written from it, so a command added here is in the file the SDKs and the window
//! are made from.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::{apischema, autolist, bounty, browsers, chain, earnings, hands, import, link, money, owner_dialog, owner_nodes, passkey, store, terms, update, vault, witness};
use crate::node::{identity, node_info, Node};
use crate::apischema::{list, r};

pub(crate) mod agent_keys;
pub(crate) mod checks;
pub(crate) mod funds;
pub(crate) mod local;
pub(crate) mod logins;
pub(crate) mod publish;
pub(crate) mod recovery;

use agent_keys::*;
use checks::*;
pub(crate) use checks::run_check_through;
use funds::*;
pub(crate) use funds::chain_status;
use local::*;
use logins::*;
pub(crate) use publish::{delist_route, list_route};
use publish::*;
use recovery::*;

/// A command's run, as `owner()` awaits it.
type Owning<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, OwnerError>> + Send + 'a>>;

/// Whether the web window's page may send a command over the app's bridge, which signs with the owner's token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Web {
    /// It sends it as it is.
    Sent,
    /// It sends it, and the node runs it only once the owner says yes in the node's own dialog (`asks_the_owner`): the
    /// command hands out a secret, puts a new key in the node's place, or lets an agent spend more. The bridge asks
    /// nothing itself, so the owner answers once, where nothing sent with the token can answer for them.
    Asked,
    /// Never: only the owner's own tools (the SDK, `unbrowse-node`) send it.
    Never,
}

/// One owner command. The node runs it by its name alone; the rest is for `api::manifest`, which a test writes out.
#[cfg_attr(not(test), allow(dead_code))]
pub struct OwnerCommand {
    pub name: &'static str,
    pub description: &'static str,
    /// Its arguments, as a JSON object: what `arg` reads.
    pub input: fn() -> Value,
    /// What it answers when it succeeds.
    pub returns: fn() -> Value,
    pub web: Web,
    /// The TypeScript SDK's method for it (`UnbrowseOwner`), and the Python one's.
    pub sdk_ts: &'static str,
    pub sdk_py: &'static str,
    run: for<'a> fn(&'a Arc<Node>, &'a Value) -> Owning<'a>,
}

impl OwnerCommand {
    pub async fn run(&self, node: &Arc<Node>, a: &Value) -> Result<Value, OwnerError> {
        (self.run)(node, a).await
    }

    /// Whether `a` gives every argument this command's input requires: one that doesn't is refused by name before it
    /// does anything, with no dialog first.
    pub fn has_its_arguments(&self, a: &Value) -> bool {
        let input = (self.input)();
        let parts = input["allOf"].as_array().cloned().unwrap_or_else(|| vec![input.clone()]);
        parts.iter().filter_map(|p| p["required"].as_array()).flatten().filter_map(Value::as_str).all(|k| a.get(k).is_some_and(|v| !v.is_null()))
    }
}

/// The arguments object: these properties, `required` among them always given. Anything else is read past.
pub(crate) fn args(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

fn none() -> Value {
    args(json!({}), &[])
}

fn s() -> Value {
    json!({ "type": "string" })
}

fn num() -> Value {
    json!({ "type": "number" })
}

fn yes() -> Value {
    json!({ "type": "boolean" })
}

fn nothing() -> Value {
    json!({ "type": "null" })
}

fn empty() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

/// A transaction's hash.
fn tx() -> Value {
    s()
}

/// The arguments of the commands that name a login.
fn login() -> Value {
    args(json!({ "site": s(), "account": s() }), &["site", "account"])
}

fn route_id() -> Value {
    args(json!({ "id": s() }), &["id"])
}

/// A bounty stake's id, as `bounty_list` answers it.
fn bounty_id() -> Value {
    json!({ "type": "integer", "minimum": 1 })
}

fn amount() -> Value {
    args(json!({ "amount": num() }), &["amount"])
}

fn passkey_browser_args() -> Value {
    args(json!({ "site": s(), "cdp": { "type": ["string", "null"] }, "minutes": { "type": ["integer", "null"] } }), &["site"])
}

/// The owner commands the node runs only on the owner's yes (`owner_dialog`), whoever sent them: the owner's token is
/// a file this user's other programs can read. They hand out a secret the node can never take back (the recovery
/// phrase, a vault password, a backup of the node's key), put a new key in the node's place, let an agent key spend
/// more (a new key, a higher cap, a higher spending limit), or name the wallet the node's withdrawals go to. These are the commands whose `web` is `Asked`: the web window's bridge sends them on and asks nothing itself,
/// so the node's question is the only one. Answers the question for `cmd` with its arguments `a`, or `None` for a
/// command that needs no such yes.
pub fn asks_the_owner(cmd: &str, a: &Value) -> Option<String> {
    let said = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("?").chars().take(120).collect::<String>();
    let number = |k: &str| a.get(k).map(Value::to_string).unwrap_or_else(|| "?".into()).chars().take(40).collect::<String>();
    let only = "Allow it only if you asked for this yourself just now.";
    match cmd {
        "wallet_phrase" => Some(format!("Something on this computer is asking Unbrowse for this node's recovery phrase, which opens its wallet. {only}")),
        "wallet_export" => Some(format!("Something on this computer is asking Unbrowse for a backup of this node's key, which opens its wallet. {only}")),
        "vault_reveal" => Some(format!("Something on this computer is asking Unbrowse to show the saved password for {} on {}. {only}", said("account"), said("site"))),
        "wallet_restore" => Some(format!("Something on this computer is asking Unbrowse to replace this node's key with the one some recovery words make: the node would then earn and pay as that key. {only}")),
        "wallet_import" => Some(format!("Something on this computer is asking Unbrowse to replace this node's key with the one in a backup: the node would then earn and pay as that key. {only}")),
        // Taking a limit away only makes the node ask more.
        "card_limit" if a.get("per_payment").and_then(Value::as_f64) == Some(0.0) => None,
        "card_limit" => Some(format!(
            "Something on this computer is asking Unbrowse to let agents pay up to {} a payment and {} a day with the card {} on {} without asking you. The node can't see what a checkout really charges, so it goes by what the agent says. {only}",
            number("per_payment"), number("per_day"), said("card"), said("site"))),
        "agent_set_cap" => Some(format!("Something on this computer is asking Unbrowse to let agent key {} spend up to {} USDC an epoch. {only}", number("index"), number("cap_usdc"))),
        "agent_create" => Some(format!(
            "Something on this computer is asking Unbrowse to make a new agent key, \"{}\", that may spend up to {} USDC an epoch for {} days, and to hand back its token. {only}",
            said("name").chars().take(60).collect::<String>(),
            number("cap_usdc"),
            number("days")
        )),
        "link_wallet" => Some(format!(
            "Something on this computer is asking Unbrowse to link this wallet to this node:\n\n{}\n\nThe node's withdrawals will go to it. Check it is your own wallet's address, as your wallet shows it. {only}",
            said("owner")
        )),
        "bounty_verify" => Some(format!(
            "Something on this computer is asking Unbrowse to release your bounty stake {} to the builder of report {}: the node's next paid call to that report's entry releases it. {only}",
            number("id"),
            number("report")
        )),
        "bounty_decline" => Some(match a.get("report").filter(|v| !v.is_null()) {
            Some(_) => format!("Something on this computer is asking Unbrowse to decline report {} on your bounty stake {}: a decline is final and public. {only}", number("report"), number("id")),
            None => format!("Something on this computer is asking Unbrowse to decline every live report on your bounty stake {}: a decline is final and public. {only}", number("id")),
        }),
        // A passkey held in a browser the node doesn't run goes to it with its private key (the DevTools authenticator
        // takes the key itself), and whatever answers at that address can keep it: lasting access to the account, past
        // any Keychain. The owner token proves only that the caller runs as this user.
        "passkey_use" | "passkey_enrol" if a.get("cdp").is_some_and(|v| !v.is_null()) => Some(format!(
            "Something on this computer is asking Unbrowse to {} your passkeys for {} to a browser Unbrowse doesn't run, at {}. Whatever runs there could copy them and sign in as you for good. {only}",
            if cmd == "passkey_use" { "hand" } else { "keep a new passkey and hand it and" },
            said("site"),
            said("cdp")
        )),
        // The two commands that set what `save_settings` asks about one at a time ask the same.
        "bounty_auto" if a.get("on").and_then(Value::as_bool) == Some(true) && !store::load_settings().bounty_auto => {
            Some(format!("Something on this computer is asking Unbrowse to take bounty steps for you. {only}"))
        }
        "earn_from_use" if a.get("on").and_then(Value::as_bool) == Some(true) => {
            let was = store::load_settings().auto_stake_unb;
            let to = a.get("budget_unb").and_then(Value::as_f64);
            to.is_none_or(|b| !b.is_finite() || b > was).then(|| format!("Something on this computer is asking Unbrowse to raise the UNB it stakes on routes by itself from {was} to {} UNB. {only}", number("budget_unb")))
        }
        "save_settings" => raised_limits(a.get("settings")?).map(|raised| format!("Something on this computer is asking Unbrowse to change what it does without asking: {raised}. {only}")),
        _ => None,
    }
}

/// The spending limits `settings` raises above the ones kept now, said for the owner; `None` when it raises none.
fn raised_limits(settings: &Value) -> Option<String> {
    let now = store::load_settings();
    let mut raised: Vec<String> = [
        ("max_fetch_usdc", "raise the most one paid call costs", now.max_fetch_usdc, "USDC"),
        ("check_budget_usdc", "raise the budget for paying for checks", now.check_budget_usdc, "USDC"),
        ("auto_stake_unb", "raise the UNB it stakes on routes by itself", now.auto_stake_unb, "UNB"),
    ]
    .into_iter()
    .filter_map(|(k, what, was, unit)| {
        // A value that isn't a number is refused by the settings' own checks, after the owner's yes.
        let to = settings.get(k)?;
        let more = to.as_f64().is_none_or(|v| !v.is_finite() || v > was);
        more.then(|| format!("{what} from {was} to {to} {unit}"))
    })
    .collect();
    // Switches that let the node reach this computer's own network, or put the owner's stake behind its own acts.
    for (k, what, was) in [
        ("private_network", "let routes reach addresses on this computer's own network", now.private_network),
        ("witness", "put your stake behind its answers as a domain witness", now.witness),
        ("bounty_auto", "take bounty steps for you", now.bounty_auto),
    ] {
        if !was && settings.get(k).is_some_and(|v| v.as_bool() != Some(false) && !v.is_null()) {
            raised.push(what.to_string());
        }
    }
    (!raised.is_empty()).then(|| raised.join(", and "))
}

/// The arguments `a` with an older name a command still takes put under its name now, so the owner's question and the
/// command read the same value.
pub fn under_current_names(cmd: &str, mut a: Value) -> Value {
    if cmd == "agent_create" && a.get("cap_usdc").is_none_or(Value::is_null) {
        if let Some(cap) = a.get("cap_unb").cloned().filter(|v| !v.is_null()) {
            a["cap_usdc"] = cap;
        }
    }
    a
}

pub static OWNER_COMMANDS: &[OwnerCommand] = &[
    // ---- the node ----
    OwnerCommand {
        name: "identity",
        description: "This node's own address, the key that signs its writes and pays their gas, and whether this run made it.",
        input: none,
        returns: || r("Identity"),
        web: Web::Sent,
        sdk_ts: "identity",
        sdk_py: "identity",
        run: |node, _| Box::pin(async move { out(identity(node)?) }),
    },
    OwnerCommand {
        name: "link_status",
        description: "The owner's wallet this node is linked to, if any, and whether a sign-in is being waited on.",
        input: none,
        returns: || r("OwnerLink"),
        web: Web::Sent,
        sdk_ts: "linkStatus",
        sdk_py: "link_status",
        run: |node, _| Box::pin(async move { out(link::status(node)?) }),
    },
    OwnerCommand {
        name: "link_start",
        description: "Opens the website's sign-in in the owner's browser and waits for the wallet the owner signs with there.",
        input: none,
        returns: || r("LinkStart"),
        web: Web::Sent,
        sdk_ts: "linkStart",
        sdk_py: "link_start",
        run: |node, _| Box::pin(async move { out(link::start(node).await?) }),
    },
    OwnerCommand {
        name: "link_message",
        description: "Starts a sign-in with the owner's own wallet: the message that wallet signs (EIP-191) naming this node, and the nonce the node drew for it.",
        input: || args(json!({ "owner": s() }), &["owner"]),
        returns: || r("LinkMessage"),
        web: Web::Sent,
        sdk_ts: "linkMessage",
        sdk_py: "link_message",
        run: |node, a| Box::pin(async move { out(link::link_message(node, &arg::<String>(a, "owner")?)?) }),
    },
    OwnerCommand {
        name: "link_wallet",
        description: "Signs the owner in with what their own wallet signed of link_message's message: from then on the node is on the network, registers its identity, grants its agents' keys and lists what it learns.",
        input: || args(json!({ "owner": s(), "nonce": s(), "signature": s() }), &["owner", "nonce", "signature"]),
        returns: || r("OwnerLink"),
        web: Web::Asked,
        sdk_ts: "linkWallet",
        sdk_py: "link_wallet",
        run: |node, a| Box::pin(async move { out(link::link_wallet(node, &arg::<String>(a, "owner")?, &arg::<String>(a, "nonce")?, &arg::<String>(a, "signature")?)?) }),
    },
    OwnerCommand {
        name: "unlink",
        description: "Forgets the owner's signature, leaving the wallet itself untouched.",
        input: none,
        returns: empty,
        web: Web::Sent,
        sdk_ts: "unlink",
        sdk_py: "unlink",
        run: |node, _| Box::pin(async move { out(link::unlink(node)?) }),
    },
    OwnerCommand {
        name: "funding",
        description: "What the node's own key needs in USDC on Arc, which is also its gas: what it lacks for a write, what its identity registration needs once, and its deposit against the floor it keeps.",
        input: none,
        returns: || r("Funding"),
        web: Web::Sent,
        sdk_ts: "funding",
        sdk_py: "funding",
        run: |node, _| Box::pin(async move { out(link::funding(node).await?) }),
    },
    OwnerCommand {
        name: "money",
        description: "Everything the Money screen shows, in dollars: one balance (USDC at the node's address, its deposit, and the owner's account deposit while it pays for this node's agents), what agents can spend now, the smallest top-up that starts the node, each agent's daily limit and what it spent today, earnings (available in USDC, and the stake on routes in UNB points), and the page that adds funds. Sums are decimal strings.",
        input: none,
        returns: || r("Money"),
        web: Web::Sent,
        sdk_ts: "money",
        sdk_py: "money",
        run: |node, _| Box::pin(async move { out(money::of(node).await?) }),
    },
    OwnerCommand {
        name: "add_funds",
        description: "Opens the page that adds funds to this node in the owner's browser (card, Apple Pay or bank through Circle's Arc Onramp Kit, or USDC sent by hand), at the smallest top-up that starts it. The USDC lands at the node's address and the node deposits it itself. Answers the page and whether it opened.",
        input: none,
        returns: || r("AddFunds"),
        web: Web::Sent,
        sdk_ts: "addFunds",
        sdk_py: "add_funds",
        run: |node, _| Box::pin(async move { out(link::add_funds(node).await?) }),
    },
    OwnerCommand {
        name: "share_status",
        description: "Which routes the node lists by itself, today's listings against the day's cap, and where each route stands.",
        input: none,
        returns: || r("ShareStatus"),
        web: Web::Sent,
        sdk_ts: "shareStatus",
        sdk_py: "share_status",
        // Reading it says nothing of what the owner wants: a window reads it on opening My routes, whoever is looking.
        run: |node, _| Box::pin(async move { out(autolist::view_on(&node.chain)) }),
    },
    OwnerCommand {
        name: "share_approve",
        description: "The owner has looked at the routes waiting to be shared and lets the first listing go now, rather than a day after the node told them (R2.8).",
        input: none,
        returns: nothing,
        web: Web::Sent,
        sdk_ts: "shareApprove",
        sdk_py: "share_approve",
        run: |_, _| Box::pin(async move {
            autolist::previewed();
            out(())
        }),
    },
    OwnerCommand {
        name: "share_route",
        description: "Shares one route, even one delisted before, or keeps it off the network from now on. Turning it off delists nothing: what is listed stays listed until delist_route.",
        input: || args(json!({ "id": s(), "on": yes() }), &["id", "on"]),
        returns: || r("KeptRoute"),
        web: Web::Sent,
        sdk_ts: "shareRoute",
        sdk_py: "share_route",
        run: |node, a| Box::pin(async move { out(autolist::share_route(node, arg(a, "id")?, arg(a, "on")?)?) }),
    },
    OwnerCommand {
        name: "delist_all",
        description: "Delists every route this node lists and keeps each off the network until it is shared again, answering the ids delisted.",
        input: none,
        returns: || list(s()),
        web: Web::Sent,
        sdk_ts: "delistAll",
        sdk_py: "delist_all",
        run: |node, _| Box::pin(async move { out(autolist::delist_all(node).await?) }),
    },
    OwnerCommand {
        name: "node_info",
        description: "The node's name, its version, the port it answers on and whether it is a dev build.",
        input: none,
        returns: || r("NodeInfo"),
        web: Web::Sent,
        sdk_ts: "nodeInfo",
        sdk_py: "node_info",
        run: |node, _| Box::pin(async move { out(node_info(node)) }),
    },
    OwnerCommand {
        name: "sites",
        description: "The sites the node's browser has walked, the latest first.",
        input: none,
        returns: || list(r("Site")),
        web: Web::Sent,
        sdk_ts: "sites",
        sdk_py: "sites",
        run: |_, _| Box::pin(async move { out(sites()) }),
    },
    OwnerCommand {
        name: "sessions",
        description: "The sessions the node keeps for sites: how many cookies each holds and when it was last refreshed, never a value.",
        input: none,
        returns: || list(r("Session")),
        web: Web::Sent,
        sdk_ts: "sessions",
        sdk_py: "sessions",
        run: |_, _| Box::pin(async move { out(sessions()) }),
    },
    OwnerCommand {
        name: "forget_session",
        description: "Drops a site's kept session, so its next call walks the site again.",
        input: || args(json!({ "host": s() }), &["host"]),
        returns: nothing,
        web: Web::Sent,
        sdk_ts: "forgetSession",
        sdk_py: "forget_session",
        run: |_, a| Box::pin(async move { out(forget_session(arg(a, "host")?)?) }),
    },
    OwnerCommand {
        name: "settings",
        description: "The owner's settings.",
        input: none,
        returns: || r("Settings"),
        web: Web::Sent,
        sdk_ts: "settings",
        sdk_py: "settings",
        run: |_, _| Box::pin(async move { out(settings()) }),
    },
    OwnerCommand {
        name: "terms_text",
        description: "The terms of service and privacy policy this node asks its owner to acknowledge, as they are written.",
        input: none,
        returns: || r("TermsText"),
        web: Web::Sent,
        sdk_ts: "termsText",
        sdk_py: "terms_text",
        run: |_, _| Box::pin(async move { out(terms::text()) }),
    },
    OwnerCommand {
        name: "accept_terms",
        description: "Records that the owner was shown the current terms, and their answer on the network: `keep_off` keeps the node off it, else it joins. Answers the settings as kept.",
        input: || args(json!({ "keep_off": yes() }), &["keep_off"]),
        returns: || r("Settings"),
        web: Web::Sent,
        sdk_ts: "acceptTerms",
        sdk_py: "accept_terms",
        run: |_, a| Box::pin(async move { out(accept_terms(arg(a, "keep_off")?)?) }),
    },
    OwnerCommand {
        name: "save_settings",
        description: "Checks and keeps the owner's settings, answering them as kept.",
        input: || args(json!({ "settings": apischema::settings(true) }), &["settings"]),
        returns: || r("Settings"),
        web: Web::Asked,
        sdk_ts: "saveSettings",
        sdk_py: "save_settings",
        run: |_, a| Box::pin(async move { out(save_settings(arg(a, "settings")?)?) }),
    },
    // ---- routes ----
    OwnerCommand {
        name: "routes",
        description: "Every route the node keeps, with its steps, its record of calls and its listing.",
        input: none,
        returns: || list(r("KeptRoute")),
        web: Web::Sent,
        sdk_ts: "routes",
        sdk_py: "routes",
        run: |_, _| Box::pin(async move { out(routes()) }),
    },
    OwnerCommand {
        name: "delete_route",
        description: "Deletes a kept route.",
        input: route_id,
        returns: nothing,
        web: Web::Sent,
        sdk_ts: "deleteRoute",
        sdk_py: "delete_route",
        run: |_, a| Box::pin(async move { out(delete_route(arg(a, "id")?)?) }),
    },
    OwnerCommand {
        name: "call_route",
        description: "Runs a kept route as the owner, with no fee.",
        input: || args(json!({ "id": s(), "inputs": { "type": ["object", "null"], "additionalProperties": s() } }), &["id"]),
        returns: || r("OwnerCallResult"),
        web: Web::Sent,
        sdk_ts: "callRoute",
        sdk_py: "call_route",
        run: |node, a| Box::pin(async move { out(call_route(node, arg(a, "id")?, arg::<Option<_>>(a, "inputs")?.unwrap_or_default()).await?) }),
    },
    OwnerCommand {
        name: "activity",
        description: "What happened on the node, the latest first: the last 200 lines unless limit says how many.",
        input: || args(json!({ "limit": { "type": ["integer", "null"] } }), &[]),
        returns: || list(r("Activity")),
        web: Web::Sent,
        sdk_ts: "activity",
        sdk_py: "activity",
        run: |_, a| Box::pin(async move { out(activity(arg(a, "limit")?)) }),
    },
    // ---- agents ----
    OwnerCommand {
        name: "agents_list",
        description: "The agent keys made on this node.",
        input: none,
        returns: || list(r("Agent")),
        web: Web::Sent,
        sdk_ts: "agents",
        sdk_py: "agents_list",
        run: |_, _| Box::pin(async move { out(agents_list()) }),
    },
    OwnerCommand {
        name: "agent_create",
        description: "Makes an agent key with its cap an epoch in USDC and its lifetime in days, authorises it on the chain, and answers its setup once.",
        input: || {
            args(
                json!({ "name": s(), "cap_usdc": num(), "days": { "type": "integer" },
                    "cap_unb": { "type": "number", "description": "@deprecated The same cap as cap_usdc, under its name from before fees were USDC: send cap_usdc." } }),
                &["name", "cap_usdc", "days"],
            )
        },
        returns: || r("NewAgent"),
        web: Web::Asked,
        sdk_ts: "createAgent",
        sdk_py: "agent_create",
        // `cap_unb` is read as well as named in the input, which still lists it for older clients; `owner()` has
        // already copied it to `cap_usdc` (`under_current_names`).
        run: |node, a| {
            Box::pin(async move {
                let cap = arg::<Option<f64>>(a, "cap_usdc")?.or(arg::<Option<f64>>(a, "cap_unb")?).ok_or_else(|| OwnerError::Failed("cap_usdc: the key's cap a day, in USDC".into()))?;
                out(agent_create(node, arg(a, "name")?, cap, arg(a, "days")?).await?)
            })
        },
    },
    OwnerCommand {
        name: "agent_revoke",
        description: "Revokes an agent key here at once, then on the chain.",
        input: || args(json!({ "index": { "type": "integer" } }), &["index"]),
        returns: || r("Agent"),
        web: Web::Sent,
        sdk_ts: "revokeAgent",
        sdk_py: "agent_revoke",
        run: |node, a| Box::pin(async move { out(agent_revoke(node, arg(a, "index")?).await?) }),
    },
    OwnerCommand {
        name: "card_limit",
        description: "Sets what agents may pay with a card on one site without asking you, a payment and a day (spec §103): past either, or with no amount stated, the node asks. A per_payment of 0 takes the limit away, so every payment asks again.",
        input: || args(json!({ "card": s(), "site": s(), "per_payment": num(), "per_day": num() }), &["card", "site", "per_payment", "per_day"]),
        returns: || apischema::or_null(r("CardLimit")),
        web: Web::Asked,
        sdk_ts: "setCardLimit",
        sdk_py: "card_limit",
        run: |node, a| Box::pin(async move {
            let keep = crate::rootkey::vault_keep(node.key().map(|k| k as &dyn unbrowse_core::KeyStore))?;
            out(crate::vault::set_card_limit(&keep, &arg::<String>(a, "card")?, &arg::<String>(a, "site")?, arg(a, "per_payment")?, arg(a, "per_day")?, "You")?)
        }),
    },
    OwnerCommand {
        name: "card_limits",
        description: "What agents may pay with each card on each site without asking, and what went out today.",
        input: none,
        returns: || list(r("CardLimit")),
        web: Web::Sent,
        sdk_ts: "cardLimits",
        sdk_py: "card_limits",
        run: |node, _| Box::pin(async move {
            let keep = crate::rootkey::vault_keep(node.key().map(|k| k as &dyn unbrowse_core::KeyStore))?;
            out(crate::vault::card_limits(&keep))
        }),
    },
    OwnerCommand {
        name: "agent_set_cap",
        description: "Sets what an agent key may spend an epoch, in USDC, under Advanced: the node keeps it at every renewal and grants it on the chain at once. The node's own key starts at 5 USDC an epoch (agent.key_cap).",
        input: || args(json!({ "index": { "type": "integer" }, "cap_usdc": num() }), &["index", "cap_usdc"]),
        returns: || r("Agent"),
        web: Web::Asked,
        sdk_ts: "setAgentCap",
        sdk_py: "agent_set_cap",
        run: |node, a| Box::pin(async move { out(agent_set_cap(node, arg(a, "index")?, arg(a, "cap_usdc")?)?) }),
    },
    OwnerCommand {
        name: "wallet_grant",
        description: "One wallet owning several nodes (spec §76.1): the calls the owner's wallet sends so this node's agent keys pay from the wallet's deposit, one authorizeAgent each at the key's cap and expiry, and the wallet's deposit. The node can't send them, since a grant is the wallet's own; once the chain has them, the node's vouchers name the wallet as payer.",
        input: none,
        returns: || r("WalletGrant"),
        web: Web::Sent,
        sdk_ts: "walletGrant",
        sdk_py: "wallet_grant",
        run: |node, _| Box::pin(async move { out(owner_nodes::grant(node).await?) }),
    },
    OwnerCommand {
        name: "wallet_renew",
        description: "Renews the owner's wallet's grants to this node's agent keys in one step before they run out (spec §76.2 item 3): opens the sign-in page in its renewal mode, which sends them all from the wallet, and answers its url and the same calls for a wallet of the owner's own. Each grant runs to its key's expiry, 30 days on; none is made without one.",
        input: none,
        returns: || r("WalletRenew"),
        web: Web::Sent,
        sdk_ts: "walletRenew",
        sdk_py: "wallet_renew",
        run: |node, _| Box::pin(async move { out(link::renew(node).await?) }),
    },
    OwnerCommand {
        name: "owner_nodes",
        description: "The owner's wallet, its deposit, and every agent key it granted, on this node and its others: each spends from the one deposit up to its own cap, and this node's are marked.",
        input: none,
        returns: || r("OwnerNodes"),
        web: Web::Sent,
        sdk_ts: "ownerNodes",
        sdk_py: "owner_nodes",
        run: |node, _| Box::pin(async move { out(owner_nodes::list(node).await?) }),
    },
    // ---- the vault ----
    OwnerCommand {
        name: "vault_list",
        description: "The logins in the vault, never a password.",
        input: none,
        returns: || list(r("VaultLogin")),
        web: Web::Sent,
        sdk_ts: "vaultList",
        sdk_py: "vault_list",
        run: |_, _| Box::pin(async move { out(vault_list()) }),
    },
    OwnerCommand {
        name: "vault_add",
        description: "Saves a login: a derived one's password is made from the root key, a stored one keeps the password given.",
        input: || {
            args(json!({ "site": s(), "account": s(), "kind": { "type": "string", "enum": ["derived", "stored"] }, "password": { "type": ["string", "null"] } }), &[
                "site", "account", "kind",
            ])
        },
        returns: || r("VaultLogin"),
        web: Web::Sent,
        sdk_ts: "vaultAdd",
        sdk_py: "vault_add",
        run: |node, a| Box::pin(async move { out(vault_add(node, arg(a, "site")?, arg(a, "account")?, arg(a, "kind")?, arg(a, "password")?)?) }),
    },
    OwnerCommand {
        name: "vault_remove",
        description: "Removes a login from the vault.",
        input: login,
        returns: nothing,
        web: Web::Sent,
        sdk_ts: "vaultRemove",
        sdk_py: "vault_remove",
        run: |node, a| Box::pin(async move { out(vault_remove(node, arg(a, "site")?, arg(a, "account")?)?) }),
    },
    OwnerCommand {
        name: "vault_reveal",
        description: "A login's password, in the clear.",
        input: login,
        returns: s,
        web: Web::Asked,
        sdk_ts: "vaultReveal",
        sdk_py: "vault_reveal",
        run: |node, a| Box::pin(async move { out(vault_reveal(node, arg(a, "site")?, arg(a, "account")?)?) }),
    },
    OwnerCommand {
        name: "vault_rotate",
        description: "Moves a derived login on to its next password; the old one is gone.",
        input: login,
        returns: || r("VaultLogin"),
        web: Web::Sent,
        sdk_ts: "vaultRotate",
        sdk_py: "vault_rotate",
        run: |_, a| Box::pin(async move { out(vault_rotate(arg(a, "site")?, arg(a, "account")?)?) }),
    },
    OwnerCommand {
        name: "vault_code",
        description: "Keeps a login's one-time code key, so agents fill its codes and no one reads them.",
        input: || args(json!({ "site": s(), "account": s(), "key": s() }), &["site", "account", "key"]),
        returns: || r("VaultLogin"),
        web: Web::Sent,
        sdk_ts: "vaultCode",
        sdk_py: "vault_code",
        run: |node, a| {
            Box::pin(async move {
                out(vault::set_code(&node_vault(node)?, &arg::<String>(a, "site")?, &arg::<String>(a, "account")?, &arg::<String>(a, "key")?, "You")?)
            })
        },
    },
    OwnerCommand {
        name: "vault_import",
        description: "Imports the logins of a browser's or a password manager's export, counting the rows it left out by why.",
        input: || args(json!({ "csv": s() }), &["csv"]),
        returns: || r("VaultImport"),
        web: Web::Sent,
        sdk_ts: "vaultImport",
        sdk_py: "vault_import",
        run: |node, a| Box::pin(async move { out(vault_import(node, arg(a, "csv")?).await?) }),
    },
    // ---- passkeys ----
    OwnerCommand {
        name: "passkeys",
        description: "The passkeys the node keeps, whether it makes them, and the sites it never does.",
        input: none,
        returns: || r("Passkeys"),
        web: Web::Never,
        sdk_ts: "passkeys",
        sdk_py: "passkeys",
        run: |_, _| Box::pin(async move { out(serde_json::json!({ "on": passkey::enabled(), "never": passkey::never(), "passkeys": passkey::list() })) }),
    },
    OwnerCommand {
        name: "passkey_never",
        description: "Keeps passkeys off one site, or allows them there again, answering the site as the node keeps it.",
        input: || args(json!({ "site": s(), "never": { "type": ["boolean", "null"] } }), &["site"]),
        returns: s,
        web: Web::Never,
        sdk_ts: "passkeyNever",
        sdk_py: "passkey_never",
        run: |_, a| Box::pin(async move { out(passkey::set_never(&arg::<String>(a, "site")?, arg::<Option<bool>>(a, "never")?.unwrap_or(true))?) }),
    },
    OwnerCommand {
        name: "passkey_remove",
        description: "Deletes a kept passkey by its id.",
        input: || args(json!({ "id": s() }), &["id"]),
        returns: s,
        web: Web::Never,
        sdk_ts: "passkeyRemove",
        sdk_py: "passkey_remove",
        run: |_, a| Box::pin(async move { out(passkey::remove(&arg::<String>(a, "id")?, "You")?) }),
    },
    OwnerCommand {
        name: "passkey_enrol",
        description: "Keeps the next passkey a site makes for some minutes, in the node's browser for it or in another one at a DevTools address.",
        input: passkey_browser_args,
        returns: || r("PasskeyArmed"),
        web: Web::Never,
        sdk_ts: "passkeyEnrol",
        sdk_py: "passkey_enrol",
        run: |node, a| {
            Box::pin(async move {
                let (site, cdp, minutes) = (arg::<String>(a, "site")?, arg::<Option<String>>(a, "cdp")?, arg::<Option<u64>>(a, "minutes")?.unwrap_or(10));
                in_passkey_browser(node, site, cdp, minutes, true).await
            })
        },
    },
    OwnerCommand {
        name: "passkey_use",
        description: "Holds a site's passkeys in a browser the node doesn't run, at a DevTools address, answering how many it holds.",
        input: passkey_browser_args,
        returns: || json!({ "type": "object", "properties": { "held": { "type": "integer" } }, "required": ["held"], "additionalProperties": false }),
        web: Web::Never,
        sdk_ts: "passkeyUse",
        sdk_py: "passkey_use",
        run: |node, a| {
            Box::pin(async move {
                let (site, cdp, minutes) = (arg::<String>(a, "site")?, arg::<Option<String>>(a, "cdp")?, arg::<Option<u64>>(a, "minutes")?.unwrap_or(10));
                in_passkey_browser(node, site, cdp, minutes, false).await
            })
        },
    },
    // ---- the recovery phrase ----
    OwnerCommand {
        name: "wallet_phrase",
        description: "The node's recovery phrase, for the owner to write down and keep off this machine. 12 words are seed words: they open this node's wallet, the same address, in any wallet app, and bring the node back. 24 words are an older node's key: they bring back this node only, and its wallet goes into a wallet app through wallet_export.",
        input: none,
        returns: s,
        web: Web::Asked,
        sdk_ts: "walletPhrase",
        sdk_py: "wallet_phrase",
        run: |node, _| Box::pin(async move { out(wallet_phrase(node)?) }),
    },
    OwnerCommand {
        name: "wallet_restore",
        description: "Brings back the root key its words make, keeping the key it replaces: 12 seed words, or an older node's 24 words.",
        input: || args(json!({ "words": s() }), &["words"]),
        returns: || r("Restored"),
        web: Web::Asked,
        sdk_ts: "walletRestore",
        sdk_py: "wallet_restore",
        run: |node, a| Box::pin(async move { out(wallet_restore(node, arg(a, "words")?)?) }),
    },
    OwnerCommand {
        name: "wallet_export",
        description: "An encrypted backup of this node's key, its wallet with the identity, deposit, stake and earnings on it, under the owner's passphrase (10 characters or more): an Ethereum keystore file, which any wallet that imports one also opens.",
        input: || args(json!({ "passphrase": s() }), &["passphrase"]),
        returns: || r("KeyBackup"),
        web: Web::Asked,
        sdk_ts: "walletExport",
        sdk_py: "wallet_export",
        run: |node, a| Box::pin(async move { out(wallet_export(node, arg(a, "passphrase")?)?) }),
    },
    OwnerCommand {
        name: "wallet_import",
        description: "Brings back the key an encrypted backup holds, opened with its passphrase, on this machine or a new one, keeping the key it replaces. Sign in again after: a sign-in names the key it was made for.",
        input: || args(json!({ "backup": s(), "passphrase": s() }), &["backup", "passphrase"]),
        returns: || r("Restored"),
        web: Web::Asked,
        sdk_ts: "walletImport",
        sdk_py: "wallet_import",
        run: |node, a| Box::pin(async move { out(wallet_import(node, arg(a, "backup")?, arg(a, "passphrase")?)?) }),
    },
    // ---- the owner's yes on a node with no screen ----
    OwnerCommand {
        name: "confirmations",
        description: "The questions a node with no screen to show a dialog on waits on the owner's yes for, each with its id and the seconds it has left: what `unbrowse-node confirm` shows on the owner's terminal.",
        input: none,
        returns: || list(json!({ "type": "object", "properties": { "id": s(), "question": s(), "seconds_left": { "type": "integer" } }, "required": ["id", "question", "seconds_left"], "additionalProperties": false })),
        web: Web::Never,
        sdk_ts: "confirmations",
        sdk_py: "confirmations",
        run: |_, _| Box::pin(async move { out(crate::owner_dialog::confirmations()) }),
    },
    OwnerCommand {
        name: "confirm",
        description: "Answers one of the questions confirmations lists: with the owner passphrase (set with `unbrowse-node passphrase`) it is allowed, with none it is refused. A wrong passphrase leaves it waiting, three times at most, and five wrong in a row lock every question for 15 minutes. `unbrowse-node confirm` sends it from the owner's terminal: never put the passphrase where an agent reads it.",
        input: || args(json!({ "id": s(), "passphrase": { "type": ["string", "null"] } }), &["id"]),
        returns: s,
        web: Web::Never,
        sdk_ts: "confirm",
        sdk_py: "confirm",
        run: |_, a| Box::pin(async move { out(crate::owner_dialog::confirm(arg(a, "id")?, arg(a, "passphrase")?).await?) }),
    },
    // ---- the chain and the wallet ----
    OwnerCommand {
        name: "chain_status",
        description: "Whether the chain is up, the network the node runs on, and the contracts it uses there.",
        input: none,
        returns: || r("ChainStatus"),
        web: Web::Sent,
        sdk_ts: "chainStatus",
        sdk_py: "chain_status",
        run: |node, _| Box::pin(async move { out(chain_status(node)) }),
    },
    OwnerCommand {
        name: "wallet",
        description: "The owner's wallet on the chain: what it holds, the deposit, its stake on routes, earnings, and the node's fee and how it is split.",
        input: none,
        returns: || r("Wallet"),
        web: Web::Sent,
        sdk_ts: "wallet",
        sdk_py: "wallet",
        run: |node, _| Box::pin(async move { out(wallet(node).await?) }),
    },
    OwnerCommand {
        name: "faucet",
        description: "Mints test USDC and test UNB to the owner, answering the transaction.",
        input: amount,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "faucet",
        sdk_py: "faucet",
        run: |node, a| Box::pin(async move { out(faucet(node, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "deposit",
        description: "Moves USDC from the wallet into the agents' deposit in Settlement, answering the transaction.",
        input: amount,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "deposit",
        sdk_py: "deposit",
        run: |node, a| Box::pin(async move { out(deposit(node, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "request_withdraw",
        description: "Asks to take USDC out of the deposit, which withdraw completes two epochs later.",
        input: amount,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "requestWithdraw",
        sdk_py: "request_withdraw",
        run: |node, a| Box::pin(async move { out(request_withdraw(node, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "withdraw",
        description: "Completes a withdrawal whose two epochs have passed, answering the transaction.",
        input: none,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "withdraw",
        sdk_py: "withdraw",
        run: |node, _| Box::pin(async move { out(withdraw(node).await?) }),
    },
    OwnerCommand {
        name: "withdraw_earned",
        description: "Withdraws everything the wallet has earned, paid in full in USDC with nothing left to vest, to the owner's linked wallet once confirmed, else the node's, answering the transaction, or an empty string when nothing was earned.",
        input: none,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "withdrawEarned",
        sdk_py: "withdraw_earned",
        run: |node, _| Box::pin(async move { out(withdraw_earned(node).await?) }),
    },
    OwnerCommand {
        name: "stake_route",
        description: "Stakes UNB on any route, answering the transaction: the wallet's own free UNB in Settlement first, the rest a top-up from the wallet. It earns its share of all the route's contributor fees from the epoch after this wallet first checks the route, and keeps counting until taken off; its weight is fixed at that first check, more the earlier the route is in its use. The node's verifier checks the routes it stakes on.",
        input: || args(json!({ "id": s(), "amount": num() }), &["id", "amount"]),
        returns: tx,
        web: Web::Sent,
        sdk_ts: "stakeRoute",
        sdk_py: "stake_route",
        run: |node, a| Box::pin(async move { out(stake_route(node, arg(a, "id")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "unstake_route",
        description: "Takes UNB of stake off a route at once, answering the transaction: it stops earning now and cools one epoch before release_route frees it, and the node frees and withdraws it by itself then; what it earned stays to collect.",
        input: || args(json!({ "id": s(), "amount": num() }), &["id", "amount"]),
        returns: tx,
        web: Web::Sent,
        sdk_ts: "unstakeRoute",
        sdk_py: "unstake_route",
        run: |node, a| Box::pin(async move { out(unstake_route(node, arg(a, "id")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "collect_pool",
        description: "Collects what the stake on a route earned from its pool, answering the transaction: paid in full in USDC, to withdraw at once with withdraw_earned.",
        input: route_id,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "collectPool",
        sdk_py: "collect_pool",
        run: |node, a| Box::pin(async move { out(collect_pool(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "release_route",
        description: "Frees stake taken off a route once it has cooled one epoch, answering the transaction: its UNB is then free to withdraw (withdraw_unb) or stake again.",
        input: route_id,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "releaseRoute",
        sdk_py: "release_route",
        run: |node, a| Box::pin(async move { out(release_route(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "check_route",
        description: "Checks a route this node stakes on now: a paid fetch of another identity's entry there at its price, claimed by this node at once, which makes the stake count from the next epoch's close until it is taken off, and fixes the weight of stake staked before it. The verifier does this on its own for stake never checked. `inputs` fill the route's inputs when its body names no defaults. Paid from the owner's wallet's deposit, the check is the wallet's (spec §76.2 item 2).",
        input: || args(json!({ "id": s(), "inputs": { "type": ["object", "null"], "additionalProperties": s() } }), &["id"]),
        returns: || r("Checked"),
        web: Web::Sent,
        sdk_ts: "checkRoute",
        sdk_py: "check_route",
        run: |node, a| Box::pin(async move { out(check_route(node, arg(a, "id")?, arg::<Option<_>>(a, "inputs")?.unwrap_or_default()).await?) }),
    },
    OwnerCommand {
        name: "earnings",
        description: "What the wallet earned, by where it came from: from serving (the serving share of lines that named this node), from staking (route pools its stake earned, which is how a lister earns from the routes it lists: an entry's contributor share goes whole to its route's pool), and from the stake positions it holds, each with what is still to collect, in USDC; and what it can withdraw now and has withdrawn. Nothing vests.",
        input: none,
        returns: || r("Earnings"),
        web: Web::Sent,
        sdk_ts: "earnings",
        sdk_py: "earnings",
        run: |node, _| Box::pin(async move { out(earnings::of(&node.chain, chain::owner_address(node.key()?)?).await?) }),
    },
    OwnerCommand {
        name: "collect_earnings",
        description: "Collects everything still to collect: what this wallet's stake earned on each route's pool, and the fees of each stake position it holds. Each is paid in full in USDC at once. Answers the transactions.",
        input: none,
        returns: || list(s()),
        web: Web::Sent,
        sdk_ts: "collectEarnings",
        sdk_py: "collect_earnings",
        run: |node, _| {
            Box::pin(async move {
                let txs = earnings::collect_all(&node.chain, node.key()?).await?;
                node.events.emit("activity", ());
                out(txs)
            })
        },
    },
    OwnerCommand {
        name: "earn_from_use",
        description: "Earn from routes I use, the one earning switch (spec §74, §76.1 item 3): on with the budget the owner gives, the most UNB the node stakes on the routes its agents use or pick, or off. It starts at 0: turning it on without a budget above 0 is refused, naming the budget, because the node never picks one. Answers the budget and what the stake risks.",
        input: || args(json!({ "on": yes(), "budget_unb": { "type": ["number", "null"] } }), &["on"]),
        returns: || r("Earning"),
        web: Web::Sent,
        sdk_ts: "earnFromUse",
        sdk_py: "earn_from_use",
        run: |node, a| {
            Box::pin(async move {
                let e = earn_from_use(arg(a, "on")?, arg(a, "budget_unb")?)?;
                node.events.emit("activity", ());
                out(e)
            })
        },
    },
    OwnerCommand {
        name: "backing",
        description: "The routes and entries this wallet backs with stake, which of them it staked on by its agents' use or pick (Earn from routes I use), the budget, and the risk: nothing can take the stake, so its only risk is the route losing its demand.",
        input: none,
        returns: || r("Backing"),
        web: Web::Sent,
        sdk_ts: "backing",
        sdk_py: "backing",
        run: |node, _| Box::pin(async move { out(backing(node).await?) }),
    },
    OwnerCommand {
        name: "withdraw_unb",
        description: "Withdraws the wallet's own UNB that is off its routes, stake that cooled one epoch and was freed, answering the transaction. There is no second wait: the cooling was it.",
        input: none,
        returns: tx,
        web: Web::Sent,
        sdk_ts: "withdrawUnb",
        sdk_py: "withdraw_unb",
        run: |node, _| Box::pin(async move { out(withdraw_unb(node).await?) }),
    },
    OwnerCommand {
        name: "positions",
        description: "The stake positions the wallet holds (docs/STAKE-ROUTES.md rule 10): each an NFT holding stake on one route through its own wallet, with its route, its stake and whether it counts, its pool fees not yet collected, the USDC its wallet holds to pay out, and stake cooling. Empty on a deployment without route positions.",
        input: none,
        returns: || list(r("Position")),
        web: Web::Sent,
        sdk_ts: "positions",
        sdk_py: "positions",
        run: |node, _| Box::pin(async move { out(positions(node).await?) }),
    },
    OwnerCommand {
        name: "collect_position",
        description: "Collects a stake position's fees and pays the wallet all the USDC its position's wallet earned, answering the transaction, or an empty string when there was nothing. Only the position's holder may.",
        input: || args(json!({ "id": { "type": "integer", "minimum": 1 } }), &["id"]),
        returns: tx,
        web: Web::Sent,
        sdk_ts: "collectPosition",
        sdk_py: "collect_position",
        run: |node, a| Box::pin(async move { out(collect_position(node, arg(a, "id")?).await?) }),
    },
    // ---- domains (R4.14, R4.15) ----
    OwnerCommand {
        name: "domain_prove_http",
        description: "A site owner's proof of its domain by HTTP witnesses (R4.15): the file to serve at https://<domain>/.well-known/unbrowse-escrow naming this node's wallet, whether the site serves it now, and the deposit. With send, the request is sent (refused while the site doesn't serve the wallet) and the node tracks it: five drawn witnesses fetch the file, and three naming the wallet bind the domain.",
        input: || args(json!({ "domain": s(), "send": yes() }), &["domain"]),
        returns: || r("DomainProof"),
        web: Web::Sent,
        sdk_ts: "domainProveHttp",
        sdk_py: "domain_prove_http",
        run: |node, a| Box::pin(async move { out(witness::prove_http(node, arg(a, "domain")?, arg::<Option<bool>>(a, "send")?.unwrap_or(false)).await?) }),
    },
    OwnerCommand {
        name: "domain_status",
        description: "Who a domain's wallet is and how it was proven (DNSSEC or HTTP witnesses), when its escrow is released, the escrow and the backlog an HTTP proof never releases, whether a re-check is open, whether its owner may set an execute price and hosts, and its open or binding round.",
        input: || args(json!({ "domain": s() }), &["domain"]),
        returns: || r("DomainStatus"),
        web: Web::Sent,
        sdk_ts: "domainStatus",
        sdk_py: "domain_status",
        run: |node, a| Box::pin(async move { out(witness::status(node, arg(a, "domain")?).await?) }),
    },
    OwnerCommand {
        name: "advance_day",
        description: "Moves the devnet's clock one epoch forward.",
        input: none,
        returns: nothing,
        web: Web::Sent,
        sdk_ts: "advanceDay",
        sdk_py: "advance_day",
        run: |node, _| Box::pin(async move { out(advance_day(node).await?) }),
    },
    OwnerCommand {
        name: "list_route",
        description: "Lists a route on the network at the node's fee, so other nodes' agents can fetch it.",
        input: route_id,
        returns: || r("KeptRoute"),
        web: Web::Sent,
        sdk_ts: "listRoute",
        sdk_py: "list_route",
        run: |node, a| Box::pin(async move { out(list_route(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "set_pricing",
        description: "Sets the node's one fee for all its routes, in USDC, and whether demand may move it between a floor and a ceiling.",
        input: || args(json!({ "fee": num(), "auto": yes(), "floor": num(), "ceiling": num() }), &["fee", "auto", "floor", "ceiling"]),
        returns: || r("Pricing"),
        web: Web::Sent,
        sdk_ts: "setPricing",
        sdk_py: "set_pricing",
        run: |node, a| Box::pin(async move { out(set_pricing(node, arg(a, "fee")?, arg(a, "auto")?, arg(a, "floor")?, arg(a, "ceiling")?).await?) }),
    },
    OwnerCommand {
        name: "delist_route",
        description: "Delists a route and keeps it off the network until it is shared again.",
        input: route_id,
        returns: || r("KeptRoute"),
        web: Web::Sent,
        sdk_ts: "delistRoute",
        sdk_py: "delist_route",
        run: |node, a| Box::pin(async move { out(delist_route(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "hold_route",
        description: "Says on the chain that this node holds a route, or no longer does.",
        input: || args(json!({ "id": s(), "on": yes() }), &["id", "on"]),
        returns: nothing,
        web: Web::Sent,
        sdk_ts: "holdRoute",
        sdk_py: "hold_route",
        run: |node, a| Box::pin(async move { out(hold_route(node, arg(a, "id")?, arg(a, "on")?).await?) }),
    },
    OwnerCommand {
        name: "routes_on_chain",
        description: "What the chain says of each kept route: whether it is listed and live, its fee, and whether this node holds it.",
        input: none,
        returns: || list(r("RouteChain")),
        web: Web::Sent,
        sdk_ts: "routesOnChain",
        sdk_py: "routes_on_chain",
        run: |node, _| Box::pin(async move { out(routes_on_chain(node).await?) }),
    },
    OwnerCommand {
        name: "agents_spend",
        description: "What each agent key has spent this epoch, against its cap.",
        input: none,
        returns: || list(r("AgentSpend")),
        web: Web::Sent,
        sdk_ts: "agentsSpend",
        sdk_py: "agents_spend",
        run: |node, _| Box::pin(async move { out(agents_spend(node).await?) }),
    },
    OwnerCommand {
        name: "claim_now",
        description: "Claims what the node's routes earned this epoch and the last, worth its gas or not, answering how many claims went through.",
        input: none,
        returns: || json!({ "type": "integer" }),
        web: Web::Sent,
        sdk_ts: "claimNow",
        sdk_py: "claim_now",
        run: |node, _| Box::pin(async move { out(claim_now(node).await?) }),
    },
    OwnerCommand {
        name: "board",
        description: "The contributors' leaderboard, from the chain's own logs.",
        input: none,
        returns: || list(r("BoardRow")),
        web: Web::Sent,
        sdk_ts: "board",
        sdk_py: "board",
        run: |node, _| Box::pin(async move { out(board(node).await?) }),
    },
    OwnerCommand {
        name: "entries",
        description: "Every route listed on the chain with its live entries, the default first and unverified ones tagged, ranked by this node from the chain's own record. `site` keeps one site's.",
        input: || args(json!({ "site": s() }), &[]),
        returns: || list(r("RouteEntries")),
        web: Web::Sent,
        sdk_ts: "entries",
        sdk_py: "entries",
        run: |node, a| Box::pin(async move { out(crate::api::entries(node, arg::<Option<String>>(a, "site")?.as_deref()).await?) }),
    },
    OwnerCommand {
        name: "open_link",
        description: "What an unbrowse:// link names: a site's routes, or one route, as the network lists them and the chain proves them. Calls nothing and pays nothing.",
        input: || args(json!({ "link": s() }), &["link"]),
        returns: || r("LinkPreview"),
        web: Web::Sent,
        sdk_ts: "openLink",
        sdk_py: "open_link",
        run: |node, a| Box::pin(async move { out(crate::api::do_open(node, &arg::<String>(a, "link")?).await.map_err(|(_, why)| why)?) }),
    },
    // ---- bounties (spec §80): UNB staked on a route that doesn't exist yet ----
    OwnerCommand {
        name: "bounty_post",
        description: "Stakes UNB from the wallet on an intent no route answers yet (\"index facebook\"), a whole number of 1,000 UNB, with no fee and no deadline. Only the owner's own passed paid call to a route a builder reports for it releases it: half to that builder, the rest staked on the route in the owner's name. Each report must be verified or declined within 30 epochs, or anyone may burn the stake.",
        input: || args(json!({ "intent": s(), "amount": num() }), &["intent", "amount"]),
        returns: || r("BountyDone"),
        web: Web::Sent,
        sdk_ts: "bountyPost",
        sdk_py: "bounty_post",
        run: |node, a| Box::pin(async move { out(bounty::post(node, arg(a, "intent")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_report",
        description: "Reports a route this node lists (or an entry id of the wallet's) against one bounty stake, as the answer to its intent. It posts nothing and nobody judges it; the wallet holds one live report on a stake. Only the stake's poster's own named call to the entry releases the stake.",
        input: || args(json!({ "id": bounty_id(), "route": s() }), &["id", "route"]),
        returns: || r("BountyDone"),
        web: Web::Sent,
        sdk_ts: "bountyReport",
        sdk_py: "bounty_report",
        run: |node, a| Box::pin(async move { out(bounty::report(node, arg(a, "id")?, arg(a, "route")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_verify",
        description: "The owner's word to release one of its open bounty stakes on a live report: the node's next passed paid call from the owner's wallet to that report's entry names the stake and the report in its receipt line, and the stake is released when that line is claimed. Nothing is sent now. A declined report never releases; calls that name nothing, and anyone else's, never count.",
        input: || args(json!({ "id": bounty_id(), "report": { "type": "integer", "minimum": 1 } }), &["id", "report"]),
        returns: || r("BountyDone"),
        web: Web::Asked,
        sdk_ts: "bountyVerify",
        sdk_py: "bounty_verify",
        run: |node, a| Box::pin(async move { out(bounty::verify(node, arg(a, "id")?, arg(a, "report")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_decline",
        description: "Declines one live report on one of the owner's open bounty stakes, or, when `report` is null, every live report on it in one batch decline: one transaction, free, final, public, and it stops those reports' silence burn.",
        input: || args(json!({ "id": bounty_id(), "report": { "type": ["integer", "null"] } }), &["id"]),
        returns: || r("BountyDone"),
        web: Web::Asked,
        sdk_ts: "bountyDecline",
        sdk_py: "bounty_decline",
        run: |node, a| Box::pin(async move { out(bounty::decline(node, arg(a, "id")?, arg(a, "report")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_withdraw",
        description: "Withdraws one of the owner's open bounty stakes: the first call asks (the unstake period, 30 epochs), the next one after it takes the UNB back, once a batch decline answers every report filed before the ask. Reports filed after the ask neither hold it up nor can burn it; a release inside the wait still pays.",
        input: || args(json!({ "id": bounty_id() }), &["id"]),
        returns: || r("BountyDone"),
        web: Web::Sent,
        sdk_ts: "bountyWithdraw",
        sdk_py: "bounty_withdraw",
        run: |node, a| Box::pin(async move { out(bounty::withdraw(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_list",
        description: "Every bounty stake on the network, newest first, each with its amount, state, reports, silence deadline and withdrawal; `mine` keeps the owner's own.",
        input: || args(json!({ "mine": { "type": ["boolean", "null"] } }), &[]),
        returns: || list(r("BountyView")),
        web: Web::Sent,
        sdk_ts: "bountyList",
        sdk_py: "bounty_list",
        run: |node, a| Box::pin(async move { out(bounty::list(node, arg::<Option<bool>>(a, "mine")?.unwrap_or(false)).await?) }),
    },
    OwnerCommand {
        name: "bounty_show",
        description: "One bounty stake: its intent, amount, state, the reports on its intent and which still owe an answer, the epoch after which silence lets anyone burn it, and where its withdrawal stands.",
        input: || args(json!({ "id": bounty_id() }), &["id"]),
        returns: || r("BountyView"),
        web: Web::Sent,
        sdk_ts: "bountyShow",
        sdk_py: "bounty_show",
        run: |node, a| Box::pin(async move { out(bounty::show(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_auto",
        description: "Whether the node takes the bounty steps for the owner (spec §88), off until the owner turns them on: it reports a route it lists when the owner's agent says the route does an open bounty's intent, releases the owner's bounty when the agent uses a reported route, says it does and the owner allows it, and declines unanswered reports at their window's end so the stake never burns by silence. `on` sets it; null only reads it. The other bounty commands work either way.",
        input: || args(json!({ "on": { "type": ["boolean", "null"] } }), &[]),
        returns: || r("BountyAuto"),
        web: Web::Sent,
        sdk_ts: "bountyAuto",
        sdk_py: "bounty_auto",
        run: |_, a| Box::pin(async move { out(bounty::auto(arg::<Option<bool>>(a, "on")?)?) }),
    },
    // ---- the owner's hands on a site's browser: its live picture, clicks and keys passed on, and giving it back ----
    OwnerCommand {
        name: "hands",
        description: "The sites' browsers the owner can take over, the agents' asks waiting on them, and the site being watched.",
        input: none,
        returns: || r("Hands"),
        web: Web::Sent,
        sdk_ts: "hands",
        sdk_py: "hands",
        run: |_, _| Box::pin(async move { out(hands::list().await) }),
    },
    OwnerCommand {
        name: "hands_watch",
        description: "Shows a site's page: its pictures come as hands_frame events.",
        input: || args(json!({ "site": s() }), &["site"]),
        returns: || r("HandsPage"),
        web: Web::Sent,
        sdk_ts: "handsWatch",
        sdk_py: "hands_watch",
        run: |node, a| Box::pin(async move { out(hands::watch(&arg::<String>(a, "site")?, &node.events).await?) }),
    },
    OwnerCommand {
        name: "hands_stop",
        description: "Stops the pictures; a page the owner has stays theirs.",
        input: none,
        returns: empty,
        web: Web::Sent,
        sdk_ts: "handsStop",
        sdk_py: "hands_stop",
        run: |_, _| {
            Box::pin(async move {
                hands::stop();
                out(serde_json::json!({}))
            })
        },
    },
    OwnerCommand {
        name: "hands_input",
        description: "A click, scroll, text or key on the watched page; the first click or key takes the page from the agents until it is given back.",
        // The input's own fields sit beside the site, as `hands::input` reads them.
        input: || json!({ "allOf": [args(json!({ "site": s() }), &["site"]), r("HandsInput")] }),
        returns: || r("HandsPage"),
        web: Web::Sent,
        sdk_ts: "handsInput",
        sdk_py: "hands_input",
        run: |node, a| Box::pin(async move { out(hands::input(&arg::<String>(a, "site")?, a, &node.events).await?) }),
    },
    OwnerCommand {
        name: "hands_give_back",
        description: "Gives a page back to the agents, telling the one that asked whether the owner did what it needed.",
        input: || args(json!({ "site": s(), "done": { "type": ["boolean", "null"] } }), &["site"]),
        returns: || {
            json!({ "type": "object", "properties": { "site": s(), "answered": { "type": "integer" } }, "required": ["site", "answered"], "additionalProperties": false })
        },
        web: Web::Sent,
        sdk_ts: "handsGiveBack",
        sdk_py: "hands_give_back",
        run: |node, a| {
            Box::pin(async move {
                let how = if arg::<Option<bool>>(a, "done")?.unwrap_or(true) { hands::Answer::Done } else { hands::Answer::Declined };
                let site = arg::<String>(a, "site")?;
                // Done, while a card payment waits there, approves that payment: the window's button and anything
                // else holding the owner token send this same command, so the yes is the owner's own, in the node's
                // dialog, and it approves the payment it named and no other (external security review round 4, H5).
                if how == hands::Answer::Done {
                    if let Some(pay) = hands::payment_waiting(&site) {
                        crate::owner_dialog::ask(node.key().ok(), hands::payment_question(&pay)).await.map_err(OwnerError::Failed)?;
                        return out(hands::give_back_approving(&site, how, Some(&pay), &node.events).await?);
                    }
                }
                out(hands::give_back(&site, how, &node.events).await?)
            })
        },
    },
    // ---- the browser and updates ----
    OwnerCommand {
        name: "browsers",
        description: "The browser the node walks and browses in, the Chromium browsers on this machine it could use instead, its browser program, and whether it has its browser (state) and fetches it when needed (fetch).",
        input: none,
        returns: || r("Browsers"),
        web: Web::Sent,
        sdk_ts: "browsers",
        sdk_py: "browsers",
        run: |_, _| Box::pin(async move { out(browsers::view()) }),
    },
    OwnerCommand {
        name: "import_session",
        description: "Takes a site's cookies from the browser the node uses into the node's session for it, answering how many it kept.",
        input: || args(json!({ "host": s() }), &["host"]),
        returns: || json!({ "type": "object", "properties": { "cookies": { "type": "integer" } }, "required": ["cookies"], "additionalProperties": false }),
        web: Web::Never,
        sdk_ts: "importSession",
        sdk_py: "import_session",
        // Off the node's runtime: an import drives a browser, and starts a runtime of its own to do it.
        run: |_, a| Box::pin(async move {
            let host = arg::<String>(a, "host")?;
            let kept = tokio::task::spawn_blocking(move || import::session(&host)).await.map_err(|e| e.to_string())??;
            out(serde_json::json!({ "cookies": kept.cookies }))
        }),
    },
    OwnerCommand {
        name: "update_status",
        description: "The node's own updates: the version running, the newest out, and one waiting to restart into.",
        input: none,
        returns: || r("UpdateStatus"),
        web: Web::Sent,
        sdk_ts: "updateStatus",
        sdk_py: "update_status",
        run: |_, _| Box::pin(async move { out(update::status()) }),
    },
    OwnerCommand {
        name: "update_now",
        description: "Checks for a newer release on the node's channel now, whether or not updates are on, and restarts into it once no call is under way.",
        input: none,
        returns: || r("UpdateStatus"),
        web: Web::Sent,
        sdk_ts: "updateNow",
        sdk_py: "update_now",
        run: |node, _| {
            Box::pin(async move {
                let n = node.clone();
                out(tokio::task::spawn_blocking(move || update::update_now(&n)).await.map_err(|e| e.to_string())??)
            })
        },
    },
    OwnerCommand {
        name: "restart",
        description: "Restarts the node once no call is under way: into the newest release unpacked here, else the same one.",
        input: none,
        returns: || json!({ "type": "object", "properties": { "into": { "type": "string" } }, "required": ["into"], "additionalProperties": false }),
        web: Web::Sent,
        sdk_ts: "restart",
        sdk_py: "restart",
        run: |node, _| Box::pin(async move { out(serde_json::json!({ "into": update::restart(node)? })) }),
    },
    OwnerCommand {
        name: "choose_browser",
        description: "Uses one of the browsers found, by its path, or with null lets the node pick again.",
        input: || args(json!({ "path": { "type": ["string", "null"] } }), &[]),
        returns: || r("Browsers"),
        web: Web::Sent,
        sdk_ts: "chooseBrowser",
        sdk_py: "choose_browser",
        run: |_, a| Box::pin(async move { out(browsers::choose(arg(a, "path")?)?) }),
    },
    OwnerCommand {
        name: "download_browser",
        description: "Starts fetching what the node's browser lacks: its browser program, from the release the node is, and Chrome for Testing when there's no Chromium; a browser event says when it ends.",
        input: none,
        returns: || r("Browsers"),
        web: Web::Sent,
        sdk_ts: "downloadBrowser",
        sdk_py: "download_browser",
        run: |node, _| {
            Box::pin(async move {
                browsers::download(node.clone());
                out(browsers::view())
            })
        },
    },
];

/// `passkey_enrol` and `passkey_use`: the browser the owner named, or the node's own for the site, made to keep the
/// next passkey the site makes (`enrol`), or to hold the site's passkeys.
async fn in_passkey_browser(node: &Arc<Node>, site: String, cdp: Option<String>, minutes: u64, enrol: bool) -> Result<Value, OwnerError> {
    node.key()?;
    let n = node.clone();
    let done = tokio::task::spawn_blocking(move || {
        let keys = n.key()?;
        let browser = passkey_browser(cdp);
        if enrol {
            passkey::enrol(&site, &browser, minutes, keys).and_then(|armed| serde_json::to_value(armed).map_err(|e| e.to_string()))
        } else {
            passkey::use_in(&site, &browser, keys).map(|held| serde_json::json!({ "held": held }))
        }
    })
    .await
    .map_err(|e| OwnerError::Failed(e.to_string()))?;
    out(done?)
}


/// The browser a passkey command acts in: the node's own for the site, or a DevTools address the owner named.
fn passkey_browser(cdp: Option<String>) -> passkey::Browser {
    match cdp.filter(|c| !c.trim().is_empty()) {
        Some(c) => passkey::Browser::At(c),
        None => passkey::Browser::Node,
    }
}

pub enum OwnerError {
    Unknown,
    Failed(String),
}

impl From<String> for OwnerError {
    fn from(m: String) -> Self {
        OwnerError::Failed(m)
    }
}

pub(crate) fn arg<T: serde::de::DeserializeOwned>(a: &serde_json::Value, k: &str) -> Result<T, OwnerError> {
    serde_json::from_value(a.get(k).cloned().unwrap_or(serde_json::Value::Null)).map_err(|e| OwnerError::Failed(format!("{k}: {e}")))
}

pub(crate) fn out<T: serde::Serialize>(v: T) -> Result<serde_json::Value, OwnerError> {
    serde_json::to_value(v).map_err(|e| OwnerError::Failed(e.to_string()))
}

/// The window's commands, by name, with their arguments as a JSON object: what `POST /owner/{command}` runs. Each is
/// one entry in `commands::OWNER_COMMANDS`.
pub async fn owner(node: &Arc<Node>, cmd: &str, a: serde_json::Value) -> Result<serde_json::Value, OwnerError> {
    match OWNER_COMMANDS.iter().find(|c| c.name == cmd) {
        Some(c) => {
            // A secret the node can't take back goes out only on the owner's yes in the node's own dialog: the token
            // that reached here proves only that the caller runs as this user. A call missing an argument such a
            // command needs is refused by name, with no dialog and without running.
            let a = under_current_names(cmd, a);
            if let Some(question) = asks_the_owner(cmd, &a) {
                if !c.has_its_arguments(&a) {
                    return Err(OwnerError::Failed(format!("{cmd} is missing an argument it needs: nothing was done")));
                }
                owner_dialog::ask(node.key().ok(), question).await.map_err(OwnerError::Failed)?;
            }
            c.run(node, &a).await
        }
        None => Err(OwnerError::Unknown),
    }
}

#[cfg(test)]
mod tests;
