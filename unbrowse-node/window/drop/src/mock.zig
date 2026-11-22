//! Mocked routes and route results, shaped like the node's (`Route`, `CallResult`), so every state in the spec
//! can be reached without a node: `--demo`, `--mock` and the tests run on these. A live Drop reads the node's own
//! routes instead (`node.zig`); `Route` is the one shape both fill.
//!
//! Each result is a CallResult as JSON, with `fields.returned` as the spec's §6 model: `{path, kind, example}`.
//! (The node's own answers carry no kinds for what they return: Drop types those itself, `views.typeData`.)

pub const Input = struct {
    name: []const u8,
    kind: enum { text, file } = .text,
    options: []const []const u8 = &.{},
    default: ?[]const u8 = null,
    secret: bool = false,
    optional: bool = false,
};

/// What the mocked node answers a call with, `ms` after it starts.
pub const Outcome = enum {
    ok,
    /// `answered_empty` → S10.
    empty,
    /// `still_working` at `ms`, the result at `ms2` → S12, then S9.
    still_working,
    /// `needs_hands` / sign-in → S13.
    needs_owner,
    /// `call_failed`, `retry: as_is`: fails the first time, works on Try again → S15, then S9.
    failed_as_is,
    /// `call_failed`, `retry: check_first` → S15.
    failed_check_first,
    /// `call_failed`, `retry: never` → S15, no retry.
    failed_never,
    /// 402: the fee is now above the owner's per-call maximum → S15.
    over_max,
};

pub const Route = struct {
    id: []const u8,
    site: []const u8,
    what: []const u8,
    path: []const u8,
    inputs: []const Input = &.{},
    write: bool = false,
    /// A network route (from `GET /v1/routes?q=`): someone else's, maybe with a fee.
    network: bool = false,
    contributor: []const u8 = "",
    fee: f64 = 0,
    /// Calls in all, for "most called".
    calls: u32 = 0,
    /// Seconds since the owner last ran it; null if not in the last 7 days.
    ran_ago: ?u32 = null,
    outcome: Outcome = .ok,
    ms: u32 = 700,
    ms2: u32 = 0,
    result: []const u8 = empty_result,
    /// Goal mode only: the route was just learned (`how: learned`), so the header offers Keep.
    learned: bool = false,
    /// A network route's `unbrowse://` link (opens it in the node window).
    link: []const u8 = "",
};

/// The owner's per-call maximum (Settings): network rows above it are not offered.
pub const per_call_max: f64 = 0.05;
/// How long the mocked network search takes to answer (§4 target ≤ 1.5 s).
pub const network_ms: u32 = 900;
/// How long the mocked node takes to start from S15's Start button.
pub const node_start_ms: u32 = 1200;
/// How long the mocked node window takes to report a sign-in done after S13's hand-off.
pub const window_done_ms: u32 = 1500;
/// "Now" for the mocked dates (2026-11-23T09:00:00Z): relative dates are shown against it.
pub const now_unix: i64 = 1795424400;

const empty_result =
    \\{"ok":true,"ms":410,"data":[],"fields":{"returned":[]}}
;

const hn_result =
    \\{"ok":true,"ms":640,"data":{"items":[
    \\ {"title":"A tiny spotlight for your own APIs","url":"https://news.ycombinator.com/item?id=4100231","points":412,"comments":128},
    \\ {"title":"Zig 0.17 released","url":"https://ziglang.org/download/0.17.0/release-notes.html","points":388,"comments":201},
    \\ {"title":"How we cut our build to 9 seconds","url":"https://blog.example.dev/fast-builds","points":240,"comments":77},
    \\ {"title":"Show HN: A notch-sized music player","url":"https://github.com/someone/notchplay","points":198,"comments":54},
    \\ {"title":"The quiet return of the desktop app","url":"https://essays.example.org/desktop","points":151,"comments":96}
    \\]},"fields":{"returned":[
    \\ {"path":"items[].title","kind":"text","example":"Zig 0.17 released"},
    \\ {"path":"items[].url","kind":"link","example":"https://ziglang.org"},
    \\ {"path":"items[].points","kind":"number","example":"388"},
    \\ {"path":"items[].comments","kind":"number","example":"201"}
    \\]}}
;

