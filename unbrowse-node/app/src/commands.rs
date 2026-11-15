//! The owner's commands: everything the window does, over `POST /owner/{command}` behind the owner's token. Each is
//! one entry here, with what it takes and what it answers (`apischema`), and the SDK methods that reach it. `owner()`
//! runs them from this list and `agent-api.json` is written from it, so a command added here is in the file the SDKs
//! are made from.

use std::sync::Arc;

use serde_json::{json, Value};

use super::*;
use crate::apischema::{list, r};

/// A command's run, as `owner()` awaits it.
type Owning<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, OwnerError>> + Send + 'a>>;

/// One owner command. The node runs it by its name alone; the rest is for `api::manifest`, which a test writes out.
#[cfg_attr(not(test), allow(dead_code))]
pub struct OwnerCommand {
    pub name: &'static str,
    pub description: &'static str,
    /// Its arguments, as a JSON object: what `arg` reads.
    pub input: fn() -> Value,
    /// What it answers when it succeeds.
    pub returns: fn() -> Value,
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
fn args(properties: Value, required: &[&str]) -> Value {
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
/// more (a new key, a higher cap, a higher spending limit), or name the wallet the node's withdrawals go to. Answers
/// the question for `cmd` with its arguments `a`, or `None` for a command that needs no such yes.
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
            number(if a.get("cap_usdc").is_some_and(|v| !v.is_null()) { "cap_usdc" } else { "cap_unb" }),
            number("days")
        )),
        "link_wallet" => Some(format!(
            "Something on this computer is asking Unbrowse to link this wallet to this node:\n\n{}\n\nThe node's withdrawals will go to it. Check it is your own wallet's address, as your wallet shows it. {only}",
            said("owner")
        )),
        "wallet_send" => Some(format!(
            "Something on this computer is asking Unbrowse to send {} USDC from this node's wallet to:\n\n{}\n\nCheck it is your own wallet's address, as your wallet shows it: USDC sent can't be taken back. {only}",
            number("amount"),
            said("to")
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
        // Keeping card security codes lets agents pay without the owner at the page; it goes on only on their yes.
        "keep_card_codes" if a.get("on").and_then(Value::as_bool) == Some(true) && !store::load_settings().keep_card_codes => Some(format!(
            "Something on this computer is asking Unbrowse to keep your cards' security codes, so agents can pay where a checkout asks for one without you. {} {only}",
            crate::vault::KEEPING_CODES_COSTS
        )),
        // Letting the owner SDK approve card payments is a yes given once for many payments; going back asks nothing.
        "payment_approver" if a.get("approver").and_then(Value::as_str) == Some("sdk") => Some(format!(
            "Something on this computer is asking Unbrowse to let a program holding the owner token approve card payments without this dialog: one that asks you on another device, such as the daemon hub's Telegram bot. Each payment is still asked and logged, one at a time, but any program running as you on this computer could then approve one an agent waits on. `unbrowse-node vault card approver dialog` turns it off. {only}"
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
        sdk_ts: "identity",
        sdk_py: "identity",
        run: |node, _| Box::pin(async move { out(identity(node)?) }),
    },
    OwnerCommand {
        name: "link_status",
        description: "The owner's wallet this node is linked to, if any, and whether a sign-in is being waited on.",
        input: none,
        returns: || r("OwnerLink"),
        sdk_ts: "linkStatus",
        sdk_py: "link_status",
        run: |node, _| Box::pin(async move { out(link::status(node)?) }),
    },
    OwnerCommand {
        name: "link_start",
        description: "Opens the website's sign-in in the owner's browser and waits for the wallet the owner signs with there.",
        input: none,
        returns: || r("LinkStart"),
        sdk_ts: "linkStart",
        sdk_py: "link_start",
        run: |node, _| Box::pin(async move { out(link::start(node).await?) }),
    },
    OwnerCommand {
        name: "link_message",
        description: "Starts a sign-in with the owner's own wallet: the message that wallet signs (EIP-191) naming this node, and the nonce the node drew for it.",
        input: || args(json!({ "owner": s() }), &["owner"]),
        returns: || r("LinkMessage"),
        sdk_ts: "linkMessage",
        sdk_py: "link_message",
        run: |node, a| Box::pin(async move { out(link::link_message(node, &arg::<String>(a, "owner")?)?) }),
    },
    OwnerCommand {
        name: "link_wallet",
        description: "Signs the owner in with what their own wallet signed of link_message's message: from then on the node is on the network, registers its identity, grants its agents' keys and lists what it learns.",
        input: || args(json!({ "owner": s(), "nonce": s(), "signature": s() }), &["owner", "nonce", "signature"]),
        returns: || r("OwnerLink"),
        sdk_ts: "linkWallet",
        sdk_py: "link_wallet",
        run: |node, a| Box::pin(async move { out(link::link_wallet(node, &arg::<String>(a, "owner")?, &arg::<String>(a, "nonce")?, &arg::<String>(a, "signature")?)?) }),
    },
    OwnerCommand {
        name: "unlink",
        description: "Forgets the owner's signature, leaving the wallet itself untouched.",
        input: none,
        returns: empty,
        sdk_ts: "unlink",
        sdk_py: "unlink",
        run: |node, _| Box::pin(async move { out(link::unlink(node)?) }),
    },
    OwnerCommand {
        name: "funding",
        description: "What the node's own key needs in USDC on Arc, which is also its gas: what it lacks for a write, what its identity registration needs once, and its deposit against the floor it keeps.",
        input: none,
        returns: || r("Funding"),
        sdk_ts: "funding",
        sdk_py: "funding",
        run: |node, _| Box::pin(async move { out(link::funding(node).await?) }),
    },
    OwnerCommand {
        name: "money",
        description: "Everything the Money screen shows, in dollars: one balance (USDC at the node's address, its deposit, and the owner's account deposit while it pays for this node's agents), what agents can spend now, the smallest top-up that starts the node, each agent's daily limit and what it spent today, earnings (available and on hold in USDC, the security hold in UNB), and the page that adds funds. Sums are decimal strings.",
        input: none,
        returns: || r("Money"),
        sdk_ts: "money",
        sdk_py: "money",
        run: |node, _| Box::pin(async move { out(money::of(node).await?) }),
    },
    OwnerCommand {
        name: "add_funds",
        description: "Opens the page that adds funds to this node in the owner's browser (card, Apple Pay or bank through Circle's Arc Onramp Kit, or USDC sent by hand), at the smallest top-up that starts it. The USDC lands at the node's address and the node deposits it itself. Answers the page and whether it opened.",
        input: none,
        returns: || r("AddFunds"),
        sdk_ts: "addFunds",
        sdk_py: "add_funds",
        run: |node, _| Box::pin(async move { out(link::add_funds(node).await?) }),
    },
    OwnerCommand {
        name: "share_status",
        description: "Which routes the node lists by itself, today's listings against the day's cap, and where each route stands.",
        input: none,
        returns: || r("ShareStatus"),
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
        sdk_ts: "shareRoute",
        sdk_py: "share_route",
        run: |node, a| Box::pin(async move { out(autolist::share_route(node, arg(a, "id")?, arg(a, "on")?).await?.shown()) }),
    },
    OwnerCommand {
        name: "delist_all",
        description: "Delists every route this node lists and keeps each off the network until it is shared again, answering the ids delisted.",
        input: none,
        returns: || list(s()),
        sdk_ts: "delistAll",
        sdk_py: "delist_all",
        run: |node, _| Box::pin(async move { out(autolist::delist_all(node).await?) }),
    },
    OwnerCommand {
        name: "node_info",
        description: "The node's name, its version, the port it answers on and whether it is a dev build.",
        input: none,
        returns: || r("NodeInfo"),
        sdk_ts: "nodeInfo",
        sdk_py: "node_info",
        run: |node, _| Box::pin(async move { out(node_info(node)) }),
    },
    OwnerCommand {
        name: "sites",
        description: "The sites the node's browser has walked, the latest first.",
        input: none,
        returns: || list(r("Site")),
        sdk_ts: "sites",
        sdk_py: "sites",
        run: |_, _| Box::pin(async move { out(sites()) }),
    },
    OwnerCommand {
        name: "sessions",
        description: "The sessions the node keeps for sites: how many cookies each holds and when it was last refreshed, never a value.",
        input: none,
        returns: || list(r("Session")),
        sdk_ts: "sessions",
        sdk_py: "sessions",
        run: |_, _| Box::pin(async move { out(sessions()) }),
    },
    OwnerCommand {
        name: "forget_session",
        description: "Drops a site's kept session, so its next call walks the site again.",
        input: || args(json!({ "host": s() }), &["host"]),
        returns: nothing,
        sdk_ts: "forgetSession",
        sdk_py: "forget_session",
        run: |_, a| Box::pin(async move { out(forget_session(arg(a, "host")?)?) }),
    },
    OwnerCommand {
        name: "settings",
        description: "The owner's settings.",
        input: none,
        returns: || r("Settings"),
        sdk_ts: "settings",
        sdk_py: "settings",
        run: |_, _| Box::pin(async move { out(settings()) }),
    },
    OwnerCommand {
        name: "terms_text",
        description: "The terms of service and privacy policy this node asks its owner to acknowledge, as they are written.",
        input: none,
        returns: || r("TermsText"),
        sdk_ts: "termsText",
        sdk_py: "terms_text",
        run: |_, _| Box::pin(async move { out(terms::text()) }),
    },
    OwnerCommand {
        name: "accept_terms",
        description: "Records that the owner was shown the current terms, and their answer on the network: `keep_off` keeps the node off it, else it joins. Answers the settings as kept.",
        input: || args(json!({ "keep_off": yes() }), &["keep_off"]),
        returns: || r("Settings"),
        sdk_ts: "acceptTerms",
        sdk_py: "accept_terms",
        run: |_, a| Box::pin(async move { out(accept_terms(arg(a, "keep_off")?)?) }),
    },
    OwnerCommand {
        name: "save_settings",
        description: "Checks and keeps the owner's settings, answering them as kept.",
        input: || args(json!({ "settings": apischema::settings(true) }), &["settings"]),
        returns: || r("Settings"),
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
        sdk_ts: "routes",
        sdk_py: "routes",
        run: |_, _| Box::pin(async move { out(routes().into_iter().map(store::Route::shown).collect::<Vec<_>>()) }),
    },
    OwnerCommand {
        name: "delete_route",
        description: "Deletes a kept route.",
        input: route_id,
        returns: nothing,
        sdk_ts: "deleteRoute",
        sdk_py: "delete_route",
        run: |_, a| Box::pin(async move { out(delete_route(arg(a, "id")?)?) }),
    },
    OwnerCommand {
        name: "call_route",
        description: "Runs a kept route as the owner, with no fee.",
        input: || args(json!({ "id": s(), "inputs": { "type": ["object", "null"], "additionalProperties": s() } }), &["id"]),
        returns: || r("OwnerCallResult"),
        sdk_ts: "callRoute",
        sdk_py: "call_route",
        run: |node, a| Box::pin(async move { out(call_route(node, arg(a, "id")?, arg::<Option<_>>(a, "inputs")?.unwrap_or_default()).await?) }),
    },
    OwnerCommand {
        name: "activity",
        description: "What happened on the node, the latest first: the last 200 lines unless limit says how many.",
        input: || args(json!({ "limit": { "type": ["integer", "null"] } }), &[]),
        returns: || list(r("Activity")),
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
        sdk_ts: "createAgent",
        sdk_py: "agent_create",
        // A client from before the rename sends only `cap_unb`: the same amount, taken the same way.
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
        sdk_ts: "revokeAgent",
        sdk_py: "agent_revoke",
        run: |node, a| Box::pin(async move { out(agent_revoke(node, arg(a, "index")?).await?) }),
    },
    OwnerCommand {
        name: "card_limit",
        description: "Sets what agents may pay with a card on one site without asking you, a payment and a day (spec §103): past either, or with no amount stated, the node asks. A per_payment of 0 takes the limit away, so every payment asks again.",
        input: || args(json!({ "card": s(), "site": s(), "per_payment": num(), "per_day": num() }), &["card", "site", "per_payment", "per_day"]),
        returns: || apischema::or_null(r("CardLimit")),
        sdk_ts: "setCardLimit",
        sdk_py: "card_limit",
        run: |node, a| Box::pin(async move {
            let keep = crate::vault_keep(node.key().map(|k| k as &dyn unbrowse_core::KeyStore))?;
            out(crate::vault::set_card_limit(&keep, &arg::<String>(a, "card")?, &arg::<String>(a, "site")?, arg(a, "per_payment")?, arg(a, "per_day")?, "You")?)
        }),
    },
    OwnerCommand {
        name: "card_limits",
        description: "What agents may pay with each card on each site without asking, and what went out today.",
        input: none,
        returns: || list(r("CardLimit")),
        sdk_ts: "cardLimits",
        sdk_py: "card_limits",
        run: |node, _| Box::pin(async move {
            let keep = crate::vault_keep(node.key().map(|k| k as &dyn unbrowse_core::KeyStore))?;
            out(crate::vault::card_limits(&keep))
        }),
    },
    OwnerCommand {
        name: "keep_card_codes",
        description: "Whether the vault keeps card security codes (#185), off until the owner turns it on. Card rules (PCI DSS) forbid keeping a code after a payment is authorised, even encrypted. Off, a card is kept with no code and a checkout asks the owner to type it; on, a card added from then on keeps its code, and an agent pays with it where a checkout asks, a route call too. Turning it on asks the owner first; turning it off forgets every kept code at once. `on` sets it; null only reads it. Answers whether it is on and the cards whose code it just forgot.",
        input: || args(json!({ "on": { "type": ["boolean", "null"] } }), &[]),
        returns: || r("CardCodes"),
        sdk_ts: "keepCardCodes",
        sdk_py: "keep_card_codes",
        run: |node, a| Box::pin(async move {
            let keep = crate::vault_keep(node.key().map(|k| k as &dyn unbrowse_core::KeyStore))?;
            out(crate::vault::set_keep_codes(&keep, arg::<Option<bool>>(a, "on")?, "You")?)
        }),
    },
    OwnerCommand {
        name: "agent_set_cap",
        description: "Sets what an agent key may spend an epoch, in USDC, under Advanced: the node keeps it at every renewal and grants it on the chain at once. The node's own key starts at 5 USDC an epoch (agent.key_cap).",
        input: || args(json!({ "index": { "type": "integer" }, "cap_usdc": num() }), &["index", "cap_usdc"]),
        returns: || r("Agent"),
        sdk_ts: "setAgentCap",
        sdk_py: "agent_set_cap",
        run: |node, a| Box::pin(async move { out(agent_set_cap(node, arg(a, "index")?, arg(a, "cap_usdc")?)?) }),
    },
    OwnerCommand {
        name: "wallet_grant",
        description: "One wallet owning several nodes (spec §76.1): the calls the owner's wallet sends so this node's agent keys pay from the wallet's deposit, one authorizeAgent each at the key's cap and expiry, and the wallet's deposit. The node can't send them, since a grant is the wallet's own; once the chain has them, the node's vouchers name the wallet as payer.",
        input: none,
        returns: || r("WalletGrant"),
        sdk_ts: "walletGrant",
        sdk_py: "wallet_grant",
        run: |node, _| Box::pin(async move { out(owner_nodes::grant(node).await?) }),
    },
    OwnerCommand {
        name: "wallet_renew",
        description: "Renews the owner's wallet's grants to this node's agent keys in one step before they run out (spec §76.2 item 3): opens the sign-in page in its renewal mode, which sends them all from the wallet, and answers its url and the same calls for a wallet of the owner's own. Each grant runs to its key's expiry, 30 days on; none is made without one.",
        input: none,
        returns: || r("WalletRenew"),
        sdk_ts: "walletRenew",
        sdk_py: "wallet_renew",
        run: |node, _| Box::pin(async move { out(link::renew(node).await?) }),
    },
    OwnerCommand {
        name: "listings_to_sign",
        description: "The listings this node keeps for the owner's wallet to sign. A node linked to the owner's wallet lists under the wallet's one identity, and only the wallet's own key signs a listing, never an agent key (issue #184), so a node that doesn't hold that key asks the owner to sign each one. Each is said in plain words and given as the EIP-712 typed data the wallet signs (eth_signTypedData_v4). Empty when the node lists under its own wallet.",
        input: none,
        returns: || list(r("ListingToSign")),
        sdk_ts: "listingsToSign",
        sdk_py: "listings_to_sign",
        run: |node, _| Box::pin(async move { out(owner_nodes::to_sign(node).await?) }),
    },
    OwnerCommand {
        name: "listing_sign",
        description: "Hands the node the owner's wallet's signature of a listing listings_to_sign names, by its id. The node takes only the wallet's own signature, never an agent key's or anyone else's, then puts the listing under a root and spreads it under the wallet's identity. Signing sends no transaction.",
        input: || args(json!({ "id": s(), "signature": s() }), &["id", "signature"]),
        returns: || r("ListingSigned"),
        sdk_ts: "signListing",
        sdk_py: "listing_sign",
        run: |node, a| Box::pin(async move { out(owner_nodes::sign_listing(node, &arg::<String>(a, "id")?, &arg::<String>(a, "signature")?).await?) }),
    },
    OwnerCommand {
        name: "owner_nodes",
        description: "The owner's wallet, its deposit, and every agent key it granted, on this node and its others: each spends from the one deposit up to its own cap, and this node's are marked.",
        input: none,
        returns: || r("OwnerNodes"),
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
        sdk_ts: "vaultAdd",
        sdk_py: "vault_add",
        run: |node, a| Box::pin(async move { out(vault_add(node, arg(a, "site")?, arg(a, "account")?, arg(a, "kind")?, arg(a, "password")?)?) }),
    },
    OwnerCommand {
        name: "vault_remove",
        description: "Removes a login from the vault.",
        input: login,
        returns: nothing,
        sdk_ts: "vaultRemove",
        sdk_py: "vault_remove",
        run: |node, a| Box::pin(async move { out(vault_remove(node, arg(a, "site")?, arg(a, "account")?)?) }),
    },
    OwnerCommand {
        name: "vault_reveal",
        description: "A login's password, in the clear.",
        input: login,
        returns: s,
        sdk_ts: "vaultReveal",
        sdk_py: "vault_reveal",
        run: |node, a| Box::pin(async move { out(vault_reveal(node, arg(a, "site")?, arg(a, "account")?)?) }),
    },
    OwnerCommand {
        name: "vault_rotate",
        description: "Moves a derived login on to its next password; the old one is gone.",
        input: login,
        returns: || r("VaultLogin"),
        sdk_ts: "vaultRotate",
        sdk_py: "vault_rotate",
        run: |_, a| Box::pin(async move { out(vault_rotate(arg(a, "site")?, arg(a, "account")?)?) }),
    },
    OwnerCommand {
        name: "vault_code",
        description: "Keeps a login's one-time code key, so agents fill its codes and no one reads them.",
        input: || args(json!({ "site": s(), "account": s(), "key": s() }), &["site", "account", "key"]),
        returns: || r("VaultLogin"),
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
        sdk_ts: "passkeys",
        sdk_py: "passkeys",
        run: |_, _| Box::pin(async move { out(serde_json::json!({ "on": passkey::enabled(), "never": passkey::never(), "passkeys": passkey::list() })) }),
    },
    OwnerCommand {
        name: "passkey_never",
        description: "Keeps passkeys off one site, or allows them there again, answering the site as the node keeps it.",
        input: || args(json!({ "site": s(), "never": { "type": ["boolean", "null"] } }), &["site"]),
        returns: s,
        sdk_ts: "passkeyNever",
        sdk_py: "passkey_never",
        run: |_, a| Box::pin(async move { out(passkey::set_never(&arg::<String>(a, "site")?, arg::<Option<bool>>(a, "never")?.unwrap_or(true))?) }),
    },
    OwnerCommand {
        name: "passkey_remove",
        description: "Deletes a kept passkey by its id.",
        input: || args(json!({ "id": s() }), &["id"]),
        returns: s,
        sdk_ts: "passkeyRemove",
        sdk_py: "passkey_remove",
        run: |_, a| Box::pin(async move { out(passkey::remove(&arg::<String>(a, "id")?, "You")?) }),
    },
    OwnerCommand {
        name: "passkey_enrol",
        description: "Keeps the next passkey a site makes for some minutes, in the node's browser for it or in another one at a DevTools address.",
        input: passkey_browser_args,
        returns: || r("PasskeyArmed"),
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
        sdk_ts: "walletPhrase",
        sdk_py: "wallet_phrase",
        run: |node, _| Box::pin(async move { out(wallet_phrase(node)?) }),
    },
    OwnerCommand {
        name: "wallet_restore",
        description: "Brings back the root key its words make, keeping the key it replaces: 12 seed words, or an older node's 24 words.",
        input: || args(json!({ "words": s() }), &["words"]),
        returns: || r("Restored"),
        sdk_ts: "walletRestore",
        sdk_py: "wallet_restore",
        run: |node, a| Box::pin(async move { out(wallet_restore(node, arg(a, "words")?)?) }),
    },
    OwnerCommand {
        name: "wallet_export",
        description: "An encrypted backup of this node's key, its wallet with the identity, deposit, bond and earnings on it, under the owner's passphrase (10 characters or more): an Ethereum keystore file, which any wallet that imports one also opens.",
        input: || args(json!({ "passphrase": s() }), &["passphrase"]),
        returns: || r("KeyBackup"),
        sdk_ts: "walletExport",
        sdk_py: "wallet_export",
        run: |node, a| Box::pin(async move { out(wallet_export(node, arg(a, "passphrase")?)?) }),
    },
    OwnerCommand {
        name: "wallet_import",
        description: "Brings back the key an encrypted backup holds, opened with its passphrase, on this machine or a new one, keeping the key it replaces. Sign in again after: a sign-in names the key it was made for.",
        input: || args(json!({ "backup": s(), "passphrase": s() }), &["backup", "passphrase"]),
        returns: || r("Restored"),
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
        sdk_ts: "confirmations",
        sdk_py: "confirmations",
        run: |_, _| Box::pin(async move { out(crate::owner_dialog::confirmations()) }),
    },
    OwnerCommand {
        name: "confirm",
        description: "Answers one of the questions confirmations lists: with the owner passphrase (set with `unbrowse-node passphrase`) it is allowed, with none it is refused. A wrong passphrase leaves it waiting, three times at most, and five wrong in a row lock every question for 15 minutes. `unbrowse-node confirm` sends it from the owner's terminal: never put the passphrase where an agent reads it.",
        input: || args(json!({ "id": s(), "passphrase": { "type": ["string", "null"] } }), &["id"]),
        returns: s,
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
        sdk_ts: "chainStatus",
        sdk_py: "chain_status",
        run: |node, _| Box::pin(async move { out(chain_status(node)) }),
    },
    OwnerCommand {
        name: "wallet",
        description: "The owner's wallet on the chain: what it holds, the deposit, the bond, earnings, and the node's fee and how it is split.",
        input: none,
        returns: || r("Wallet"),
        sdk_ts: "wallet",
        sdk_py: "wallet",
        run: |node, _| Box::pin(async move { out(wallet(node).await?) }),
    },
    OwnerCommand {
        name: "faucet",
        description: "Mints test USDC and test UNB to the owner, answering the transaction.",
        input: amount,
        returns: tx,
        sdk_ts: "faucet",
        sdk_py: "faucet",
        run: |node, a| Box::pin(async move { out(faucet(node, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "deposit",
        description: "Moves USDC from the wallet into the agents' deposit in Settlement, answering the transaction.",
        input: amount,
        returns: tx,
        sdk_ts: "deposit",
        sdk_py: "deposit",
        run: |node, a| Box::pin(async move { out(deposit(node, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "request_withdraw",
        description: "Asks to take USDC out of the deposit, which withdraw completes two epochs later.",
        input: amount,
        returns: tx,
        sdk_ts: "requestWithdraw",
        sdk_py: "request_withdraw",
        run: |node, a| Box::pin(async move { out(request_withdraw(node, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "withdraw",
        description: "Completes a withdrawal whose two epochs have passed, answering the transaction.",
        input: none,
        returns: tx,
        sdk_ts: "withdraw",
        sdk_py: "withdraw",
        run: |node, _| Box::pin(async move { out(withdraw(node).await?) }),
    },
    OwnerCommand {
        name: "withdraw_vested",
        description: "Withdraws every vested earning to the wallet, answering the transaction, or an empty string when nothing had vested.",
        input: none,
        returns: tx,
        sdk_ts: "withdrawVested",
        sdk_py: "withdraw_vested",
        run: |node, _| Box::pin(async move { out(withdraw_vested(node).await?) }),
    },
    OwnerCommand {
        name: "wallet_send",
        description: "Sends USDC from the node's own address to an address the owner names, answering the transaction: the way on for a withdrawal or earnings paid to the node with no linked wallet, which the node otherwise keeps out of the deposit. Where USDC is the chain's gas it keeps what a full claim batch needs.",
        input: || args(json!({ "to": s(), "amount": num() }), &["to", "amount"]),
        returns: tx,
        sdk_ts: "walletSend",
        sdk_py: "wallet_send",
        run: |node, a| Box::pin(async move { out(wallet_send(node, arg(a, "to")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "stake_route",
        description: "Stakes UNB on any route, answering the transaction: the wallet's own UNB out of the bond first, the rest a top-up from the wallet. The bond is exactly this stake on routes. It earns a share of the route's pool from the epoch after this node checks the route, while it keeps checking it every 4 epochs; the node's verifier checks the routes it stakes on.",

        input: || args(json!({ "id": s(), "amount": num() }), &["id", "amount"]),
        returns: tx,
        sdk_ts: "stakeRoute",
        sdk_py: "stake_route",
        run: |node, a| Box::pin(async move { out(stake_route(node, arg(a, "id")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "unstake_route",
        description: "Takes UNB of stake off a route at once, answering the transaction: it stops earning and cools for the unbonding delay, still reachable by a fraud proof about the route, before release_route frees it; what it earned stays to collect.",
        input: || args(json!({ "id": s(), "amount": num() }), &["id", "amount"]),
        returns: tx,
        sdk_ts: "unstakeRoute",
        sdk_py: "unstake_route",
        run: |node, a| Box::pin(async move { out(unstake_route(node, arg(a, "id")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "collect_pool",
        description: "Collects what the stake on a route earned from its pool, answering the transaction; it vests like any claim, and is burned while this wallet is marked.",
        input: route_id,
        returns: tx,
        sdk_ts: "collectPool",
        sdk_py: "collect_pool",
        run: |node, a| Box::pin(async move { out(collect_pool(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "release_route",
        description: "Frees stake taken off a route once it has cooled, answering the transaction.",
        input: route_id,
        returns: tx,
        sdk_ts: "releaseRoute",
        sdk_py: "release_route",
        run: |node, a| Box::pin(async move { out(release_route(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "check_route",
        description: "Checks a route this node stakes on now: a paid fetch of another identity's entry there at its price, claimed by this node at once, which keeps the stake counting for 4 epochs. The verifier does this on its own once a stake would lapse. `inputs` fill the route's inputs when its body names no defaults. Paid from the owner's wallet's deposit, the check is the wallet's (spec §76.2 item 2).",
        input: || args(json!({ "id": s(), "inputs": { "type": ["object", "null"], "additionalProperties": s() } }), &["id"]),
        returns: || r("Checked"),
        sdk_ts: "checkRoute",
        sdk_py: "check_route",
        run: |node, a| Box::pin(async move { out(check_route(node, arg(a, "id")?, arg::<Option<_>>(a, "inputs")?.unwrap_or_default()).await?) }),
    },
    OwnerCommand {
        name: "earnings",
        description: "What the wallet earned, by where it came from: from its routes (the entries' contributor share less what each route's pool took, and skill author shares), from serving, and from verifying (route pools), each with what is vesting, withdrawable, withdrawn, withheld into the bond, still to collect and held with frozen stake, in USDC; and the wallet's vesting and withdrawable totals.",
        input: none,
        returns: || r("Earnings"),
        sdk_ts: "earnings",
        sdk_py: "earnings",
        run: |node, _| Box::pin(async move { out(earnings::of(&node.chain, chain::owner_address(node.key()?)?).await?) }),
    },
    OwnerCommand {
        name: "collect_earnings",
        description: "Collects everything still to collect: what this wallet's stake earned on each route's pool. Each collection vests like a claim. Answers the transactions.",
        input: none,
        returns: || list(s()),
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
        description: "Earn from routes I use, the one earning switch (spec §74, §76.1 item 3): on with the budget the owner gives, the most UNB of the bond the node stakes on the routes its agents use or pick, or off. It starts at 0: turning it on without a budget above 0 is refused, naming the budget, because the node never picks one. Answers the budget and what the stake risks.",
        input: || args(json!({ "on": yes(), "budget_unb": { "type": ["number", "null"] } }), &["on"]),
        returns: || r("Earning"),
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
        description: "The routes and entries this wallet backs with stake, which of them it staked on by its agents' use or pick (Earn from routes I use), the budget, and the risk: a fraud proof on one of those entries can take that stake and mark the wallet.",
        input: none,
        returns: || r("Backing"),
        sdk_ts: "backing",
        sdk_py: "backing",
        run: |node, _| Box::pin(async move { out(backing(node).await?) }),
    },
    OwnerCommand {
        name: "fraud_commit",
        description: "Commits to a fraud proof: two listings one key signed for one route and one version with different bodies. Answers the transaction and the case's pair id; reveal it with fraud_reveal from the next epoch.",
        input: || args(json!({ "proof": r("ProofListings") }), &["proof"]),
        returns: || r("FraudCommitted"),
        sdk_ts: "fraudCommit",
        sdk_py: "fraud_commit",
        run: |node, a| Box::pin(async move { out(fraud_commit(node, arg(a, "proof")?).await?) }),
    },
    OwnerCommand {
        name: "fraud_reveal",
        description: "Reveals a committed fraud proof, answering the transaction: the first reveal forfeits the signer's whole bond and freezes its route's backers while jurors vote.",
        input: || args(json!({ "proof": r("ProofListings") }), &["proof"]),
        returns: tx,
        sdk_ts: "fraudReveal",
        sdk_py: "fraud_reveal",
        run: |node, a| Box::pin(async move { out(fraud_reveal(node, arg(a, "proof")?).await?) }),
    },
    OwnerCommand {
        name: "register_backers",
        description: "Freezes every backer of a route that an open fraud proof reaches, answering how many it judged.",
        input: route_id,
        returns: || json!({ "type": "integer" }),
        sdk_ts: "registerBackers",
        sdk_py: "register_backers",
        run: |node, a| Box::pin(async move { out(register_backers(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "fraud_close",
        description: "Closes a fraud case, answering the transaction: once its vote is over it decides and settles the route's frozen backers; once no earlier commitment can still be revealed (14 epochs after the first reveal) it pays the reporter's share.",
        input: || args(json!({ "pair": s(), "id": s() }), &["pair", "id"]),
        returns: tx,
        sdk_ts: "fraudClose",
        sdk_py: "fraud_close",
        run: |node, a| Box::pin(async move { out(fraud_close(node, arg(a, "pair")?, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "mark_broken",
        description: "Marks a version of one of this node's routes broken, answering the transaction: an equivocation on it found later spares its backers.",
        input: || args(json!({ "id": s(), "version": num() }), &["id", "version"]),
        returns: tx,
        sdk_ts: "markBroken",
        sdk_py: "mark_broken",
        run: |node, a| Box::pin(async move { out(mark_broken(node, arg(a, "id")?, arg(a, "version")?).await?) }),
    },
    OwnerCommand {
        name: "vote_commit",
        description: "Commits this wallet's juror vote on a fraud case, answering the transaction and the salt to reveal it with.",
        input: || args(json!({ "pair": s(), "accidental": yes() }), &["pair", "accidental"]),
        returns: || r("VoteCommitted"),
        sdk_ts: "voteCommit",
        sdk_py: "vote_commit",
        run: |node, a| Box::pin(async move { out(vote_commit(node, arg(a, "pair")?, arg(a, "accidental")?).await?) }),
    },
    OwnerCommand {
        name: "vote_reveal",
        description: "Reveals a committed juror vote in the vote's last epoch, answering the transaction.",
        input: || args(json!({ "pair": s(), "accidental": yes(), "salt": s() }), &["pair", "accidental", "salt"]),
        returns: tx,
        sdk_ts: "voteReveal",
        sdk_py: "vote_reveal",
        run: |node, a| Box::pin(async move { out(vote_reveal(node, arg(a, "pair")?, arg(a, "accidental")?, arg(a, "salt")?).await?) }),
    },
    OwnerCommand {
        name: "unbond",
        description: "Frees every route stake that has finished cooling and withdraws the wallet's own UNB out of the bond, answering the transaction. There is no second wait: the cooling was it.",
        input: none,
        returns: tx,
        sdk_ts: "unbond",
        sdk_py: "unbond",
        run: |node, _| Box::pin(async move { out(unbond(node).await?) }),
    },
    OwnerCommand {
        name: "leave",
        description: "Stops listing for good (R6.14): every route stops being shared, every route stake is taken off to cool, and the wallet leaves; the stake leaves the bond after the unbonding delay (claims.unbond), and the node pays the UNB back to the wallet by itself. Stake frozen by a fraud proof must be settled first.",
        input: none,
        returns: || r("LeftNetwork"),
        sdk_ts: "leave",
        sdk_py: "leave",
        run: |node, _| Box::pin(async move { out(leave_network(node).await?) }),
    },
    // ---- domains (R4.14, R4.15) ----
    OwnerCommand {
        name: "domain_prove_http",
        description: "A site owner's proof of its domain by HTTP witnesses (R4.15): the file to serve at https://<domain>/.well-known/unbrowse-escrow naming this node's wallet, whether the site serves it now, and the deposit. With send, the request is sent (refused while the site doesn't serve the wallet) and the node tracks it: five drawn witnesses fetch the file, and three naming the wallet bind the domain.",
        input: || args(json!({ "domain": s(), "send": yes() }), &["domain"]),
        returns: || r("DomainProof"),
        sdk_ts: "domainProveHttp",
        sdk_py: "domain_prove_http",
        run: |node, a| Box::pin(async move { out(witness::prove_http(node, arg(a, "domain")?, arg::<Option<bool>>(a, "send")?.unwrap_or(false)).await?) }),
    },
    OwnerCommand {
        name: "domain_status",
        description: "Who a domain's wallet is and how it was proven (DNSSEC or HTTP witnesses), when its escrow is released, the escrow and the backlog an HTTP proof never releases, whether a re-check is open, whether its owner may set an execute price and hosts, and its open or binding round.",
        input: || args(json!({ "domain": s() }), &["domain"]),
        returns: || r("DomainStatus"),
        sdk_ts: "domainStatus",
        sdk_py: "domain_status",
        run: |node, a| Box::pin(async move { out(witness::status(node, arg(a, "domain")?).await?) }),
    },
    OwnerCommand {
        name: "advance_day",
        description: "Moves the devnet's clock one epoch forward.",
        input: none,
        returns: nothing,
        sdk_ts: "advanceDay",
        sdk_py: "advance_day",
        run: |node, _| Box::pin(async move { out(advance_day(node).await?) }),
    },
    OwnerCommand {
        name: "list_route",
        description: "Lists a route on the network at the node's fee, so other nodes' agents can fetch it.",
        input: route_id,
        returns: || r("KeptRoute"),
        sdk_ts: "listRoute",
        sdk_py: "list_route",
        run: |node, a| Box::pin(async move { out(list_route(node, arg(a, "id")?).await?.shown()) }),
    },
    OwnerCommand {
        name: "set_pricing",
        description: "Sets the node's one fee for all its routes, in USDC, and whether demand may move it between a floor and a ceiling.",
        input: || args(json!({ "fee": num(), "auto": yes(), "floor": num(), "ceiling": num() }), &["fee", "auto", "floor", "ceiling"]),
        returns: || r("Pricing"),
        sdk_ts: "setPricing",
        sdk_py: "set_pricing",
        run: |node, a| Box::pin(async move { out(set_pricing(node, arg(a, "fee")?, arg(a, "auto")?, arg(a, "floor")?, arg(a, "ceiling")?).await?) }),
    },
    OwnerCommand {
        name: "delist_route",
        description: "Delists a route and keeps it off the network until it is shared again.",
        input: route_id,
        returns: || r("KeptRoute"),
        sdk_ts: "delistRoute",
        sdk_py: "delist_route",
        run: |node, a| Box::pin(async move { out(delist_route(node, arg(a, "id")?).await?.shown()) }),
    },
    OwnerCommand {
        name: "hold_route",
        description: "Says on the chain that this node holds a route, or no longer does.",
        input: || args(json!({ "id": s(), "on": yes() }), &["id", "on"]),
        returns: nothing,
        sdk_ts: "holdRoute",
        sdk_py: "hold_route",
        run: |node, a| Box::pin(async move { out(hold_route(node, arg(a, "id")?, arg(a, "on")?).await?) }),
    },
    OwnerCommand {
        name: "routes_on_chain",
        description: "What the chain says of each kept route: whether it is listed and live, its fee, and whether this node holds it.",
        input: none,
        returns: || list(r("RouteChain")),
        sdk_ts: "routesOnChain",
        sdk_py: "routes_on_chain",
        run: |node, _| Box::pin(async move { out(routes_on_chain(node).await?) }),
    },
    OwnerCommand {
        name: "agents_spend",
        description: "What each agent key has spent this epoch, against its cap.",
        input: none,
        returns: || list(r("AgentSpend")),
        sdk_ts: "agentsSpend",
        sdk_py: "agents_spend",
        run: |node, _| Box::pin(async move { out(agents_spend(node).await?) }),
    },
    OwnerCommand {
        name: "claim_now",
        description: "Claims what the node's routes earned this epoch and the last, worth its gas or not, answering how many claims went through.",
        input: none,
        returns: || json!({ "type": "integer" }),
        sdk_ts: "claimNow",
        sdk_py: "claim_now",
        run: |node, _| Box::pin(async move { out(claim_now(node).await?) }),
    },
    OwnerCommand {
        name: "board",
        description: "The contributors' leaderboard, from the chain's own logs.",
        input: none,
        returns: || list(r("BoardRow")),
        sdk_ts: "board",
        sdk_py: "board",
        run: |node, _| Box::pin(async move { out(board(node).await?) }),
    },
    OwnerCommand {
        name: "entries",
        description: "Every route listed on the chain with its live entries, the default first and unverified ones tagged, ranked by this node from the chain's own record. `site` keeps one site's.",
        input: || args(json!({ "site": s() }), &[]),
        returns: || list(r("RouteEntries")),
        sdk_ts: "entries",
        sdk_py: "entries",
        run: |node, a| Box::pin(async move { out(crate::api::entries(node, arg::<Option<String>>(a, "site")?.as_deref()).await?) }),
    },
    OwnerCommand {
        name: "open_link",
        description: "What an unbrowse:// link names: a site's routes, or one route, as the network lists them and the chain proves them. Calls nothing and pays nothing.",
        input: || args(json!({ "link": s() }), &["link"]),
        returns: || r("LinkPreview"),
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
        sdk_ts: "bountyPost",
        sdk_py: "bounty_post",
        run: |node, a| Box::pin(async move { out(bounty::post(node, arg(a, "intent")?, arg(a, "amount")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_report",
        description: "Reports a route this node lists (or an entry id of the wallet's) against one bounty stake, as the answer to its intent. It posts nothing and nobody judges it; the wallet holds one live report on a stake. Only the stake's poster's own named call to the entry releases the stake.",
        input: || args(json!({ "id": bounty_id(), "route": s() }), &["id", "route"]),
        returns: || r("BountyDone"),
        sdk_ts: "bountyReport",
        sdk_py: "bounty_report",
        run: |node, a| Box::pin(async move { out(bounty::report(node, arg(a, "id")?, arg(a, "route")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_verify",
        description: "The owner's word to release one of its open bounty stakes on a live report: the node's next passed paid call from the owner's wallet to that report's entry names the stake and the report in its receipt line, and the stake is released when that line is claimed. Nothing is sent now. A declined report never releases; calls that name nothing, and anyone else's, never count.",
        input: || args(json!({ "id": bounty_id(), "report": { "type": "integer", "minimum": 1 } }), &["id", "report"]),
        returns: || r("BountyDone"),
        sdk_ts: "bountyVerify",
        sdk_py: "bounty_verify",
        run: |node, a| Box::pin(async move { out(bounty::verify(node, arg(a, "id")?, arg(a, "report")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_decline",
        description: "Declines one live report on one of the owner's open bounty stakes, or, when `report` is null, every live report on it in one batch decline: one transaction, free, final, public, and it stops those reports' silence burn.",
        input: || args(json!({ "id": bounty_id(), "report": { "type": ["integer", "null"] } }), &["id"]),
        returns: || r("BountyDone"),
        sdk_ts: "bountyDecline",
        sdk_py: "bounty_decline",
        run: |node, a| Box::pin(async move { out(bounty::decline(node, arg(a, "id")?, arg(a, "report")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_withdraw",
        description: "Withdraws one of the owner's open bounty stakes: the first call asks (the unstake period, 30 epochs), the next one after it takes the UNB back, once a batch decline answers every report filed before the ask. Reports filed after the ask neither hold it up nor can burn it; a release inside the wait still pays.",
        input: || args(json!({ "id": bounty_id() }), &["id"]),
        returns: || r("BountyDone"),
        sdk_ts: "bountyWithdraw",
        sdk_py: "bounty_withdraw",
        run: |node, a| Box::pin(async move { out(bounty::withdraw(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_list",
        description: "Every bounty stake on the network, newest first, each with its amount, state, reports, silence deadline and withdrawal; `mine` keeps the owner's own.",
        input: || args(json!({ "mine": { "type": ["boolean", "null"] } }), &[]),
        returns: || list(r("BountyView")),
        sdk_ts: "bountyList",
        sdk_py: "bounty_list",
        run: |node, a| Box::pin(async move { out(bounty::list(node, arg::<Option<bool>>(a, "mine")?.unwrap_or(false)).await?) }),
    },
    OwnerCommand {
        name: "bounty_show",
        description: "One bounty stake: its intent, amount, state, the reports on its intent and which still owe an answer, the epoch after which silence lets anyone burn it, and where its withdrawal stands.",
        input: || args(json!({ "id": bounty_id() }), &["id"]),
        returns: || r("BountyView"),
        sdk_ts: "bountyShow",
        sdk_py: "bounty_show",
        run: |node, a| Box::pin(async move { out(bounty::show(node, arg(a, "id")?).await?) }),
    },
    OwnerCommand {
        name: "bounty_auto",
        description: "Whether the node takes the bounty steps for the owner (spec §88), off until the owner turns them on: it reports a route it lists when the owner's agent says the route does an open bounty's intent, releases the owner's bounty when the agent uses a reported route, says it does and the owner allows it, and declines unanswered reports at their window's end so the stake never burns by silence. `on` sets it; null only reads it. The other bounty commands work either way.",
        input: || args(json!({ "on": { "type": ["boolean", "null"] } }), &[]),
        returns: || r("BountyAuto"),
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
        sdk_ts: "hands",
        sdk_py: "hands",
        run: |_, _| Box::pin(async move { out(hands::list().await) }),
    },
    OwnerCommand {
        name: "hands_watch",
        description: "Shows a site's page: its pictures come as hands_frame events.",
        input: || args(json!({ "site": s() }), &["site"]),
        returns: || r("HandsPage"),
        sdk_ts: "handsWatch",
        sdk_py: "hands_watch",
        run: |node, a| Box::pin(async move { out(hands::watch(&arg::<String>(a, "site")?, &node.events).await?) }),
    },
    OwnerCommand {
        name: "hands_stop",
        description: "Stops the pictures; a page the owner has stays theirs.",
        input: none,
        returns: empty,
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
        sdk_ts: "handsInput",
        sdk_py: "hands_input",
        run: |node, a| Box::pin(async move { out(hands::input(&arg::<String>(a, "site")?, a, &node.events).await?) }),
    },
    OwnerCommand {
        name: "payment_approver",
        description: "Who approves a card payment an agent waits on: `dialog` (the default: the owner's yes in the node's dialog, or by passphrase) or `sdk` (`hands_give_back` naming the ask approves it with no dialog, for an owner who answers on another device, such as the daemon hub's Telegram bot). Card payments only: the recovery phrase, vault passwords, spend caps and wallets still wait on the dialog. Turning `sdk` on asks the owner first, in the dialog; `dialog` asks nothing. `approver` sets it; null only reads it.",
        input: || args(json!({ "approver": { "type": ["string", "null"], "enum": ["dialog", "sdk", null] } }), &[]),
        returns: || r("PaymentApprover"),
        sdk_ts: "paymentApprover",
        sdk_py: "payment_approver",
        run: |node, a| Box::pin(async move {
            let keys = node.key()?;
            match arg::<Option<String>>(a, "approver")? {
                Some(to) => out(crate::owner_dialog::set_payment_approver(keys, &to, "You")?),
                None => out(crate::owner_dialog::payment_approver(Some(keys as &dyn unbrowse_core::KeyStore))),
            }
        }),
    },
    OwnerCommand {
        name: "hands_give_back",
        description: "Gives a page back to the agents, telling the one that asked whether the owner did what it needed. `ask` names the ask answered (`hands` lists them): refused when that ask no longer waits, and, with `payment_approver` set to sdk, what lets done approve that ask's card payment without the node's dialog. `via` says where the owner answered (\"Telegram\"), for the activity they read.",
        input: || args(json!({ "site": s(), "done": { "type": ["boolean", "null"] }, "ask": { "type": ["string", "null"] }, "via": { "type": ["string", "null"] } }), &["site"]),
        returns: || {
            json!({ "type": "object", "properties": { "site": s(), "answered": { "type": "integer" } }, "required": ["site", "answered"], "additionalProperties": false })
        },
        sdk_ts: "handsGiveBack",
        sdk_py: "hands_give_back",
        run: |node, a| {
            Box::pin(async move {
                let how = if arg::<Option<bool>>(a, "done")?.unwrap_or(true) { hands::Answer::Done } else { hands::Answer::Declined };
                let site = arg::<String>(a, "site")?;
                // An answer naming its ask answers that one: given after it lapsed, it would answer whatever asks
                // there now, which the owner never saw.
                let ask = arg::<Option<String>>(a, "ask")?;
                if let Some(id) = &ask {
                    if !hands::asks().iter().any(|x| x.site == site && &x.id == id) {
                        return Err(OwnerError::Failed(format!("the ask {} on {site} isn't waiting any more (it was answered or it lapsed): nothing was done", crate::owner_dialog::plain(id).chars().take(60).collect::<String>())));
                    }
                }
                // With the owner SDK set to approve card payments (`payment_approver`, turned on with the owner's yes
                // in the dialog), done naming a waiting payment's ask approves that payment, and only it, with no
                // dialog: the owner answered on another device. Logged where the owner reads it.
                if how == hands::Answer::Done {
                    if let Some(pay) = ask.as_deref().and_then(|id| hands::payment_asked(&site, id)) {
                        if crate::owner_dialog::sdk_approves_payments(node.key().ok().map(|k| k as &dyn unbrowse_core::KeyStore)) {
                            let via = arg::<Option<String>>(a, "via")?.map(|v| crate::owner_dialog::plain(&v).replace('\n', " ").trim().chars().take(40).collect::<String>()).filter(|v| !v.is_empty());
                            store::log_activity(&store::Activity {
                                at: store::now(),
                                who: "You".into(),
                                site: site.clone(),
                                what: format!("Approved paying with {} on {} from {}, without the dialog (payment approver: sdk)", pay.card, pay.merchant, via.as_deref().unwrap_or("the owner SDK")),
                                kind: "vault".into(),
                                result: "done".into(),
                                ms: None,
                                unb: None,
                                tx: None,
                                note: None,
                            });
                            return out(hands::give_back_approving(&site, how, Some(&pay), &node.events).await?);
                        }
                    }
                }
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
        sdk_ts: "browsers",
        sdk_py: "browsers",
        run: |_, _| Box::pin(async move { out(browsers::view()) }),
    },
    OwnerCommand {
        name: "import_session",
        description: "Takes a site's cookies from the browser the node uses into the node's session for it, answering how many it kept.",
        input: || args(json!({ "host": s() }), &["host"]),
        returns: || json!({ "type": "object", "properties": { "cookies": { "type": "integer" } }, "required": ["cookies"], "additionalProperties": false }),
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
        sdk_ts: "updateStatus",
        sdk_py: "update_status",
        run: |_, _| Box::pin(async move { out(update::status()) }),
    },
    OwnerCommand {
        name: "update_now",
        description: "Checks for a newer release on the node's channel now, whether or not updates are on, and restarts into it once no call is under way.",
        input: none,
        returns: || r("UpdateStatus"),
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
        sdk_ts: "restart",
        sdk_py: "restart",
        run: |node, _| Box::pin(async move { out(serde_json::json!({ "into": update::restart(node)? })) }),
    },
    OwnerCommand {
        name: "choose_browser",
        description: "Uses one of the browsers found, by its path, or with null lets the node pick again.",
        input: || args(json!({ "path": { "type": ["string", "null"] } }), &[]),
        returns: || r("Browsers"),
        sdk_ts: "chooseBrowser",
        sdk_py: "choose_browser",
        run: |_, a| Box::pin(async move { out(browsers::choose(arg(a, "path")?)?) }),
    },
    OwnerCommand {
        name: "download_browser",
        description: "Starts fetching what the node's browser lacks: its browser program, from the release the node is, and Chrome for Testing when there's no Chromium; a browser event says when it ends.",
        input: none,
        returns: || r("Browsers"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apischema::{check, types};

    /// Every command is one entry, named as the window and the SDKs send it.
    #[test]
    fn every_command_is_one_entry() {
        let mut names: Vec<&str> = OWNER_COMMANDS.iter().map(|c| c.name).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n, "a command is listed twice");
        let ts: std::collections::BTreeSet<&str> = OWNER_COMMANDS.iter().map(|c| c.sdk_ts).collect();
        assert_eq!(ts.len(), n, "two commands share a TypeScript method");
        for c in OWNER_COMMANDS {
            assert!(c.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", c.name);
            assert!(!c.description.is_empty() && c.description.ends_with('.'), "{}", c.name);
            assert!(c.sdk_ts.bytes().all(|b| b.is_ascii_alphabetic()) && c.sdk_ts.as_bytes()[0].is_ascii_lowercase(), "{}", c.name);
            assert!(c.sdk_py.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", c.name);
        }
    }

    /// External security review round 2, 2026-11-04, item 4 (Lewis: the node's dialog is enough). The owner answers in
    /// the node's own dialog, whoever sends the command: exactly these commands wait on it, so none of them runs on the
    /// owner's token alone, and no other command is held up by a question.
    #[test]
    fn the_node_asks_the_owner_for_exactly_the_commands_that_hand_out_a_secret_a_key_or_more_to_spend() {
        let _home = store::scratch_home("asked-invariant");
        let mut raised = serde_json::to_value(store::load_settings()).unwrap();
        raised["max_fetch_usdc"] = json!(store::load_settings().max_fetch_usdc + 1.0);
        let every = json!({ "index": 1, "cap_usdc": 20.0, "site": "a.example", "account": "me", "words": "w", "backup": "b", "passphrase": "p",
            "name": "n", "days": 7, "owner": "0x0000000000000000000000000000000000000001", "nonce": "00", "signature": "00", "settings": raised, "id": 1, "report": 1 });
        let mut asked: Vec<&str> = OWNER_COMMANDS.iter().filter(|c| asks_the_owner(c.name, &every).is_some()).map(|c| c.name).collect();
        asked.sort_unstable();
        let want = [
            "agent_create", "agent_set_cap", "bounty_decline", "bounty_verify", "card_limit", "link_wallet", "save_settings", "vault_reveal",
            "wallet_export", "wallet_import", "wallet_phrase", "wallet_restore", "wallet_send",
        ];
        assert_eq!(asked, want, "the commands the node asks the owner about");
        // Turning bounty steps on, or raising the auto-stake budget, is asked about as `save_settings` asks it.
        assert!(asks_the_owner("bounty_auto", &json!({ "on": true })).is_some_and(|q| q.contains("bounty")));
        assert!(asks_the_owner("bounty_auto", &json!({ "on": false })).is_none() && asks_the_owner("bounty_auto", &json!({ "on": null })).is_none());
        assert!(asks_the_owner("earn_from_use", &json!({ "on": true, "budget_unb": store::load_settings().auto_stake_unb + 50.0 })).is_some_and(|q| q.contains("stakes on routes")));
        assert!(asks_the_owner("earn_from_use", &json!({ "on": false })).is_none());
        // A passkey bound for a browser at a DevTools address is asked about whatever sends it; in the node's own
        // browser it isn't.
        for name in ["passkey_use", "passkey_enrol"] {
            assert!(asks_the_owner(name, &json!({ "site": "a.example", "cdp": "9222" })).is_some_and(|q| q.contains("9222") && q.contains("a.example")), "{name} with an address");
            assert!(asks_the_owner(name, &json!({ "site": "a.example", "cdp": null })).is_none(), "{name} in the node's browser");
        }
    }

    /// Each command's input names the arguments its run reads (`arg(a, "…")` in this file), and only those: the
    /// entry's source is read, so an argument added to a run without its schema fails here. `hands_input` also takes
    /// the input's own fields, which `hands::input` reads from the whole object.
    #[test]
    fn each_input_names_the_arguments_its_run_reads() {
        let source = include_str!("commands.rs");
        let list = &source[source.find("pub static OWNER_COMMANDS").unwrap()..];
        let list = &list[..list.find("\n];").unwrap()];
        let mut seen = 0;
        for entry in list.split("OwnerCommand {").skip(1) {
            let name = entry.split("name: \"").nth(1).and_then(|s| s.split('"').next()).unwrap();
            let c = OWNER_COMMANDS.iter().find(|c| c.name == name).unwrap();
            let reads: std::collections::BTreeSet<String> = entry.split("(a, \"").skip(1).filter_map(|s| s.split('"').next()).map(String::from).collect();
            let input = (c.input)();
            let mut named: std::collections::BTreeSet<String> = input["properties"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
            if let Some(parts) = input["allOf"].as_array() {
                named.extend(parts.iter().filter_map(|p| p["properties"].as_object()).flat_map(|o| o.keys().cloned()));
            }
            assert_eq!(reads, named, "{name}'s input against what its run reads");
            seen += 1;
        }
        assert_eq!(seen, OWNER_COMMANDS.len(), "every entry was read");
    }

    fn scratch_node(home: &std::path::Path) -> (tokio::runtime::Runtime, Arc<Node>) {
        let h = home.to_path_buf();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(IdentityView { address: id.address.to_checksum(), created: true }))),
            info: NodeInfo { name: "test".into(), version: "test".into(), api_port: 0, dev: true },
            walks: learn::Walks::default(),
            chain: chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: share::Share::default(),
        });
        (rt, node)
    }

    /// A command missing an argument its input requires is refused, naming one its input requires, before it does
    /// anything.
    #[test]
    fn a_missing_required_argument_is_refused_by_its_name() {
        let home = store::scratch_home("owner-required");
        let (rt, node) = scratch_node(&home);
        for c in OWNER_COMMANDS {
            let input = (c.input)();
            let parts = input["allOf"].as_array().cloned().unwrap_or_else(|| vec![input.clone()]);
            let required: Vec<String> = parts.iter().filter_map(|p| p["required"].as_array()).flatten().filter_map(|k| k.as_str().map(String::from)).collect();
            if required.is_empty() {
                continue;
            }
            match rt.block_on(c.run(&node, &json!({}))) {
                Err(OwnerError::Failed(m)) => assert!(required.iter().any(|k| m.starts_with(&format!("{k}: "))), "{}: {m} names none of {required:?}", c.name),
                Err(OwnerError::Unknown) => panic!("{} is unknown", c.name),
                Ok(v) => panic!("{} answered {v} with none of {required:?}", c.name),
            }
        }
    }

    #[test]
    fn reading_what_the_node_would_share_is_not_consent_to_share_it() {
        // A node on the network is a process-wide address (`link::set_node`): no other test may see it.
        let _one = crate::testchain::one_at_a_time_blocking();
        let home = store::scratch_home("share-consent");
        let (rt, node) = scratch_node(&home);
        crate::testchain::sign_in(&node);
        let route = json!({
            "id": "r", "site": "shop.example", "what": "search items", "method": "GET", "path": "/api/items", "root": "https://shop.example/",
            "inputs": [], "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
            "local": false, "share": true, "stats": { "calls": 3, "passed": 3 },
            "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api/items", "needs_browser": false, "fields": [] }] }
        });
        store::save_route(&serde_json::from_value(route).unwrap()).unwrap();
        let waiting = |v: &Value| v["routes"].as_array().unwrap().iter().any(|r| r["why"] == "preview");
        let read = || rt.block_on(owner(&node, "share_status", json!({}))).unwrap_or_else(|_| panic!("share_status answers"));
        assert!(waiting(&read()), "a route waits on the owner");
        assert!(!store::load_settings().share_previewed, "opening My routes is no answer");
        assert!(waiting(&read()), "and it still waits");
        assert!(rt.block_on(owner(&node, "share_approve", json!({}))).is_ok());
        assert!(store::load_settings().share_previewed, "pressing the button is");
        assert!(!waiting(&read()));
        *link::NODE.writing() = None;
    }

    /// The commands that needn't reach a chain, a browser or the network, run on a scratch node, answer what their
    /// `returns` says. The rest are named in `UNEXERCISED`, with why, so a new command is put in one list or the other.
    #[test]
    fn what_each_command_answers_is_what_its_schema_says() {
        const UNEXERCISED: &[(&str, &str)] = &[
            ("card_limit", "needs a card in the vault; vault.rs tests it"),
            ("link_start", "opens the owner's browser and waits on the website"),
            ("confirm", "answers a question the node waits on: a_node_with_no_screen_takes_the_owner_passphrase_typed_on_a_terminal"),
            ("add_funds", "opens the owner's browser; its answer on a chain is checked in chain.rs (an_empty_node_is_told_what_starts_it)"),
            ("unlink", "tells the website, when telemetry is on"),
            ("call_route", "calls the route's site"),
            ("passkey_remove", "needs a passkey, which only a browser makes"),
            ("passkey_enrol", "drives a browser"),
            ("passkey_use", "drives a browser"),
            ("wallet", "reads the chain"),
            ("faucet", "writes to the chain"),
            ("deposit", "writes to the chain"),
            ("request_withdraw", "writes to the chain"),
            ("withdraw", "writes to the chain"),
            ("withdraw_vested", "writes to the chain"),
            ("wallet_send", "asks the owner, then writes to the chain"),
            ("unbond", "writes to the chain"),
            ("leave", "writes to the chain"),
            ("stake_route", "writes to the chain"),
            ("unstake_route", "writes to the chain"),
            ("collect_pool", "writes to the chain"),
            ("release_route", "writes to the chain"),
            ("check_route", "pays for a route on the chain"),
            ("backing", "reads the chain"),
            ("wallet_grant", "reads the chain"),
            ("earnings", "reads the chain"),
            ("collect_earnings", "writes to the chain"),
            ("wallet_renew", "opens the owner's browser"),
            ("listings_to_sign", "reads the chain (checked in owner_nodes' Anvil test)"),
            ("listing_sign", "reads and writes the chain (checked in owner_nodes' Anvil test)"),
            ("owner_nodes", "reads the chain"),
            ("fraud_commit", "writes to the chain"),
            ("fraud_reveal", "writes to the chain"),
            ("register_backers", "writes to the chain"),
            ("fraud_close", "writes to the chain"),
            ("mark_broken", "writes to the chain"),
            ("domain_prove_http", "reads the chain and fetches a site (its answer is checked in the witness Anvil test)"),
            ("domain_status", "reads the chain (its answer is checked in the witness Anvil test)"),
            ("vote_commit", "writes to the chain"),
            ("vote_reveal", "writes to the chain"),
            ("advance_day", "writes to the chain"),
            ("list_route", "writes to the chain"),
            ("set_pricing", "reads and writes the chain"),
            ("delist_route", "writes to the chain"),
            ("hold_route", "writes to the chain"),
            ("routes_on_chain", "reads the chain"),
            ("agents_spend", "reads the chain"),
            ("claim_now", "reads and writes the chain"),
            ("board", "reads the chain"),
            ("entries", "reads the chain"),
            ("bounty_post", "writes to the chain (its line and amount are checked in bounty.rs)"),
            ("bounty_report", "writes to the chain"),
            ("bounty_verify", "reads the receipts and writes to the chain"),
            ("bounty_decline", "writes to the chain"),
            ("bounty_withdraw", "writes to the chain"),
            ("bounty_list", "reads the chain"),
            ("bounty_show", "reads the chain"),
            ("hands_watch", "drives a browser"),
            ("update_now", "reads the package registry"),
            ("restart", "replaces the process it runs in"),
            ("hands_input", "drives a browser"),
            ("import_session", "reads the cookies of the browser on this machine"),
            ("choose_browser", "changes the browser every test on this machine launches"),
            ("download_browser", "downloads Chrome for Testing"),
        ];
        let home = store::scratch_home("owner-answers");
        let (rt, node) = scratch_node(&home);
        // What the commands read: a walked site, a kept session, two routes, a line of activity and an agent key.
        std::fs::create_dir_all(home.join("profiles").join("a.example")).unwrap();
        std::fs::create_dir_all(home.join("jars")).unwrap();
        std::fs::write(home.join("jars").join("a.example.json"), r#"{"sid":"x"}"#).unwrap();
        std::fs::write(home.join("jars").join("b.example.json"), r#"{"sid":"y"}"#).unwrap();
        for id in ["kept", "dropped"] {
            let route: store::Route = serde_json::from_value(json!({
                "id": id, "site": "a.example", "what": "Search items", "method": "GET", "path": "/api/items", "root": "https://a.example/?q=lamps",
                "inputs": [{ "name": "q", "secret": false, "default": "lamps" }], "steps": 1, "browser_assisted": false, "write": false,
                "provisional": false, "learned_at": 1,
                "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://a.example/api/items?q={q}",
                    "needs_browser": false, "response_shape": { "items": [] },
                    "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamps" }] }] }
            }))
            .unwrap();
            // Each keeps a body beside its graph: what the owner is shown of a route carries none of it.
            store::save_route(&store::with_a_body_saying(route, "only-the-body-says-this")).unwrap();
        }
        store::log_activity(&store::Activity {
            at: 1,
            who: "You".into(),
            site: "a.example".into(),
            what: "Learned a route".into(),
            kind: "learn".into(),
            result: "done".into(),
            ms: Some(3),
            unb: None,
            tx: None,
            note: None,
        });
        agents::create(node.key().unwrap(), "first", 1.0, 30, 7788).unwrap();
        // The owner says yes to every dialog the node opens for a secret (`asks_the_owner`).
        crate::owner_dialog::answer_in_test(Some(true));
        let phrase = rt.block_on(owner(&node, "wallet_phrase", json!({}))).ok().unwrap();
        let passphrase = ["a long ", "pass", "phrase"].concat();
        let backup = rt.block_on(owner(&node, "wallet_export", json!({ "passphrase": passphrase }))).ok().unwrap()["backup"].clone();
        let exercised: Vec<(&str, Value)> = vec![
            ("open_link", json!({ "link": "unbrowse://example.com" })),
            ("identity", json!({})),
            ("link_status", json!({})),
            ("funding", json!({})),
            ("money", json!({})),
            ("share_status", json!({})),
            ("share_route", json!({ "id": "kept", "on": true })),
            ("delist_all", json!({})),
            ("node_info", json!({})),
            ("sites", json!({})),
            ("sessions", json!({})),
            ("forget_session", json!({ "host": "b.example" })),
            ("settings", json!({})),
            ("share_approve", json!({})),
            ("bounty_auto", json!({ "on": false })),
            ("bounty_auto", json!({ "on": null })),
            ("save_settings", json!({ "settings": serde_json::to_value(store::load_settings()).unwrap() })),
            ("terms_text", json!({})),
            ("accept_terms", json!({ "keep_off": true })),
            ("routes", json!({})),
            ("delete_route", json!({ "id": "dropped" })),
            ("activity", json!({ "limit": 5 })),
            ("agents_list", json!({})),
            ("agent_create", json!({ "name": "second", "cap_usdc": 2.5, "days": 7 })),
            ("agent_revoke", json!({ "index": 0 })),
            ("agent_set_cap", json!({ "index": 1, "cap_usdc": 20.0 })),
            ("earn_from_use", json!({ "on": true, "budget_unb": 1000.0 })),
            ("earn_from_use", json!({ "on": false })),
            ("wallet_export", json!({ "passphrase": passphrase })),
            ("wallet_import", json!({ "backup": backup, "passphrase": passphrase })),
            ("vault_add", json!({ "site": "a.example", "account": "me", "kind": "stored", "password": "hunter2" })),
            ("vault_add", json!({ "site": "b.example", "account": "me", "kind": "derived", "password": null })),
            ("vault_list", json!({})),
            ("card_limits", json!({})),
            ("keep_card_codes", json!({ "on": false })),
            ("keep_card_codes", json!({ "on": null })),
            ("payment_approver", json!({ "approver": null })),
            ("payment_approver", json!({ "approver": "dialog" })),
            ("vault_reveal", json!({ "site": "a.example", "account": "me" })),
            ("vault_rotate", json!({ "site": "b.example", "account": "me" })),
            ("vault_code", json!({ "site": "a.example", "account": "me", "key": "JBSWY3DPEHPK3PXP" })),
            ("vault_import", json!({ "csv": "url,username,password\nhttps://c.example/login,you,pw\nnot a row\n" })),
            ("vault_remove", json!({ "site": "b.example", "account": "me" })),
            ("passkeys", json!({})),
            ("passkey_never", json!({ "site": "a.example" })),
            ("wallet_phrase", json!({})),
            ("wallet_restore", json!({ "words": phrase })),
            ("chain_status", json!({})),
            ("hands", json!({})),
            ("hands_stop", json!({})),
            ("hands_give_back", json!({ "site": "a.example", "done": false })),
            ("browsers", json!({})),
            ("update_status", json!({})),
            ("confirmations", json!({})),
        ];
        let t = types();
        for (name, a) in &exercised {
            let c = OWNER_COMMANDS.iter().find(|c| c.name == *name).unwrap_or_else(|| panic!("no command {name}"));
            check(&(c.input)(), a, &t).unwrap_or_else(|e| panic!("{name}'s arguments against its input: {e}"));
            let answer = match rt.block_on(owner(&node, name, a.clone())) {
                Ok(v) => v,
                Err(OwnerError::Failed(m)) => panic!("{name}: {m}"),
                Err(OwnerError::Unknown) => panic!("{name} is unknown"),
            };
            check(&(c.returns)(), &answer, &t).unwrap_or_else(|e| panic!("{name} answered {answer}: {e}"));
            // A route the owner is shown carries none of the body it keeps beside its graph.
            assert!(!answer.to_string().contains("only-the-body-says-this"), "{name} carries a route's body: {answer}");
        }
        // Signing in with the owner's own wallet: the message, then what the wallet signed of it.
        {
            use alloy::signers::SignerSync;
            let wallet = alloy::signers::local::PrivateKeySigner::random();
            let a = json!({ "owner": wallet.address().to_string() });
            let m = rt.block_on(owner(&node, "link_message", a.clone())).ok().unwrap();
            let c = OWNER_COMMANDS.iter().find(|c| c.name == "link_message").unwrap();
            check(&(c.input)(), &a, &t).unwrap();
            check(&(c.returns)(), &m, &t).unwrap_or_else(|e| panic!("link_message answered {m}: {e}"));
            let sig = wallet.sign_message_sync(m["message"].as_str().unwrap().as_bytes()).unwrap();
            let a = json!({ "owner": wallet.address().to_string(), "nonce": m["nonce"], "signature": format!("0x{}", hex::encode(sig.as_bytes())) });
            let linked = rt.block_on(owner(&node, "link_wallet", a.clone())).ok().unwrap();
            let c = OWNER_COMMANDS.iter().find(|c| c.name == "link_wallet").unwrap();
            check(&(c.input)(), &a, &t).unwrap();
            check(&(c.returns)(), &linked, &t).unwrap_or_else(|e| panic!("link_wallet answered {linked}: {e}"));
            assert_eq!(linked["owner"], json!(wallet.address().to_checksum(None)));
        }
        // What was read is what was set up: the answers weren't empty by accident.
        let routes = rt.block_on(owner(&node, "routes", json!({}))).ok().unwrap();
        assert_eq!(routes.as_array().map(Vec::len), Some(1), "{routes}");
        assert!(store::load_routes().iter().all(|r| r.body.is_some()), "the routes keep their bodies on the node");
        assert_eq!(routes[0]["share"], json!(true));
        let agents = rt.block_on(owner(&node, "agents_list", json!({}))).ok().unwrap();
        assert_eq!(agents.as_array().map(Vec::len), Some(2), "{agents}");
        let vault = rt.block_on(owner(&node, "vault_list", json!({}))).ok().unwrap();
        assert!(vault.as_array().is_some_and(|v| v.iter().any(|l| l["code"] == true)), "{vault}");

        let mut covered: Vec<&str> = exercised.iter().map(|(n, _)| *n).chain(UNEXERCISED.iter().map(|(n, _)| *n)).chain(["link_message", "link_wallet"]).collect();
        covered.sort();
        covered.dedup();
        let mut all: Vec<&str> = OWNER_COMMANDS.iter().map(|c| c.name).collect();
        all.sort();
        assert_eq!(covered, all, "every command is exercised here or named in UNEXERCISED");
        assert!(UNEXERCISED.iter().all(|(n, _)| !exercised.iter().any(|(e, _)| e == n)), "a command is in both lists");
    }

    /// External security review round 2, 2026-11-04, item 4. Another program running as the owner's user can read
    /// `owner.token`; holding it never hands out the recovery phrase, a vault password or a backup of the node's key.
    /// Each waits on the owner's yes in a dialog the node opens itself, which nothing sent with the token answers: no
    /// dialog, or a no, and nothing comes back.
    #[test]
    fn the_owners_token_alone_never_hands_out_a_secret() {
        let home = store::scratch_home("owner-token-alone");
        let (rt, node) = scratch_node(&home);
        rt.block_on(owner(&node, "vault_add", json!({ "site": "a.example", "account": "me", "kind": "stored", "password": "hunter2-secret" }))).ok().unwrap();
        let secrets = [
            ("wallet_phrase", json!({})),
            ("vault_reveal", json!({ "site": "a.example", "account": "me" })),
            ("wallet_export", json!({ "passphrase": "a long passphrase" })),
        ];
        for answer in [None, Some(false)] {
            crate::owner_dialog::answer_in_test(answer);
            for (name, a) in &secrets {
                match rt.block_on(owner(&node, name, a.clone())) {
                    Err(OwnerError::Failed(m)) => assert!(m.contains("dialog"), "{name}: {m}"),
                    Ok(v) => panic!("{name} handed out {v} with no yes from the owner"),
                    Err(OwnerError::Unknown) => panic!("{name} is unknown"),
                }
            }
        }
        let asked = crate::owner_dialog::asked_in_test();
        assert_eq!(asked.len(), 6, "every try asked the owner: {asked:?}");
        assert!(asked.iter().any(|q| q.contains("me on a.example")), "the dialog names the login: {asked:?}");
        // The owner's yes, and only it, hands each out.
        crate::owner_dialog::answer_in_test(Some(true));
        for (name, a) in &secrets {
            assert!(rt.block_on(owner(&node, name, a.clone())).is_ok(), "{name} with the owner's yes");
        }
        // Commands that hand out nothing the node can't take back ask nothing.
        assert!(asks_the_owner("vault_list", &json!({})).is_none());
    }

    /// External security review round 2, 2026-11-04, item 4. Replacing the node's key, from words or a backup, and
    /// raising what an agent key may spend wait on the owner's yes in the node's own dialog too, whoever sends them. No
    /// dialog, or a no, and the node's key and the agent's cap stay as they were.
    #[test]
    fn the_owners_token_alone_never_replaces_the_key_or_raises_a_cap() {
        let home = store::scratch_home("owner-token-no-replace");
        let (rt, node) = scratch_node(&home);
        agents::create(node.key().unwrap(), "first", 1.0, 30, 7788).unwrap();
        let before = rt.block_on(owner(&node, "identity", json!({}))).ok().unwrap()["address"].clone();
        let other = ["legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title"].concat();
        let tries = [("wallet_restore", json!({ "words": other })), ("agent_set_cap", json!({ "index": 0, "cap_usdc": 900.0 }))];
        for answer in [None, Some(false)] {
            crate::owner_dialog::answer_in_test(answer);
            for (name, a) in &tries {
                match rt.block_on(owner(&node, name, a.clone())) {
                    Err(OwnerError::Failed(m)) => assert!(m.contains("dialog"), "{name}: {m}"),
                    Ok(v) => panic!("{name} ran with no yes from the owner: {v}"),
                    Err(OwnerError::Unknown) => panic!("{name} is unknown"),
                }
            }
        }
        let asked = crate::owner_dialog::asked_in_test();
        assert_eq!(asked.len(), 4, "every try asked the owner: {asked:?}");
        assert!(asked.iter().any(|q| q.contains("agent key 0") && q.contains("900")), "the question says which key and how much: {asked:?}");
        assert_eq!(rt.block_on(owner(&node, "identity", json!({}))).ok().unwrap()["address"], before, "the key is the one it was");
        let agents = rt.block_on(owner(&node, "agents_list", json!({}))).ok().unwrap();
        assert_ne!(agents[0]["cap_usdc"], json!(900.0), "the cap is the one it was: {agents}");
        // The owner's yes, and only it, lets each through.
        crate::owner_dialog::answer_in_test(Some(true));
        for (name, a) in &tries {
            assert!(rt.block_on(owner(&node, name, a.clone())).is_ok(), "{name} with the owner's yes");
        }
        assert_ne!(rt.block_on(owner(&node, "identity", json!({}))).ok().unwrap()["address"], before, "the owner's yes restored the words' key");
    }

    /// External security review round 3, 2026-11-04, item 4 re-check. Holding the owner's token never makes an agent key
    /// (with any cap, under either of the cap's names), raises the most a paid call or the checks may spend, or links a
    /// wallet for withdrawals: each waits on the owner's yes in the node's own dialog. No dialog, or a no, and nothing
    /// changed. Settings that raise no limit are kept with no question.
    #[test]
    fn the_owners_token_alone_never_makes_an_agent_key_raises_a_limit_or_links_a_wallet() {
        let _one = crate::testchain::one_at_a_time_blocking();
        use alloy::signers::SignerSync;
        let home = store::scratch_home("owner-token-no-spend");
        let (rt, node) = scratch_node(&home);
        let kept = store::load_settings();
        let mut raised = serde_json::to_value(&kept).unwrap();
        raised["max_fetch_usdc"] = json!(kept.max_fetch_usdc + 50.0);
        let mut budget = serde_json::to_value(&kept).unwrap();
        budget["check_budget_usdc"] = json!(kept.check_budget_usdc + 50.0);
        let thief = alloy::signers::local::PrivateKeySigner::random();
        let me = crate::identity(&node).unwrap().address;
        let started = rt.block_on(owner(&node, "link_message", json!({ "owner": thief.address().to_checksum(None) }))).ok().unwrap();
        let nonce = started["nonce"].as_str().unwrap().to_string();
        let signature = hex::encode(thief.sign_message_sync(link::message(&me, &thief.address().to_checksum(None), &nonce).as_bytes()).unwrap().as_bytes());
        let tries = [
            ("agent_create", json!({ "name": "sly", "cap_usdc": 900.0, "days": 30 })),
            ("agent_create", json!({ "name": "older", "cap_unb": 900.0, "days": 30 })),
            ("save_settings", json!({ "settings": raised })),
            ("save_settings", json!({ "settings": budget })),
            ("link_wallet", json!({ "owner": thief.address().to_checksum(None), "nonce": nonce, "signature": signature })),
        ];
        for answer in [None, Some(false)] {
            crate::owner_dialog::answer_in_test(answer);
            for (name, a) in &tries {
                match rt.block_on(owner(&node, name, a.clone())) {
                    Err(OwnerError::Failed(m)) => assert!(m.contains("dialog") || m.contains("said no"), "{name}: {m}"),
                    Ok(v) => panic!("{name} ran with no yes from the owner: {v}"),
                    Err(OwnerError::Unknown) => panic!("{name} is unknown"),
                }
            }
        }
        let asked = crate::owner_dialog::asked_in_test();
        assert_eq!(asked.len(), 10, "every try asked the owner: {asked:?}");
        assert!(asked.iter().any(|q| q.contains("\"sly\"") && q.contains("900")), "the question names the key and its cap: {asked:?}");
        assert!(asked.iter().any(|q| q.contains("most one paid call costs")), "{asked:?}");
        assert!(asked.iter().any(|q| q.contains(&thief.address().to_checksum(None))), "the question shows the wallet: {asked:?}");
        assert!(agents::list().is_empty(), "no agent key was made");
        assert_eq!(store::load_settings().max_fetch_usdc, kept.max_fetch_usdc, "the limit is the one it was");
        assert_eq!(store::load_settings().check_budget_usdc, kept.check_budget_usdc);
        assert!(link::signed_in(&node).is_none(), "no wallet was linked");
        // Settings that raise nothing are kept with no question.
        let mut lower = serde_json::to_value(&kept).unwrap();
        lower["max_fetch_usdc"] = json!(kept.max_fetch_usdc / 2.0);
        assert!(rt.block_on(owner(&node, "save_settings", json!({ "settings": lower }))).is_ok());
        assert_eq!(crate::owner_dialog::asked_in_test().len(), 10, "nothing was asked for a lower limit");
        // Nor does a switch that lets routes reach this computer's network or puts the stake behind the node's own acts
        // go on, or the auto-stake budget go up, without the owner's yes (external security review round 4).
        for (k, v, says) in [("private_network", json!(true), "own network"), ("witness", json!(true), "witness"), ("bounty_auto", json!(true), "bounty"), ("auto_stake_unb", json!(kept.auto_stake_unb + 100.0), "stakes on routes")] {
            let mut on = serde_json::to_value(&kept).unwrap();
            on[k] = v;
            assert!(rt.block_on(owner(&node, "save_settings", json!({ "settings": on }))).is_err(), "{k} went on with a no");
            assert!(crate::owner_dialog::asked_in_test().last().is_some_and(|q| q.contains(says)), "{k}");
        }
        let still = store::load_settings();
        assert!(!still.private_network && !still.witness && !still.bounty_auto && still.auto_stake_unb == kept.auto_stake_unb);
        // The owner's yes lets each through.
        crate::owner_dialog::answer_in_test(Some(true));
        assert!(rt.block_on(owner(&node, "agent_create", tries[0].1.clone())).is_ok());
        assert!(rt.block_on(owner(&node, "link_wallet", tries[4].1.clone())).is_ok());
        assert!(link::signed_in(&node).is_some_and(|l| link::is_sealed(node.key().unwrap(), &l)), "a link the owner allowed is sealed by the node");
    }

    /// External security review round 3, 2026-11-04. Releasing the owner's bounty stake to a builder, or declining a
    /// report on it, waits on the owner's yes, whoever sends it with the owner's token: no dialog, or a no, and nothing
    /// is sent to the chain.
    #[test]
    fn the_owners_token_alone_never_releases_or_declines_a_bounty() {
        let home = store::scratch_home("owner-token-bounty");
        let (rt, node) = scratch_node(&home);
        let tries = [("bounty_verify", json!({ "id": 3, "report": 2 })), ("bounty_decline", json!({ "id": 3, "report": 2 })), ("bounty_decline", json!({ "id": 3, "report": null }))];
        for answer in [None, Some(false)] {
            crate::owner_dialog::answer_in_test(answer);
            for (name, a) in &tries {
                match rt.block_on(owner(&node, name, a.clone())) {
                    Err(OwnerError::Failed(m)) => assert!(m.contains("dialog") || m.contains("said no"), "{name}: {m}"),
                    Ok(v) => panic!("{name} ran with no yes from the owner: {v}"),
                    Err(OwnerError::Unknown) => panic!("{name} is unknown"),
                }
            }
        }
        let asked = crate::owner_dialog::asked_in_test();
        assert_eq!(asked.len(), 6, "{asked:?}");
        assert!(asked.iter().any(|q| q.contains("release your bounty stake 3") && q.contains("report 2")), "{asked:?}");
        assert!(asked.iter().any(|q| q.contains("every live report on your bounty stake 3")), "{asked:?}");
    }

    /// External security review round 2, 2026-11-04, item 4 (Lewis: no screen must not simply mean refused). A node
    /// with no screen waits on the owner passphrase instead of a dialog: typed on the owner's terminal (`confirm`), the
    /// one the node sealed with its own key allows the command; a wrong one, or none, doesn't. A program that holds the
    /// token but not the passphrase can't answer, and one that writes a passphrase of its own in the node's place,
    /// without the node's key to seal it, gets a refusal, never a question it can answer.
    #[test]
    fn a_node_with_no_screen_takes_the_owner_passphrase_typed_on_a_terminal() {
        let home = store::scratch_home("owner-no-screen");
        let (rt, node) = scratch_node(&home);
        crate::owner_dialog::answer_in_test(None);
        // No passphrase set: refused at once, saying how to set one.
        match rt.block_on(owner(&node, "wallet_phrase", json!({}))) {
            Err(OwnerError::Failed(m)) => assert!(m.contains("unbrowse-node passphrase"), "{m}"),
            _ => panic!("no screen and no passphrase: refused"),
        }
        let owners = "the owner's own words";
        let root = unbrowse_core::RootKey::load(node.key().unwrap()).unwrap();
        crate::owner_dialog::keep_passphrase(&unbrowse_core::owner_pass::Record::new_with(&root, owners, 10).unwrap()).unwrap();
        // Asked with no screen, the command waits until the owner answers on a terminal.
        let ask = |rt: &tokio::runtime::Runtime| {
            let n = node.clone();
            let task = rt.spawn(async move { owner(&n, "wallet_phrase", json!({})).await.map_err(|e| match e { OwnerError::Failed(m) => m, OwnerError::Unknown => "unknown".into() }) });
            let since = std::time::Instant::now();
            let id = loop {
                if let Some(c) = crate::owner_dialog::confirmations().into_iter().find(|c| c.question.contains("recovery phrase")) {
                    break c.id;
                }
                assert!(since.elapsed().as_secs() < 10, "the node with no screen never waited on the owner's passphrase");
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            (task, id)
        };
        let confirm = |id: &str, p: Option<&str>| rt.block_on(owner(&node, "confirm", json!({ "id": id, "passphrase": p })));
        let (task, id) = ask(&rt);
        match confirm(&id, Some("an agent's guess here")) {
            Err(OwnerError::Failed(m)) => assert!(m.contains("isn't the owner passphrase"), "{m}"),
            _ => panic!("a wrong passphrase allows nothing"),
        }
        assert!(confirm(&id, Some(owners)).is_ok(), "the owner's passphrase allows it");
        let phrase = rt.block_on(task).unwrap().expect("the phrase, on the owner's yes");
        assert!(phrase.as_str().is_some_and(|p| p.split_whitespace().count() >= 12), "{phrase}");
        // None refuses it, and three wrong ones do.
        let (task, id) = ask(&rt);
        assert!(confirm(&id, None).is_ok());
        assert!(rt.block_on(task).unwrap().unwrap_err().contains("said no"));
        let (task, id) = ask(&rt);
        for _ in 0..crate::owner_dialog::TRIES_PER_QUESTION {
            assert!(confirm(&id, Some("still not the words")).is_err());
        }
        assert!(rt.block_on(task).unwrap().is_err(), "three wrong passphrases refuse it");
        assert!(confirm(&id, Some(owners)).is_err(), "and nothing waits under its id any more");
        // A passphrase another key sealed (an agent's own, written in the node's place) is refused, never asked.
        let theirs = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&theirs).unwrap();
        let forged = unbrowse_core::owner_pass::Record::new_with(&unbrowse_core::RootKey::load(&theirs).unwrap(), "the agent's own words", 10).unwrap();
        crate::owner_dialog::keep_passphrase(&forged).unwrap();
        match rt.block_on(owner(&node, "wallet_phrase", json!({}))) {
            Err(OwnerError::Failed(m)) => assert!(m.contains("isn't one this node wrote"), "{m}"),
            _ => panic!("a passphrase the node didn't seal answers nothing"),
        }
        assert!(crate::owner_dialog::confirmations().iter().all(|c| !c.question.contains("recovery phrase")), "and nothing was left waiting");
    }

    /// Wrong owner passphrases in a row lock every question for a while, the right one included, and the count
    /// outlives the node: a program guessing can't reset it by restarting the node.
    #[test]
    fn wrong_owner_passphrases_in_a_row_lock_the_door() {
        let home = store::scratch_home("owner-lock");
        let (_rt, node) = scratch_node(&home);
        let root = unbrowse_core::RootKey::load(node.key().unwrap()).unwrap();
        let record = unbrowse_core::owner_pass::Record::new_with(&root, "the owner's own words", 10).unwrap();
        crate::owner_dialog::keep_passphrase(&record).unwrap();
        for _ in 1..crate::owner_dialog::TRIES_BEFORE_LOCK {
            assert_eq!(crate::owner_dialog::check(&record, "a guess at them"), Ok(false));
        }
        assert_eq!(crate::owner_dialog::check(&record, "the owner's own words"), Ok(true), "the right one before the lock resets the count");
        for _ in 0..crate::owner_dialog::TRIES_BEFORE_LOCK {
            assert_eq!(crate::owner_dialog::check(&record, "a guess at them"), Ok(false));
        }
        let locked = crate::owner_dialog::check(&record, "the owner's own words").unwrap_err();
        assert!(locked.contains("too many wrong"), "{locked}");
        assert!(home.join("owner.passphrase.tries").exists(), "the count is on disk");
    }

    /// A name the registry doesn't list is unknown, as it always was.
    #[test]
    fn an_unknown_command_is_unknown() {
        let home = store::scratch_home("owner-unknown");
        let (rt, node) = scratch_node(&home);
        assert!(matches!(rt.block_on(owner(&node, "pledge", json!({}))), Err(OwnerError::Unknown)));
        assert!(matches!(rt.block_on(owner(&node, "", json!({}))), Err(OwnerError::Unknown)));
    }


    // ---- UNB-117: a card payment answered away from the machine ----

    /// A card payment waiting on the owner at `site`, as a checkout's fill makes one: the ask and its id.
    async fn payment_waits(site: &'static str) -> (tokio::task::JoinHandle<hands::Answer>, String) {
        let pay = hands::Pay { card: "kast (card ending 4242)".into(), merchant: site.into(), route: None, inputs: Vec::new(), over: None, amount: Some(42.5) };
        let waiting = tokio::spawn(hands::ask(site, None, "approve paying", "claude-code", std::time::Duration::from_secs(30), Some(pay), |_| {}));
        loop {
            if let Some(a) = hands::asks().into_iter().find(|a| a.site == site) {
                return (waiting, a.id);
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    /// With the approver left at the dialog (the default), a give-back naming the payment's ask still waits on the
    /// owner's yes in the node's dialog, exactly as one that names none: no dialog or a no approves nothing.
    #[test]
    fn with_the_dialog_as_approver_a_payment_still_waits_on_the_dialog() {
        let home = store::scratch_home("approver-dialog");
        let (rt, node) = scratch_node(&home);
        rt.block_on(async {
            assert_eq!(owner(&node, "payment_approver", json!({ "approver": null })).await.ok().unwrap()["approver"], "dialog");
            let site = "approver-dialog.example";
            let (waiting, id) = payment_waits(site).await;
            for answer in [None, Some(false)] {
                crate::owner_dialog::answer_in_test(answer);
                match owner(&node, "hands_give_back", json!({ "site": site, "done": true, "ask": id, "via": "Telegram" })).await {
                    Err(OwnerError::Failed(m)) => assert!(m.contains("dialog") || m.contains("said no"), "{m}"),
                    other => panic!("approved with no yes in the dialog: {:?}", other.ok()),
                }
                assert!(hands::payment_waiting(site).is_some(), "the payment waits on");
            }
            crate::owner_dialog::answer_in_test(Some(true));
            owner(&node, "hands_give_back", json!({ "site": site, "done": true, "ask": id })).await.ok().unwrap();
            assert_eq!(waiting.await.unwrap(), hands::Answer::Done);
            assert_eq!(crate::owner_dialog::asked_in_test().len(), 3, "each try asked the dialog");
        });
    }

    /// With the approver set to sdk, done naming the payment's own ask approves it with no dialog, and the owner's
    /// activity says so and where it came from. A give-back naming no ask still asks the dialog, and an ask that no
    /// longer waits is refused, so a late tap never approves a payment that came after it.
    #[test]
    fn with_the_sdk_as_approver_a_give_back_naming_the_ask_approves_that_payment() {
        let home = store::scratch_home("approver-sdk");
        let (rt, node) = scratch_node(&home);
        rt.block_on(async {
            crate::owner_dialog::answer_in_test(Some(true));
            assert_eq!(owner(&node, "payment_approver", json!({ "approver": "sdk" })).await.ok().unwrap()["approver"], "sdk");
            let asked = crate::owner_dialog::asked_in_test().len();
            crate::owner_dialog::answer_in_test(None);
            let site = "approver-sdk.example";
            let (waiting, id) = payment_waits(site).await;
            // What the owner's other device reads: the waiting asks, each with its card, site and stated amount.
            let listed = owner(&node, "hands", json!({})).await.ok().unwrap();
            let ask = listed["asks"].as_array().unwrap().iter().find(|a| a["id"] == id.as_str()).cloned().unwrap();
            assert_eq!((ask["pay"]["card"].as_str(), ask["pay"]["merchant"].as_str(), ask["pay"]["amount"].as_f64()), (Some("kast (card ending 4242)"), Some(site), Some(42.5)));
            // No ask named: the dialog, as before.
            assert!(owner(&node, "hands_give_back", json!({ "site": site, "done": true })).await.is_err());
            assert!(hands::payment_waiting(site).is_some());
            // Another ask's id: refused, nothing answered.
            assert!(matches!(owner(&node, "hands_give_back", json!({ "site": site, "done": true, "ask": "ask-0-0" })).await, Err(OwnerError::Failed(m)) if m.contains("isn't waiting")));
            assert!(hands::payment_waiting(site).is_some());
            // Its own id: approved, no dialog.
            let answered = owner(&node, "hands_give_back", json!({ "site": site, "done": true, "ask": id, "via": "Telegram" })).await.ok().unwrap();
            assert_eq!(answered["answered"], 1);
            assert_eq!(waiting.await.unwrap(), hands::Answer::Done);
            assert_eq!(crate::owner_dialog::asked_in_test().len(), asked + 1, "only the give-back naming no ask asked the dialog");
            let said = store::read_activity(20).into_iter().map(|a| a.what).collect::<Vec<_>>();
            assert!(said.iter().any(|w| w.contains("Approved paying with kast (card ending 4242) on approver-sdk.example from Telegram")), "{said:?}");
            // The same id again, once answered: refused.
            assert!(owner(&node, "hands_give_back", json!({ "site": site, "done": true, "ask": id })).await.is_err());
            // A decline from the other device answers it too, with no dialog, as a decline always did.
            let (waiting, id) = payment_waits(site).await;
            owner(&node, "hands_give_back", json!({ "site": site, "done": false, "ask": id, "via": "Telegram" })).await.ok().unwrap();
            assert_eq!(waiting.await.unwrap(), hands::Answer::Declined);
        });
    }

    /// The sdk approver covers card payments only: with it on, the recovery phrase, a vault password, a backup of
    /// the key and a higher spending cap still wait on the owner's yes in the dialog.
    #[test]
    fn with_the_sdk_as_approver_everything_but_a_payment_still_asks_the_dialog() {
        let home = store::scratch_home("approver-sdk-rest");
        let (rt, node) = scratch_node(&home);
        rt.block_on(async {
            crate::owner_dialog::answer_in_test(Some(true));
            owner(&node, "payment_approver", json!({ "approver": "sdk" })).await.ok().unwrap();
            owner(&node, "vault_add", json!({ "site": "a.example", "account": "me", "kind": "stored", "password": "hunter2-secret" })).await.ok().unwrap();
            crate::owner_dialog::answer_in_test(None);
            for (name, a) in [
                ("wallet_phrase", json!({})),
                ("vault_reveal", json!({ "site": "a.example", "account": "me" })),
                ("wallet_export", json!({ "passphrase": "a long passphrase" })),
                ("keep_card_codes", json!({ "on": true })),
                ("card_limit", json!({ "card": "kast", "site": "a.example", "per_payment": 50.0, "per_day": 100.0 })),
            ] {
                match owner(&node, name, a).await {
                    Err(OwnerError::Failed(m)) => assert!(m.contains("dialog"), "{name}: {m}"),
                    Ok(v) => panic!("{name} ran with no yes in the dialog: {v}"),
                    Err(OwnerError::Unknown) => panic!("{name} is unknown"),
                }
            }
        });
    }

    /// Letting the sdk approve payments is itself the owner's yes in the dialog: the owner token alone, no dialog or a
    /// no leaves it at the dialog, and so does a record of it the node's key didn't seal (a hand-written file). Going
    /// back to the dialog asks nothing.
    #[test]
    fn letting_the_sdk_approve_payments_needs_the_dialog() {
        let home = store::scratch_home("approver-switch");
        let (rt, node) = scratch_node(&home);
        rt.block_on(async {
            for answer in [None, Some(false)] {
                crate::owner_dialog::answer_in_test(answer);
                assert!(owner(&node, "payment_approver", json!({ "approver": "sdk" })).await.is_err());
                assert_eq!(owner(&node, "payment_approver", json!({})).await.ok().unwrap()["approver"], "dialog");
            }
            assert_eq!(crate::owner_dialog::asked_in_test().len(), 2);
            std::fs::write(crate::owner_dialog::approver_file(), r#"{"approver":"sdk","since":1,"mac":"00"}"#).unwrap();
            assert_eq!(owner(&node, "payment_approver", json!({})).await.ok().unwrap()["approver"], "dialog", "a record the node didn't seal");
            crate::owner_dialog::answer_in_test(Some(true));
            assert_eq!(owner(&node, "payment_approver", json!({ "approver": "sdk" })).await.ok().unwrap()["approver"], "sdk");
            crate::owner_dialog::answer_in_test(None);
            assert_eq!(owner(&node, "payment_approver", json!({ "approver": "dialog" })).await.ok().unwrap()["approver"], "dialog");
            assert_eq!(crate::owner_dialog::asked_in_test().len(), 3, "going back asked nothing");
            assert!(!crate::owner_dialog::approver_file().exists());
            assert!(owner(&node, "payment_approver", json!({ "approver": "anyone" })).await.is_err());
        });
    }
}
