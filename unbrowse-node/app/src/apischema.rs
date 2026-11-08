//! The shapes the node's two APIs answer with, as JSON Schema: the agent API's primitives (`api::PRIMITIVES`) and the
//! owner's commands (`commands::OWNER_COMMANDS`) name these by `{"$ref": "#/types/<Name>"}`. `agent-api.json` carries
//! them, so the SDKs and the web window's allowlist can be written from that one file. Each type keeps the name the
//! TypeScript SDK exports it under, and the fields as the node sends them (snake case, as on the wire): where the two
//! differ, the node is the truth, and the tests check real answers against these (`check`).
// The node itself reads none of this: `api::manifest` writes it out, from a test.
#![cfg_attr(not(test), allow(dead_code))]

use serde_json::{json, Map, Value};

/// A reference to one of `types()`.
pub fn r(name: &str) -> Value {
    json!({ "$ref": format!("#/types/{name}") })
}

/// `s`, or null.
pub fn or_null(s: Value) -> Value {
    json!({ "anyOf": [s, { "type": "null" }] })
}

/// An object with exactly these properties, `required` among them always there.
pub fn obj(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

/// The same, open to properties a flattened part adds (`allOf`, a tagged union's fields).
fn open(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

/// An object with exactly these properties, every one always there.
fn all(properties: Value) -> Value {
    let required: Vec<String> = properties.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

pub fn list(items: Value) -> Value {
    json!({ "type": "array", "items": items })
}

fn one_of(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

/// A tagged union's variant: `tag` is one of `values`, beside the variant's own fields.
fn variant(tag: &str, values: &[&str], mut properties: Value, required: &[&str], closed: bool) -> Value {
    let mut props = Map::new();
    props.insert(tag.into(), one_of(values));
    props.extend(properties.as_object_mut().map(std::mem::take).unwrap_or_default());
    let required: Vec<&str> = std::iter::once(tag).chain(required.iter().copied()).collect();
    if closed {
        obj(Value::Object(props), &required)
    } else {
        open(Value::Object(props), &required)
    }
}

/// The named types, sorted by name, each with its name as `title`.
pub fn types() -> Map<String, Value> {
    let s = || json!({ "type": "string" });
    let int = || json!({ "type": "integer" });
    let num = || json!({ "type": "number" });
    let yes = || json!({ "type": "boolean" });
    let s_null = || json!({ "type": ["string", "null"] });
    let int_null = || json!({ "type": ["integer", "null"] });
    let num_null = || json!({ "type": ["number", "null"] });
    let named: Vec<(&str, Value)> = vec![
        // ---- the agent API ----
        // `kind` says a file input takes a path to upload; a route listed by a node that predates file inputs has none.
        // A step of a route besides its last that may change something on the site: never an input of the agent's.
        ("RouteStep", all(json!({ "method": s(), "host": s(), "path": s() }))),
        ("RouteInput", obj(json!({ "name": s(), "default": s_null(), "secret": yes(), "kind": one_of(&["text", "file"]), "optional": yes(),
            "options": list(obj(json!({ "value": s(), "label": s() }), &["value"])) }), &["name", "default", "secret"])),
        (
            "Route",
            json!({ "anyOf": [
                obj(json!({ "id": s(), "site": s(), "what": s(), "method": s(), "path": s(), "write": yes(), "listed": yes(), "yours": yes(),
                    "inputs": list(r("RouteInput")), "link": s(), "also_sends": list(r("RouteStep")) }),
                    &["id", "site", "what", "method", "path", "write", "listed", "yours", "inputs"]),
                obj(json!({ "id": s(), "remote": { "type": "boolean", "enum": [true] }, "contributor": s(), "fee": num(),
                    "listed_as": all(json!({ "site": s(), "what": s() })), "unverified": s(), "over_max": s(), "reputation": r("Reputation"), "link": s() }),
                    &["id", "remote", "contributor", "fee", "listed_as", "unverified", "reputation"]),
            ] }),
        ),
        ("CardLimit", all(json!({ "card": s(), "site": s(), "per_payment": num(), "per_day": num(), "day": int(), "spent": num() }))),
        ("CardCodes", all(json!({ "on": yes(), "forgotten": list(s()) }))),
        (
            "LinkPreview",
            obj(json!({ "link": s(), "site": s(), "entry": s(), "routes": list(r("Route")), "checked": yes(), "unavailable": s(), "next": s() }),
                &["link", "site", "routes", "next"]),
        ),
        ("Retry", one_of(&["as_is", "check_first", "never"])),
        ("Cut", all(json!({ "at": s(), "kept": int(), "total": int(), "unit": one_of(&["items", "chars"]) }))),
        ("Truncated", all(json!({ "kept_bytes": int(), "total_bytes": int(), "cuts": list(r("Cut")), "whole": s_null(), "note": s() }))),
        ("AnswerField", obj(json!({ "path": s(), "kind": one_of(&["text", "long text", "number", "true/false", "money", "link", "date", "address", "list", "object", "empty"]), "example": s() }), &["path", "kind"])),
        (
            "Fields",
            obj(json!({ "returned": list(s()), "more": list(r("AnswerField")), "more_total": int(), "whole": yes(), "add": s() }), &["returned", "more", "more_total", "whole"]),
        ),
        (
            "CallResult",
            obj(
                json!({ "ok": yes(), "ms": int(), "data": {}, "error": s_null(), "paid_usdc": num_null(),
                    "paid_unb": { "type": ["number", "null"], "description": "@deprecated The same as paid_usdc, under its name from before fees were USDC." },
                    "possible_commit": yes(), "retry": or_null(r("Retry")), "truncated": or_null(r("Truncated")), "fields": or_null(r("Fields")),
                    "ignored_inputs": list(s()), "inputs": list(s()), "also_sends": list(r("RouteStep")), "notes": list(s()), "more": { "type": "object", "additionalProperties": s() }, "bounties": r("BountyAsks"),
                    "browser": yes(), "session": one_of(&["recomputed", "signed_in", "browser"]), "next": list(r("Next")), "network": all(json!({ "entry_id": s(), "content_id": s(), "contributor": s_null(), "served_by": s_null(), "cached": yes(),
                        "listed_as": s(), "ran_on": s() })) }),
                &["ok", "ms", "data", "error", "paid_usdc", "paid_unb", "possible_commit", "retry", "truncated"],
            ),
        ),
        // A route this answer feeds (`feeds::Next`): each of its inputs is read from a field of one of the answer's records.
        (
            "Next",
            all(json!({ "route": s(), "what": s(),
                "address": { "type": "string", "description": "Where a call of the route goes (its last step): each input's place in braces by its name ({item}), and each constant piece of the path written out. Any other place in braces is one keeps lists (a query value is never written out), or one filled at call time from elsewhere (an earlier answer, the session)." },
                "reads": { "type": "string", "description": "What a call of the route reads: one record of records, by the inputs it fills, each call sending what keeps lists as it was learned." },
                "records": s(),
                "inputs": { "type": "object", "additionalProperties": r("NextInput"), "description": "The inputs this edge fills, by name: where in this answer each one's value is, for any record of records. An input it doesn't fill is one with no default, yours to give or leave out, or a secret the node fills from the vault." },
                "example": { "type": "object", "additionalProperties": s(), "description": "The inputs for the first record that has them all, ready to send." },
                "keeps": { "type": "array", "items": r("NextKept"), "description": "Every value the call sends as it was learned, in any step and wherever it sits: what stays the same whichever record it reads. From one list the node can't tell a word of the site's address from a value pinned to the record the route was learned on: judge them before you read a record by it." } })),
        ),
        // A value a route `next` names sends as it was learned (`feeds::Kept`).
        (
            "NextKept",
            all(json!({
                "step": { "type": "integer", "description": "The call's step it is sent in, 0 for the first; the last is the one address names." },
                "at": { "anyOf": [
                    variant("in", &["path"], json!({ "key": int() }), &["key"], true),
                    variant("in", &["query", "header", "cookie", "json", "form"], json!({ "key": s() }), &["key"], true),
                    variant("in", &["part"], json!({ "key": list(s()) }), &["key"], true),
                    variant("in", &["url"], json!({}), &[], true),
                ], "description": "Where it sits: the path piece at key (0 is the first after the host), the query value, header or cookie named key, a JSON body's leaf at the pointer key (/listing), a form body's field named key, or a multipart part (its name, and the leaf's pointer inside it)." },
                "value": { "type": ["string", "null"], "description": "The value, written out for a constant piece of the path; null for one at a place the node never shows (a query, a body, a header, a cookie) and for one seen once (a nonce, a token)." },
                "learned": { "type": "string", "enum": ["constant", "seen_once"], "description": "constant: the walk confirmed it is the call's own. seen_once: seen once with no source the walk shows; the site's, or that one sighting's." } })),
        ),
        // Where one input of a route `next` names is in the answer (`feeds::Source`, with `feeds::Fit` beside it).
        (
            "NextInput",
            json!({ "anyOf": [
                variant("in", &["record"], json!({ "field": { "type": "string", "description": "The record's field, by its full path (results[].slug): each record's own value." }, "fit": r("NextFit") }), &["field"], true),
                variant("in", &["answer"], json!({ "field": { "type": "string", "description": "A field of the answer outside any list (cik): the same for every record." }, "fit": r("NextFit") }), &["field"], true),
                variant("in", &["asked"], json!({ "input": { "type": "string", "description": "An input this call was asked with: the same value again." }, "fit": r("NextFit") }), &["input"], true),
            ] }),
        ),
        // How the field's value is written into the input's; no fit means as it is.
        (
            "NextFit",
            json!({ "anyOf": [
                variant("fit", &["joined"], json!({}), &[], true),
                variant("fit", &["number"], json!({ "width": { "type": "integer", "description": "The same number written with this many digits, zeros in front; 0 for as few as it takes." } }), &["width"], true),
                variant("fit", &["piece"], json!({ "of": { "anyOf": [
                    variant("in", &["path"], json!({ "key": int() }), &["key"], true),
                    variant("in", &["query"], json!({ "key": s() }), &["key"], true),
                ], "description": "The field is a link to the route's address; the input is its piece here: the path piece at key (0 is the first after the host), or the query value named key." } }), &["of"], true),
            ], "description": "joined: the value's letters and digits only (1234567890-12-345678 as 123456789012345678). number: the same number, at width. piece: a piece of a link." }),
        ),
        ("RouteFailure", json!({ "anyOf": [all(json!({ "route_id": s(), "error": s_null() })), all(json!({ "entry_id": s(), "error": s_null() }))] })),
        ("PaymentRefused", all(json!({ "entry_id": s(), "error": s(), "why": s() }))),
        ("NetworkSkipped", all(json!({ "entries": list(all(json!({ "entry_id": s(), "fee_usdc": num() }))), "max_fetch_usdc": num(), "why": s() }))),
        // The site's listings in other words than the goal's, for the agent to judge and call by entry id (R3.2).
        ("NetworkOffers", all(json!({ "entries": list(all(json!({ "entry_id": s(), "what": s(), "fee_usdc": num() }))), "next": s() }))),
        // An entry's standing among its route's entries (R3.36), as this node computes it from the chain.
        (
            "Reputation",
            all(json!({ "default": yes(), "unverified": yes(), "counted_uses": int(), "pass_rate": num(), "unavailable": yes(), "version": int() })),
        ),
        ("NetworkEntry", all(json!({ "id": s(), "contributor": s(), "fee": num(), "listed_as": all(json!({ "site": s(), "what": s() })), "reputation": r("Reputation") }))),
        (
            "DoResult",
            json!({ "anyOf": [
                variant("how", &["called", "learned"], json!({ "route": r("Route"), "result": r("CallResult"), "picked_by": s(),
                    "route_failed": r("RouteFailure"), "network_skipped": r("NetworkSkipped"), "network_offers": r("NetworkOffers"), "payment_refused": r("PaymentRefused") }), &["route", "result"], true),
                variant("how", &["network"], json!({ "entry": r("NetworkEntry"), "result": r("CallResult"), "route_failed": r("RouteFailure"), "explored": yes() }),
                    &["entry", "result"], true),
                variant("how", &["browse"], json!({ "site": s(), "page": s(), "why": s(), "next": s(), "route_failed": r("RouteFailure"),
                    "network_skipped": r("NetworkSkipped"), "network_offers": r("NetworkOffers"), "payment_refused": r("PaymentRefused") }), &["site", "page", "why", "next"], true),
                variant("how", &["pages"], json!({ "ms": int(), "count": { "type": "object", "additionalProperties": int() }, "pages": list(r("PageAnswer")),
                    "fields": { "type": "object", "additionalProperties": list(r("AnswerField")) }, "pending": list(s()), "next": s() }), &["ms", "count", "pages", "fields"], true),
            ] }),
        ),
        // One page of several asked at once (`do_pages`).
        (
            "PageAnswer",
            obj(
                json!({ "url": s(), "how": one_of(&["called", "learned", "network", "browse", "error"]), "ms": int(), "ok": yes(), "route_id": s(), "data": {},
                    "error": s_null(), "truncated": or_null(r("Truncated")), "fields": list(r("AnswerField")), "why": s(), "next": s(), "route_failed": r("RouteFailure") }),
                &["url", "how", "ms", "ok"],
            ),
        ),
        ("LearnedRoute", all(json!({ "route_id": s(), "what": s(), "inputs": list(s()), "write": yes() }))),
        (
            "BrowseReply",
            obj(
                json!({ "site": s(), "output": s(), "learned": list(r("LearnedRoute")), "route_for_goal": r("LearnedRoute"), "note": s(),
                    "owner": one_of(&["done", "declined", "no_answer"]), "url": s(), "waited_s": int(), "needs_owner": yes(), "next": list(s()) }),
                &["site", "output"],
            ),
        ),
        // `browser` and `browser_fetch` are absent from a node older than the browser add-on.
        ("Whoami", obj(json!({ "agent": s(), "address": s(), "node": s(), "browser": r("BrowserState"), "browser_fetch": yes() }), &["agent", "address", "node"])),
        ("BrowserState", one_of(&["present", "missing", "installing"])),
        // A bug report (`report.rs`): the route's shape and the agent's last error are the node's additions, and
        // `contents` is the report as the relay is sent it, without the install id.
        ("ReportRoute", all(json!({ "method": s(), "host": s(), "path": s(), "inputs": list(s()), "write": yes(), "steps": int() }))),
        ("ReportLastError", obj(json!({ "tool": one_of(crate::report::TOOLS), "class": s(), "error": s() }), &["tool", "class"])),
        (
            "ReportContents",
            obj(
                json!({ "kind": one_of(crate::report::KINDS), "summary": s(), "expected": s(), "got": s(), "goal": s(), "error": s(), "url": s(),
                    "tool": one_of(crate::report::TOOLS), "route": r("ReportRoute"), "last_error": r("ReportLastError"), "version": s(), "os": s(),
                    "source": one_of(&["agent", "node"]) }),
                &["kind", "version", "os", "source"],
            ),
        ),
        (
            "ReportResult",
            obj(
                json!({ "report": one_of(&["sent", "queued", "already_sent", "limited", "off", "refused"]), "fingerprint": s(),
                    "scrubbed": { "type": "object", "additionalProperties": int() }, "contents": r("ReportContents"), "public": s(), "next": s(),
                    "why": s(), "issue": s(), "new_issue": yes(), "reports": int() }),
                &["report", "fingerprint", "scrubbed", "contents", "public", "next"],
            ),
        ),
        // What an agent said of a route from its answers (`unbrowse_judge`), as the route now holds it.
        ("WrongPage", all(json!({ "page": s(), "why": s() }))),
        ("Judged", all(json!({ "wrong_pages": list(r("WrongPage")), "named": yes(), "fields": list(s()), "writes": yes() }))),
        ("JudgeResult", all(json!({ "route": r("Route"), "judged": r("Judged"), "next": s() }))),
        // What a passed call's result asks the agent about bounties (spec §88): intents to judge for the route it
        // called, the owner's reports on the entry it called, and reports owed an answer soon.
        (
            "BountyAsks",
            all(json!({
                "judge": list(all(json!({ "route_id": s(), "intent_id": s(), "intent": s(), "open_unb": num() }))),
                "release": list(all(json!({ "bounty": int(), "report": int(), "intent": s() }))),
                "owed": list(all(json!({ "bounty": int(), "report": int(), "intent": s(), "entry": s(), "answer_by": int(), "epochs_left": int() }))),
                "next": s()
            })),
        ),
        // The agent's answer to a bounty ask, as the node kept it (`unbrowse_judge` with intent, or bounty and report).
        (
            "BountyAnswer",
            all(json!({
                "answered": all(json!({ "route_id": s(), "intent_id": s_null(), "bounty": int_null(), "report": int_null(), "does": yes() })),
                "next": s()
            })),
        ),
        ("Login", obj(json!({ "ref": s(), "site": s(), "code": s() }), &["ref", "site"])),
        (
            "Card",
            // `cvv` only for a card kept with its security code, which the vault keeps only when the owner chose to (#185).
            obj(json!({ "label": s(), "last4": s(), "number": s(), "expiry": s(), "month": s(), "year": s(), "yy": s(), "cvv": s(), "name": s() }),
                &["label", "last4", "number", "expiry", "month", "year", "yy", "name"]),
        ),
        // ---- the owner's commands ----
        ("Identity", all(json!({ "address": s(), "created": yes() }))),
        ("OwnerLink", all(json!({ "owner": s_null(), "waiting": yes(), "error": s_null() }))),
        ("LinkStart", all(json!({ "url": s(), "opened": yes() }))),
        ("LinkMessage", all(json!({ "message": s(), "nonce": s(), "owner": s() }))),
        ("GasShort", all(json!({ "have": num(), "need": num(), "why": s(), "chain_id": int() }))),
        (
            "Funding",
            all(json!({ "live": s_null(), "short": or_null(r("GasShort")), "site": s(), "address": s(), "identity_usdc": num_null(),
                "deposit_floor_usdc": num(), "deposited_usdc": num_null(), "fund_usdc": num_null(),
                "other_chains": or_null(all(json!({ "cctp_domain": int(), "cctp_messenger": s(), "gateway_minter": s() }))) })),
        ),
        // The Money screen's one reply (`money.rs`): decimal strings of USDC, but the security hold, in UNB points.
        (
            "Money",
            all(json!({ "balance": s(), "available_to_spend": s(), "needed_to_start": s(), "add_funds_url": s_null(),
                "payments": one_of(&["test", "open", "not_open", "offline", "starting"]),
                "parts": all(json!({ "at_address": s(), "kept_for_fees": s(), "deposit": s(), "account_deposit": s_null(), "signed": s() })),
                "agents": list(all(json!({ "index": int(), "name": s(), "daily_limit": s(), "spent_today": s(), "pays_from": one_of(&["node", "account"]) }))),
                "earnings": all(json!({ "available": s(), "on_hold": s(), "security_hold": s() })) })),
        ),
        ("AddFunds", all(json!({ "url": s(), "opened": yes() }))),
        ("ShareMode", one_of(&["used", "all", "off"])),
        (
            "ShareBlocked",
            json!({ "anyOf": [
                variant("kind", &["locked", "network_off"], json!({}), &[], true),
                variant("kind", &["no_settlement"], json!({ "error": s() }), &["error"], true),
                variant("kind", &["no_gas"], json!({ "have": num(), "need": num(), "message": s() }), &["have", "need", "message"], true),
            ] }),
        ),
        (
            "ShareStanding",
            json!({ "anyOf": [
                variant("why", &["listed", "off", "opted_out", "not_run_yet", "queued", "preview"], json!({}), &[], false),
                variant("why", &["local"], json!({ "signed_in": yes() }), &["signed_in"], false),
                variant("why", &["unspread"], json!({ "poster": yes() }), &["poster"], false),
                variant("why", &["excluded"], json!({ "host": s() }), &["host"], false),
                variant("why", &["not_shareable"], json!({ "reason": s() }), &["reason"], false),
                variant("why", &["below_threshold"], json!({ "days": int(), "runs": int(), "days_needed": int(), "runs_needed": int() }),
                    &["days", "runs", "days_needed", "runs_needed"], false),
                variant("why", &["cap_reached"], json!({ "per_day": int() }), &["per_day"], false),
                variant("why", &["blocked"], json!({ "reason": r("ShareBlocked") }), &["reason"], false),
                variant("why", &["failed"], json!({ "error": s() }), &["error"], false),
            ] }),
        ),
        (
            "ShareRoute",
            json!({ "allOf": [
                open(json!({ "id": s(), "site": s(), "what": s(), "share": { "type": ["boolean", "null"] }, "passed": int(), "days": int() }),
                    &["id", "site", "what", "share", "passed", "days"]),
                r("ShareStanding"),
            ] }),
        ),
        (
            "ShareStatus",
            all(json!({ "mode": r("ShareMode"), "per_day": int(), "listed_today": int(), "blocked": or_null(r("ShareBlocked")), "routes": list(r("ShareRoute")) })),
        ),
        ("NodeInfo", all(json!({ "name": s(), "version": s(), "api_port": int(), "dev": yes(), "terms_version": s() }))),
        ("TermsText", all(json!({ "version": s(), "terms": s(), "privacy": s() }))),
        ("Site", all(json!({ "host": s(), "walked": int_null() }))),
        ("Session", all(json!({ "host": s(), "cookies": int(), "updated": int_null() }))),
        ("Settings", settings(false)),
        ("KeptRouteInput", all(json!({ "name": s(), "secret": yes(), "default": s_null() }))),
        (
            "KeptRoute",
            obj(
                json!({ "id": s(), "site": s(), "what": s(), "method": s(), "path": s(), "root": s(), "inputs": list(r("KeptRouteInput")),
                    "steps": int(), "browser_assisted": yes(), "write": yes(), "provisional": yes(), "learned_at": int(),
                    "stats": all(json!({ "calls": int(), "passed": int(), "last_ms": int_null(), "last_at": int_null(), "last_error": s_null(),
                        "pass_days": int(), "last_pass_day": int(), "fields_rule": int() })),
                    "listing": or_null(all(json!({ "entry_id": s(), "tx": s(), "listed_at": int(), "live": yes() }))),
                    "yours": yes(),
                    // The socket a route opens, and the learner's graph of its steps: the node's own records, read back
                    // only by the node.
                    "socket": { "type": "object" },
                    "fetched": r("FetchedFrom"),
                    "share": yes(),
                    "graph": { "type": "object" } }),
                &["id", "site", "what", "method", "path", "root", "inputs", "steps", "browser_assisted", "write", "provisional", "learned_at", "stats",
                    "listing", "yours", "graph"],
            ),
        ),
        ("FetchedFrom", all(json!({ "entry_id": s(), "route_id": s(), "agent_id": s(), "content_id": s(), "listed_as": s(), "fetched_at": int() }))),
        ("RouteChain", all(json!({ "id": s(), "listed": yes(), "live": yes(), "fee": num(), "held": yes(), "staked": num(), "stake_counts": yes(), "pool_earned": num(), "last_check": int(), "lapse": int(), "cooling": num() }))),
        ("RouteStake", all(json!({ "staked": num(), "counts": yes(), "earned": num(), "last_check": int(), "lapse": int(), "checked": list(s()), "cooling": num(), "cool_until": int() }))),
        ("Checked", all(json!({ "route": s(), "entry": s(), "claim": s_null(), "stake": r("RouteStake") }))),
        ("ProofListing", all(json!({ "routeId": s(), "site": s(), "contentId": s(), "agentId": s(), "version": int(), "supersedes": s(), "terms": s() }))),
        ("ProofListings", all(json!({ "a": r("ProofListing"), "sig_a": s(), "b": r("ProofListing"), "sig_b": s() }))),
        ("FraudCommitted", all(json!({ "tx": s(), "pair": s() }))),
        ("Backed", all(json!({ "route": s(), "entries": list(s()), "staked": num(), "counts": yes(), "lapse": int(), "cooling": num(), "by_use": yes() }))),
        ("Backing", all(json!({ "budget": num(), "risk": s(), "routes": list(r("Backed")) }))),
        ("CandidateEntry", all(json!({ "entry": s(), "contributor": s(), "fee": num() }))),
        ("Candidate", all(json!({ "route": s(), "entries": list(r("CandidateEntry")), "counted": num(), "inflow": num(), "net_per_unb": num(),
            "check_price": num(), "staked": num(), "picked": yes() }))),
        ("Candidates", all(json!({ "budget": num(), "stake": num(), "check_budget": num(), "check_spent": num(), "risk": s(), "routes": list(r("Candidate")) }))),
        ("Verified", all(json!({ "route": s(), "entry": s(), "staked": num(), "stake_tx": s_null(), "check": {}, "note": s() }))),
        ("VoteCommitted", all(json!({ "tx": s(), "salt": s() }))),
        ("LeftNetwork", all(json!({ "tx": s(), "back_at": int() }))),
        (
            "DomainProof",
            all(json!({ "domain": s(), "wallet": s(), "url": s(), "file": s(), "served": s_null(), "unreachable": s_null(), "deposit_usdc": num(),
                "request": int_null(), "tx": s_null(), "next": s() })),
        ),
        (
            "DomainRound",
            all(json!({ "id": int(), "recheck": yes(), "state": one_of(&["waiting", "drawn", "done", "none"]), "witnesses": list(s()), "committed": int(),
                "revealed": int(), "named": int(), "commit_end": int(), "reveal_end": int() })),
        ),
        (
            "DomainStatus",
            all(json!({ "domain": s(), "wallet": s_null(), "proven_by": one_of(&["dnssec", "http", "none"]), "release_at": int_null(), "escrow_usdc": num(),
                "backlog_usdc": num(), "checking": yes(), "seasoned": yes(), "round": or_null(r("DomainRound")) })),
        ),
        (
            "OwnerCallResult",
            obj(
                json!({ "ok": yes(), "ms": int(), "data": {}, "error": s_null(), "possible_commit": yes(), "retry": or_null(r("Retry")),
                    "session": one_of(&["recomputed", "signed_in", "browser"]) }),
                &["ok", "ms", "data", "error", "possible_commit", "retry"],
            ),
        ),
        (
            "Activity",
            all(json!({ "at": int(), "who": s(), "site": s(), "what": s(), "kind": s(), "result": s(), "ms": int_null(), "unb": num_null(), "tx": s_null(),
                "note": s_null() })),
        ),
        (
            "Agent",
            obj(
                json!({ "index": int(), "name": s(), "address": s(), "cap_usdc": { "type": "number", "description": "The most the key spends a day, in USDC." },
                    "cap_unb": { "type": "number", "description": "@deprecated The same as cap_usdc, under its name from before fees were USDC." },
                    "expires": int(), "created": int(), "revoked": yes(), "tx": s_null(),
                    "salt": s(), "auto": yes(), "cap_set": yes(), "payers": list(json!({ "type": "array" })) }),
                &["index", "name", "address", "cap_usdc", "cap_unb", "expires", "created", "revoked", "tx"],
            ),
        ),
        ("NewAgent", all(json!({ "agent": r("Agent"), "setup": s() }))),
        ("AgentSpend", all(json!({ "index": int(), "spent": num(), "cap": num() }))),
        (
            "VaultLogin",
            all(json!({ "site": s(), "account": s(), "kind": one_of(&["derived", "stored"]), "counter": int(), "created": int(), "code": yes() })),
        ),
        ("VaultImport", all(json!({ "added": int(), "codes": int(), "known": int(), "skipped": list(all(json!({ "why": s(), "count": int() }))) }))),
        ("BrowserFound", all(json!({ "name": s(), "path": s(), "downloaded": yes() }))),
        (
            "Browsers",
            all(json!({
                "using": s_null(), "chosen": s_null(), "found": list(r("BrowserFound")), "downloading": yes(), "download_error": s_null(),
                "program": s_null(), "state": r("BrowserState"), "fetch": yes()
            })),
        ),
        ("Restored", all(json!({ "address": s(), "previous": s_null() }))),
        ("KeyBackup", all(json!({ "address": s(), "backup": s() }))),
        (
            "EarningsLine",
            all(json!({ "earned": num(), "vesting": num(), "withdrawable": num(), "withdrawn": num(), "to_bond": num(), "uncollected": num(), "held": num() })),
        ),
        (
            "Earnings",
            all(json!({ "routes": r("EarningsLine"), "serving": r("EarningsLine"), "verifying": r("EarningsLine"), "vesting": num(), "withdrawable": num() })),
        ),
        (
            "WalletGrant",
            all(json!({ "wallet": s(), "settlement": s(), "deposit_usdc": num(), "calls": list(all(json!({ "to": s(), "data": s(), "what": s() }))) })),
        ),
        (
            "WalletRenew",
            all(json!({ "url": s_null(), "opened": yes(), "calls": list(all(json!({ "to": s(), "data": s(), "what": s() }))) })),
        ),
        (
            "OwnerNodes",
            all(json!({
                "wallet": s(), "deposit_usdc": num(), "renew_by": { "type": ["integer", "null"] },
                "keys": list(obj(json!({ "agent": s(), "cap_usdc": num(), "expiry": int(), "revoked": yes(), "spent_usdc": num(), "this_node": yes(), "name": s_null() }), &["agent", "cap_usdc", "expiry", "revoked", "spent_usdc", "this_node", "name"])),
            })),
        ),
        ("Earning", all(json!({ "budget_unb": num(), "risk": s() }))),
        (
            "Passkey",
            all(json!({ "id": s(), "site": s(), "account": s(), "created": int(), "used": int_null(), "how": one_of(&["auto", "manual"]) })),
        ),
        ("Passkeys", all(json!({ "on": yes(), "never": list(s()), "passkeys": list(r("Passkey")) }))),
        ("PasskeyArmed", all(json!({ "site": s(), "until": int(), "how": s() }))),
        (
            "UpdateStatus",
            all(json!({ "running": s(), "enabled": yes(), "latest": s_null(), "min_version": s_null(), "outdated": yes(), "checking": yes(),
                "ready": s_null(), "error": s_null(), "channel": s_null(), "halted": s_null() })),
        ),
        (
            "Deployment",
            all(json!({ "usdc": s(), "usdc_decimals": int(), "unb": s(), "pool": s(), "settlement": s(), "dnssec": s(), "domains": s(), "escrow_wait": int(), "bounties": or_null(s()), "chain_id": int(),
                "block": int(), "code": s() })),
        ),
        ("ChainStatus", all(json!({ "up": yes(), "error": s_null(), "rpc": s(), "network": s(), "deployment": or_null(r("Deployment")), "settlement_missing": yes(), "payments": s() }))),
        (
            "Wallet",
            all(json!({ "address": s(), "chain_id": int(), "block": int(), "epoch": int(), "epoch_ends_in": int(), "usdc": s(), "unb": s(),
                "settlement": s(), "held": num(), "unb_held": num(), "deposit": num(), "pending_withdrawal": num(),
                "withdraw_epoch": int(), "bond": num(), "bond_cooling": num(), "bond_free": num(), "bond_left": yes(),
                "marked_until": int(), "marks": int(),
                // Each day as [day, USDC earned].
                "earned": all(json!({ "entries": num(), "holding": num(), "pool": num(), "lines": int(), "by_day": list(list(num())) })),
                "vesting": num(), "vested": num(), "fee": num(), "pricing": r("Pricing"), "split": r("Split") })),
        ),
        ("Split", all(json!({ "contributor": int(), "site": int(), "platform": int(), "serving": int(), "burn": int() }))),
        ("Pricing", all(json!({ "auto": yes(), "floor": num(), "ceiling": num(), "epoch": int(), "block": int(), "lines": int() }))),
        (
            "BountyReport",
            all(json!({ "id": int(), "entry": s(), "builder": s(), "at": int(), "respond_by": int(),
                "status": one_of(&["live", "declined", "void", "answered", "released"]), "late": yes() })),
        ),
        (
            "BountyView",
            all(json!({ "id": int(), "intent": s(), "intent_id": s(), "poster": s(), "mine": yes(), "state": one_of(&["none", "open", "released", "withdrawn", "burned"]),
                "amount": num(), "open_on_intent": num(), "since": int(), "epoch": int(),
                "withdraw": one_of(&["none", "waiting", "blocked", "ready", "closed"]), "exit_at": int(), "unanswered": int(),
                "silence_deadline": int_null(), "burnable": yes(), "reports": list(r("BountyReport")), "entry": s_null(), "route": s_null(), "builder": s_null() })),
        ),
        ("BountyAuto", all(json!({ "on": yes() }))),
        ("BountyDone", all(json!({ "id": int(), "did": one_of(&["posted", "reported", "named", "declined", "withdraw_requested", "withdrawn"]), "txs": list(s()), "note": s() }))),
        ("BoardRow", all(json!({ "contributor": s(), "entries": int(), "lines": int(), "earned": num(), "sites": int() }))),
        (
            "EntryStanding",
            all(json!({ "id": s(), "contributor": s(), "fee": num(), "yours": yes(), "default": yes(), "unverified": yes(), "unavailable": yes(),
                "counted_uses": int(), "pass_rate": num() })),
        ),
        ("RouteEntries", all(json!({ "site": s(), "what": s(), "default": s_null(), "entries": list(r("EntryStanding")) }))),
        ("HandsBrowser", all(json!({ "site": s(), "url": s(), "held": yes(), "walk": s() }))),
        (
            "HandsAsk",
            obj(
                json!({ "id": s(), "site": s(), "why": s(), "agent": s(), "asked_at": int(), "expires_at": int(),
                    // A payment the owner is asked to approve: the card, where it goes, and for a route call what the
                    // route does and the other values it sends.
                    "pay": obj(json!({ "card": s(), "merchant": s(), "route": s(), "inputs": list(s()) }), &["card", "merchant"]) }),
                &["id", "site", "why", "agent", "asked_at", "expires_at"],
            ),
        ),
        ("Hands", all(json!({ "browsers": list(r("HandsBrowser")), "asks": list(r("HandsAsk")), "watching": s_null() }))),
        ("HandsPage", all(json!({ "site": s(), "url": s(), "walk": s(), "width": num(), "height": num(), "held": yes() }))),
        (
            "HandsInput",
            json!({ "anyOf": [
                variant("kind", &["click"], json!({ "x": num(), "y": num(), "clicks": int() }), &["x", "y"], false),
                variant("kind", &["scroll"], json!({ "x": num(), "y": num(), "dy": num(), "dx": num() }), &["x", "y", "dy"], false),
                variant("kind", &["text"], json!({ "text": s() }), &["text"], false),
                variant("kind", &["key"], json!({ "key": one_of(&["Enter", "Tab", "Backspace", "Delete", "Escape", "ArrowLeft", "ArrowUp",
                    "ArrowRight", "ArrowDown", "Home", "End", "PageUp", "PageDown"]) }), &["key"], false),
            ] }),
        ),
    ];
    let mut sorted: Vec<(&str, Value)> = named;
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    sorted
        .into_iter()
        .map(|(name, schema)| {
            let mut titled = Map::new();
            titled.insert("title".into(), json!(name));
            if let Value::Object(o) = schema {
                titled.extend(o);
            }
            (name.to_string(), Value::Object(titled))
        })
        .collect()
}

/// The owner's settings: as the node answers them (every field there but `list_per_day`, which is left out when it is
/// the mode's own), or, for `taking`, as `save_settings` takes them: only the fields a settings file has always had
/// are needed, the rest read their defaults, `share_routes` also reads an older file's switch, and anything else is
/// read past.
pub fn settings(taking: bool) -> Value {
    let (s, int, num, yes) = (json!({ "type": "string" }), json!({ "type": "integer" }), json!({ "type": "number" }), json!({ "type": "boolean" }));
    let props = json!({
        "map_while_browsing": yes, "hold_routes": yes, "signed_in_calls": yes, "paused": yes, "api_port": int, "storage_gb": num,
        "excluded": list(s.clone()),
        "proxies": { "type": "object", "additionalProperties": { "type": "string" } },
        "shared_mint": yes,
        "share_routes": if taking { json!({ "anyOf": [r("ShareMode"), yes] }) } else { r("ShareMode") },
        "share_notice_seen": yes,
        "share_previewed": yes,
        "share_preview_told": { "type": ["integer", "null"] },
        "list_per_day": if taking { json!({ "type": ["integer", "null"] }) } else { int },
        "private_network": yes, "terms_accepted": { "type": ["string", "null"] }, "peer_network": yes, "light": yes, "auto_update": yes, "fetch_browser": yes, "headless_only": yes,
        "update_channel": { "type": ["string", "null"], "enum": ["stable", "canary", null] },
        "passkeys": yes, "passkeys_never": list(s.clone()), "chain": s, "max_fetch_usdc": num, "deposit_floor_usdc": num, "auto_stake_unb": num, "check_budget_usdc": num,
        "gas_reserve_usdc": num, "claim_gas_share": num, "witness": yes, "bounty_auto": yes, "keep_card_codes": yes
    });
    if taking {
        return open(props, &["map_while_browsing", "hold_routes", "signed_in_calls", "paused", "api_port", "storage_gb", "excluded"]);
    }
    let required: Vec<String> = props.as_object().unwrap().keys().filter(|k| *k != "list_per_day").cloned().collect();
    let required: Vec<&str> = required.iter().map(String::as_str).collect();
    obj(props, &required)
}

/// Whether `value` is what `schema` describes, its `$ref`s read from `types`: the part of JSON Schema these schemas
/// use (`type`, with a list for nullable; `properties`, `required`, `additionalProperties`, `items`, `enum`, `anyOf`,
/// `allOf` and `$ref`). Else where it first differs, as a path into `value`, and how.
#[cfg(test)]
pub fn check(schema: &Value, value: &Value, types: &Map<String, Value>) -> Result<(), String> {
    check_at(schema, value, types, "$")
}

#[cfg(test)]
fn check_at(schema: &Value, value: &Value, types: &Map<String, Value>, at: &str) -> Result<(), String> {
    let Some(schema) = schema.as_object() else { return Err(format!("{at}: the schema isn't an object")) };
    if let Some(to) = schema.get("$ref") {
        let name = to.as_str().and_then(|t| t.strip_prefix("#/types/")).ok_or_else(|| format!("{at}: $ref {to} isn't #/types/<name>"))?;
        let named = types.get(name).ok_or_else(|| format!("{at}: no type {name}"))?;
        check_at(named, value, types, at)?;
    }
    if let Some(want) = schema.get("type") {
        let kinds: Vec<&str> = match want {
            Value::String(k) => vec![k.as_str()],
            Value::Array(ks) => ks.iter().filter_map(Value::as_str).collect(),
            _ => return Err(format!("{at}: type {want} isn't a name or a list of names")),
        };
        if !kinds.iter().any(|k| is_kind(value, k)) {
            return Err(format!("{at}: {} isn't {}", short(value), kinds.join(" or ")));
        }
    }
    if let Some(Value::Array(allowed)) = schema.get("enum") {
        if !allowed.contains(value) {
            return Err(format!("{at}: {} isn't one of {}", short(value), Value::Array(allowed.clone())));
        }
    }
    if let Some(Value::Array(any)) = schema.get("anyOf") {
        let tries: Vec<String> = any.iter().filter_map(|s| check_at(s, value, types, at).err()).collect();
        if tries.len() == any.len() {
            return Err(format!("{at}: matches none of anyOf ({})", tries.join("; ")));
        }
    }
    if let Some(Value::Array(every)) = schema.get("allOf") {
        for s in every {
            check_at(s, value, types, at)?;
        }
    }
    if let Value::Object(o) = value {
        let props = schema.get("properties").and_then(Value::as_object);
        for k in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !o.contains_key(k) {
                return Err(format!("{at}: {k} is missing"));
            }
        }
        for (k, v) in o {
            let here = format!("{at}.{k}");
            match (props.and_then(|p| p.get(k)), schema.get("additionalProperties")) {
                (Some(s), _) => check_at(s, v, types, &here)?,
                (None, Some(Value::Bool(false))) => return Err(format!("{here} isn't a property the schema names")),
                (None, Some(s @ Value::Object(_))) => check_at(s, v, types, &here)?,
                (None, _) => {}
            }
        }
    }
    if let (Value::Array(items), Some(each)) = (value, schema.get("items")) {
        for (i, v) in items.iter().enumerate() {
            check_at(each, v, types, &format!("{at}[{i}]"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
fn is_kind(v: &Value, kind: &str) -> bool {
    match kind {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => false,
    }
}

#[cfg(test)]
fn short(v: &Value) -> String {
    let s = v.to_string();
    match s.char_indices().nth(80) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s,
    }
}

/// Every `$ref` in `schema`, by the type's name.
#[cfg(test)]
pub fn refs(schema: &Value, out: &mut std::collections::BTreeSet<String>) {
    match schema {
        Value::Object(o) => {
            if let Some(name) = o.get("$ref").and_then(Value::as_str).and_then(|t| t.strip_prefix("#/types/")) {
                out.insert(name.to_string());
            }
            o.values().for_each(|v| refs(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| refs(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types_with(name: &str, schema: Value) -> Map<String, Value> {
        let mut t = Map::new();
        t.insert(name.into(), schema);
        t
    }

    #[test]
    fn a_value_is_checked_against_its_type() {
        let t = Map::new();
        assert!(check(&json!({ "type": "string" }), &json!("x"), &t).is_ok());
        assert!(check(&json!({ "type": "string" }), &json!(1), &t).is_err());
        assert!(check(&json!({ "type": "integer" }), &json!(3), &t).is_ok());
        assert!(check(&json!({ "type": "integer" }), &json!(3.5), &t).is_err());
        assert!(check(&json!({ "type": "number" }), &json!(3.5), &t).is_ok());
        assert!(check(&json!({ "type": "boolean" }), &json!(null), &t).is_err());
        assert!(check(&json!({}), &json!({ "anything": [1, "two"] }), &t).is_ok(), "an empty schema takes any value");
    }

    #[test]
    fn a_list_of_types_takes_any_of_them() {
        let t = Map::new();
        let s = json!({ "type": ["string", "null"] });
        assert!(check(&s, &json!(null), &t).is_ok());
        assert!(check(&s, &json!("x"), &t).is_ok());
        assert!(check(&s, &json!(false), &t).is_err());
    }

    #[test]
    fn an_object_has_what_it_requires_and_nothing_it_doesnt_name() {
        let t = Map::new();
        let s = obj(json!({ "a": { "type": "integer" }, "b": { "type": "string" } }), &["a"]);
        assert!(check(&s, &json!({ "a": 1 }), &t).is_ok());
        assert!(check(&s, &json!({ "a": 1, "b": "x" }), &t).is_ok());
        let missing = check(&s, &json!({ "b": "x" }), &t).unwrap_err();
        assert!(missing.contains("a is missing"), "{missing}");
        let extra = check(&s, &json!({ "a": 1, "c": 2 }), &t).unwrap_err();
        assert!(extra.contains("$.c"), "{extra}");
        let wrong = check(&s, &json!({ "a": "1" }), &t).unwrap_err();
        assert!(wrong.starts_with("$.a"), "{wrong}");
        // Open, and with a schema for what it doesn't name.
        assert!(check(&open(json!({}), &[]), &json!({ "c": 2 }), &t).is_ok());
        let map = json!({ "type": "object", "additionalProperties": { "type": "string" } });
        assert!(check(&map, &json!({ "q": "x" }), &t).is_ok());
        assert!(check(&map, &json!({ "q": 1 }), &t).is_err());
    }

    #[test]
    fn each_item_of_a_list_is_checked() {
        let t = Map::new();
        let s = list(json!({ "type": "integer" }));
        assert!(check(&s, &json!([1, 2]), &t).is_ok());
        let e = check(&s, &json!([1, "2"]), &t).unwrap_err();
        assert!(e.starts_with("$[1]"), "{e}");
    }

    #[test]
    fn an_enum_takes_only_its_values() {
        let t = Map::new();
        assert!(check(&one_of(&["a", "b"]), &json!("a"), &t).is_ok());
        assert!(check(&one_of(&["a", "b"]), &json!("c"), &t).is_err());
        let nullable = json!({ "type": ["string", "null"], "enum": ["a", null] });
        assert!(check(&nullable, &json!(null), &t).is_ok());
        assert!(check(&nullable, &json!("later"), &t).is_err());
    }

    #[test]
    fn any_of_takes_one_branch_and_all_of_needs_every_one() {
        let t = Map::new();
        let either = json!({ "anyOf": [{ "type": "string" }, { "type": "integer" }] });
        assert!(check(&either, &json!(1), &t).is_ok());
        assert!(check(&either, &json!(true), &t).is_err());
        let both = json!({ "allOf": [open(json!({ "a": { "type": "integer" } }), &["a"]), open(json!({ "b": { "type": "string" } }), &["b"])] });
        assert!(check(&both, &json!({ "a": 1, "b": "x" }), &t).is_ok());
        assert!(check(&both, &json!({ "a": 1 }), &t).is_err());
    }

    #[test]
    fn a_ref_reads_the_named_type() {
        let t = types_with("Thing", obj(json!({ "n": { "type": "integer" } }), &["n"]));
        assert!(check(&r("Thing"), &json!({ "n": 1 }), &t).is_ok());
        assert!(check(&list(r("Thing")), &json!([{ "n": "1" }]), &t).is_err());
        assert!(check(&or_null(r("Thing")), &json!(null), &t).is_ok());
        let e = check(&r("Other"), &json!({}), &t).unwrap_err();
        assert!(e.contains("no type Other"), "{e}");
    }

    /// A tagged union's variants tell its values apart by the tag, as serde writes them.
    #[test]
    fn a_tagged_union_is_told_apart_by_its_tag() {
        let t = types();
        assert!(check(&r("ShareBlocked"), &json!({ "kind": "locked" }), &t).is_ok());
        assert!(check(&r("ShareBlocked"), &json!({ "kind": "no_gas", "have": 0.1, "need": 1.0, "message": "m" }), &t).is_ok());
        assert!(check(&r("ShareBlocked"), &json!({ "kind": "no_gas" }), &t).is_err());
        let route = json!({ "id": "r", "site": "a.example", "what": "w", "share": null, "passed": 0, "days": 0, "why": "not_run_yet" });
        assert!(check(&r("ShareRoute"), &route, &t).is_ok());
        let blocked = json!({ "id": "r", "site": "a.example", "what": "w", "share": true, "passed": 3, "days": 1, "why": "blocked", "reason": { "kind": "network_off" } });
        assert!(check(&r("ShareRoute"), &blocked, &t).is_ok());
        assert!(check(&r("ShareRoute"), &json!({ "id": "r", "why": "listed" }), &t).is_err());
    }

    /// Every type names itself, and every type a schema refers to is one of them.
    #[test]
    fn every_ref_names_a_type() {
        let t = types();
        let names: Vec<&String> = t.keys().collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "sorted by name");
        let mut used = std::collections::BTreeSet::new();
        for (name, schema) in &t {
            assert_eq!(schema["title"], json!(name));
            refs(schema, &mut used);
        }
        refs(&settings(true), &mut used);
        let missing: Vec<&String> = used.iter().filter(|n| !t.contains_key(*n)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
}