const flight_result =
    \\{"ok":true,"ms":1180,"data":{"cheapest":{"price":"S$412.00","airline":"ANA","stops":"direct"}},"fields":{"returned":[
    \\ {"path":"cheapest.price","kind":"money","example":"S$412.00"},
    \\ {"path":"cheapest.airline","kind":"text","example":"ANA"},
    \\ {"path":"cheapest.stops","kind":"text","example":"direct"}
    \\]}}
;

const crates_result =
    \\{"ok":true,"ms":420,"data":{"crates":[
    \\ {"name":"serde","downloads":512340221,"max_version":"1.0.228"},
    \\ {"name":"serde_json","downloads":401220013,"max_version":"1.0.145"},
    \\ {"name":"serde_with","downloads":88120554,"max_version":"3.15.1"},
    \\ {"name":"serde_yaml","downloads":71004112,"max_version":"0.9.34"}
    \\]},"fields":{"returned":[
    \\ {"path":"crates[].name","kind":"text","example":"serde"},
    \\ {"path":"crates[].downloads","kind":"number","example":"512340221"},
    \\ {"path":"crates[].max_version","kind":"text","example":"1.0.228"}
    \\]}}
;

const comment_result =
    \\{"ok":true,"ms":880,"data":{"id":"IC_kwDOBn1","url":"https://github.com/unbrowse-ai/unbrowse-core/issues/281#issuecomment-1","created":"2026-11-23T08:59:40Z"},"fields":{"returned":[
    \\ {"path":"id","kind":"text","example":"IC_kwDOBn1"},
    \\ {"path":"url","kind":"link","example":"https://github.com/..."},
    \\ {"path":"created","kind":"date","example":"2026-11-23T08:59:40Z"}
    \\]}}
;

const orders_result =
    \\{"ok":true,"ms":14000,"data":{"orders":[
    \\ {"order":"#10442","total":"S$88.20","placed":"2026-10-30T10:12:00Z","status":"delivered"},
    \\ {"order":"#10431","total":"S$142.00","placed":"2026-10-21T16:40:00Z","status":"delivered"},
    \\ {"order":"#10419","total":"S$19.90","placed":"2026-10-09T08:05:00Z","status":"refunded"}
    \\]},"fields":{"returned":[
    \\ {"path":"orders[].order","kind":"text","example":"#10442"},
    \\ {"path":"orders[].total","kind":"money","example":"S$88.20"},
    \\ {"path":"orders[].placed","kind":"date","example":"2026-10-30"},
    \\ {"path":"orders[].status","kind":"text","example":"delivered"}
    \\]}}
;

const meetups_result =
    \\{"ok":true,"ms":930,"data":{"events":[
    \\ {"name":"Zig SG: comptime night","when":"2026-11-25T11:00:00Z","venue":"Block71, Ayer Rajah Crescent"},
    \\ {"name":"Rust & coffee","when":"2026-11-23T01:30:00Z","venue":"Tanjong Pagar"},
    \\ {"name":"Agents builders meetup","when":"2026-11-27T10:30:00Z","venue":"Lavender"}
    \\]},"fields":{"returned":[
    \\ {"path":"events[].name","kind":"text","example":"Rust & coffee"},
    \\ {"path":"events[].when","kind":"date","example":"2026-11-23"},
    \\ {"path":"events[].venue","kind":"text","example":"Lavender"}
    \\]}}
;

const cafes_result =
    \\{"ok":true,"ms":760,"data":{"places":[
    \\ {"name":"Nylon Coffee","address":"4 Everton Park, #01-40, Singapore 080004","rating":4.6},
    \\ {"name":"Apartment Coffee","address":"161 Lavender St, #01-12, Singapore 338750","rating":4.5}
    \\]},"fields":{"returned":[
    \\ {"path":"places[].name","kind":"text","example":"Nylon Coffee"},
    \\ {"path":"places[].address","kind":"address","example":"4 Everton Park"},
    \\ {"path":"places[].rating","kind":"number","example":"4.6"},
    \\ {"path":"places[].open","kind":"true/false","example":"true"},
    \\ {"path":"places[].tags","kind":"list","example":"wifi"},
    \\ {"path":"places[].note","kind":"text","example":""},
    \\ {"path":"places[].phone","kind":"text","example":""}
    \\]}}
;

const readme_result =
    \\{"ok":true,"ms":540,"data":{"repo":"justrach/nanoui","stars":2310,"license":"MIT","readme":"nanoui is a small toolkit for native desktop apps in Zig. Views are plain functions of state, laid out like flexbox and drawn by Metal, OpenGL or the CPU. Windows, menus, trays and dialogs are native on macOS, Linux and Windows. It ships a tester that drives views offscreen, so every screen can be checked without opening a window."},"fields":{"returned":[
    \\ {"path":"repo","kind":"text","example":"justrach/nanoui"},
    \\ {"path":"stars","kind":"number","example":"2310"},
    \\ {"path":"license","kind":"text","example":"MIT"},
    \\ {"path":"readme","kind":"long text","example":"nanoui is ..."}
    \\]}}
;

const open_result =
    \\{"ok":true,"ms":380,"data":{"open_now":true},"fields":{"returned":[
    \\ {"path":"open_now","kind":"true/false","example":"true"}
    \\]}}
;

const flight_months_result =
    \\{"ok":true,"ms":1300,"data":{"months":[
    \\ {"month":"Dec","low":"S$520.00","high":"S$910.00"},
    \\ {"month":"Jan","low":"S$398.00","high":"S$760.00"},
    \\ {"month":"Feb","low":"S$412.00","high":"S$700.00"}
    \\]},"fields":{"returned":[
    \\ {"path":"months[].month","kind":"text","example":"Jan"},
    \\ {"path":"months[].low","kind":"money","example":"S$398.00"},
    \\ {"path":"months[].high","kind":"money","example":"S$760.00"}
    \\]}}
;

const lobsters_result =
    \\{"ok":true,"ms":2400,"data":{"stories":[
    \\ {"title":"Notches, panels and the end of the dock","url":"https://lobste.rs/s/n0tch","score":61},
    \\ {"title":"Deterministic UI from typed results","url":"https://lobste.rs/s/typed","score":44}
    \\]},"fields":{"returned":[
    \\ {"path":"stories[].title","kind":"text","example":"Notches"},
    \\ {"path":"stories[].url","kind":"link","example":"https://lobste.rs/s/n0tch"},
    \\ {"path":"stories[].score","kind":"number","example":"61"}
    \\]}}
;

pub const own = [_]Route{
    .{ .id = "r-hn", .site = "news.ycombinator.com", .what = "top stories on Hacker News", .path = "/news", .calls = 41, .ran_ago = 120, .ms = 640, .result = hn_result },
    .{ .id = "r-flight", .site = "www.google.com", .what = "cheapest flight between two cities", .path = "/travel/flights?q={from}+{to}", .calls = 9, .ran_ago = 3600 * 5, .ms = 1180, .result = flight_result, .inputs = &.{
        .{ .name = "from", .default = "SIN" },
        .{ .name = "to" },
        .{ .name = "cabin", .options = &.{ "economy", "premium", "business" }, .default = "economy" },
        .{ .name = "date", .optional = true },
    } },
    .{ .id = "r-crates", .site = "crates.io", .what = "search Rust crates", .path = "/api/v1/crates?q={q}", .calls = 23, .ran_ago = 86400, .ms = 420, .result = crates_result, .inputs = &.{.{ .name = "q", .default = "serde" }} },
    .{ .id = "r-comment", .site = "github.com", .what = "comment on a GitHub issue", .path = "/repos/{repo}/issues/{issue}/comments", .write = true, .calls = 6, .ran_ago = 86400 * 2, .ms = 880, .result = comment_result, .inputs = &.{
        .{ .name = "repo", .default = "unbrowse-ai/unbrowse-core" },
        .{ .name = "issue" },
        .{ .name = "body" },
        .{ .name = "attachment", .kind = .file, .optional = true },
    } },
    .{ .id = "r-meetups", .site = "www.meetup.com", .what = "upcoming meetups near me", .path = "/find/?location=sg", .calls = 4, .ran_ago = 86400 * 3, .ms = 930, .result = meetups_result },
    .{ .id = "r-orders", .site = "shop.example.com", .what = "export last month's orders", .path = "/account/orders/export", .calls = 3, .ran_ago = 86400 * 6, .outcome = .still_working, .ms = 6000, .ms2 = 14000, .result = orders_result },
    .{ .id = "r-rain", .site = "www.weather.gov.sg", .what = "rain forecast for a town", .path = "/forecast?town={town}", .calls = 12, .ms = 610, .outcome = .empty, .inputs = &.{.{ .name = "town", .default = "Pulau Ubin" }} },
    .{ .id = "r-bank", .site = "ibanking.example.com", .what = "card balance and last charges", .path = "/cards/summary", .calls = 8, .ms = 900, .outcome = .needs_owner, .result = flight_result },
    .{ .id = "r-parcel", .site = "www.singpost.com", .what = "where my parcel is", .path = "/track?n={number}", .calls = 5, .ms = 700, .outcome = .failed_as_is, .result = open_result, .inputs = &.{.{ .name = "number", .default = "SG40221183" }} },
    .{ .id = "r-toot", .site = "mastodon.social", .what = "post a status", .path = "/api/v1/statuses", .write = true, .calls = 2, .ms = 1500, .outcome = .failed_check_first, .inputs = &.{
        .{ .name = "status" },
        .{ .name = "visibility", .options = &.{ "public", "unlisted", "private" }, .default = "unlisted" },
    } },
    .{ .id = "r-draft", .site = "app.example-mail.com", .what = "delete a draft", .path = "/drafts/{id}", .write = true, .calls = 1, .ms = 500, .outcome = .failed_never, .inputs = &.{.{ .name = "id", .default = "d_88" }} },
    .{ .id = "r-cafes", .site = "www.google.com", .what = "cafes near a place", .path = "/maps/search/cafes+near+{place}", .calls = 7, .ms = 760, .result = cafes_result, .inputs = &.{.{ .name = "place", .default = "Tanjong Pagar" }} },
    .{ .id = "r-readme", .site = "github.com", .what = "a repo's readme and stars", .path = "/{repo}", .calls = 10, .ms = 540, .result = readme_result, .inputs = &.{.{ .name = "repo", .default = "justrach/nanoui" }} },
    .{ .id = "r-open", .site = "www.bakery.example.sg", .what = "is the bakery open now", .path = "/hours", .calls = 15, .ms = 380, .result = open_result },
    .{ .id = "r-login", .site = "portal.example.gov.sg", .what = "renew a parking season", .path = "/season/renew", .write = true, .calls = 1, .ms = 600, .outcome = .needs_owner, .inputs = &.{
        .{ .name = "plate", .default = "SKA1234B" },
        .{ .name = "password", .secret = true, .optional = true },
    } },
};

/// What `GET /v1/routes?q=` answers, matched on the same words as the owner's.
pub const network = [_]Route{
    .{ .id = "n-months", .site = "www.kayak.com", .what = "flight prices by month", .path = "/explore/{from}-{to}", .network = true, .contributor = "mina", .fee = 0.02, .ms = 1300, .result = flight_months_result, .inputs = &.{
        .{ .name = "from", .default = "SIN" },
        .{ .name = "to", .default = "HND" },
    } },
    .{ .id = "n-seats", .site = "www.seatguru.com", .what = "flight seat map", .path = "/seatmap/{flight}", .network = true, .contributor = "lee", .fee = 0.40 },
    .{ .id = "n-hn-comments", .site = "news.ycombinator.com", .what = "top stories with comment counts", .path = "/best", .network = true, .contributor = "ravi", .fee = 0, .ms = 700, .result = hn_result },
    .{ .id = "n-quote", .site = "finance.yahoo.com", .what = "price of a stock", .path = "/quote/{symbol}", .network = true, .contributor = "ola", .fee = 0.03, .outcome = .over_max, .ms = 500, .inputs = &.{.{ .name = "symbol", .default = "AAPL" }} },
};

/// Goal mode ("Ask the node"): the node learns a route for the goal and runs it.
pub const goal = Route{ .id = "g-learned", .site = "lobste.rs", .what = "search posts", .path = "/search?q={q}", .ms = 2400, .result = lobsters_result, .learned = true };

/// A goal that more than one site answers: `do` answers 409 with the sites.
pub const several_sites = [_][]const u8{ "news.ycombinator.com", "lobste.rs", "www.reddit.com" };
