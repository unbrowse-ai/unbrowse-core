//! A live Drop against the node's own answers (step 5, UNB-282): node.zig's requests and readings, the no-rule
//! fallback, and the machine driven through `routes`, `searched` and `answered` the way the host sends them. The
//! answers here are shaped like the node's: KeptRoute lists, `GET /v1/routes` rows, CallResults, goal answers, 402/409.
const std = @import("std");
const machine = @import("machine.zig");
const views = @import("views.zig");
const node = @import("node.zig");
const mock = @import("mock.zig");
const Drop = machine.Drop;
const expect = std.testing.expect;
const eq = std.testing.expectEqual;
const eqs = std.testing.expectEqualStrings;
const json = std.json;

fn rep(comptime s: []const u8, comptime n: usize) []const u8 {
    comptime var out: []const u8 = "";
    inline for (0..n) |_| out = out ++ s;
    return out;
}

const entry = rep("ab", 32);

/// The owner's routes as owner command `routes` answers: one with nothing to fill, one with a default and a secret
/// (the secret is filled by the node from its vault, so Drop never shows it).
const own_routes =
    \\[{"id":"r-status","site":"www.githubstatus.com","what":"GitHub status incidents","path":"/api/v2/incidents.json",
    \\  "write":false,"inputs":[],"stats":{"calls":12,"last_at":1700000000}},
    \\ {"id":"r-crates","site":"crates.io","what":"Search crates","path":"/api/v1/crates","write":false,
    \\  "inputs":[{"name":"q","default":"tokio"},{"name":"api_key","secret":true},
    \\            {"name":"sort","options":["downloads",{"value":"recent"}],"default":"downloads"}],
    \\  "stats":{"calls":3}}]
;

/// `GET /v1/routes?query=` rows: the owner's own (not remote), one over the owner's maximum, one the site took down,
/// one whose id isn't an entry, and one good network row with a secret input and the lister's link and name.
const network_rows =
    \\{"routes":[
    \\ {"id":"r-crates","remote":false,"listed_as":{"site":"crates.io","what":"Search crates"}},
    \\ {"id":"
++ rep("cd", 32) ++
    \\","remote":true,"over_max":true,"fee":5,"listed_as":{"site":"x.com","what":"Dear"}},
    \\ {"id":"
++ rep("ef", 32) ++
    \\","remote":true,"site_policy":"taken down","listed_as":{"site":"y.com","what":"Gone"}},
    \\ {"id":"../owner/call_route","remote":true,"listed_as":{"site":"z.com","what":"Bad id"}},
    \\ {"id":"
++ entry ++
    \\","remote":true,"fee":0,"contributor":"lister-node-7","link":"unbrowse://lister.example/route/1",
    \\  "listed_as":{"site":"lib.rs","what":"Search lib.rs crates"},
    \\  "inputs":[{"name":"q"},{"name":"session","secret":true}]}
    \\]}
;

fn run(d: *Drop, from: f64, to: f64) f64 {
    var t = from;
    while (t < to) : (t += 1000.0 / 60.0) d.tick(t);
    d.tick(to);
    return to;
}

fn reply(status: u16, body: []const u8) machine.Reply {
    return .{ .status = status, .body = body };
}

/// The number on the last `search` or `call` effect since the last look, or null.
fn lastSeq(d: *Drop, comptime tag: std.meta.Tag(machine.Effect)) ?u32 {
    var buf: [16]machine.Effect = undefined;
    var got: ?u32 = null;
    for (d.takeEffects(&buf)) |e| if (e == tag) {
        got = @field(e, @tagName(tag));
    };
    return got;
}

fn has(d: *Drop, comptime tag: std.meta.Tag(machine.Effect)) bool {
    var buf: [16]machine.Effect = undefined;
    for (d.takeEffects(&buf)) |e| if (e == tag) return true;
    return false;
}

/// The request the host would send for the call Drop is making now.
fn planned(d: *const Drop, a: std.mem.Allocator) !node.Request {
    var vals: [8][]const u8 = undefined;
    return node.plan(a, d.ask(&vals));
}

/// A live Drop opened at 0 with the node's routes in, typed `words`, and the network's rows in: at S3.
fn typedLive(d: *Drop, words: []const u8) !f64 {
    d.event(.hotkey, 0);
    try expect(has(d, .load_routes));
    d.event(.{ .routes = reply(200, own_routes) }, 20);
    var t = run(d, 0, 300);
    d.event(.{ .chars = words }, t);
    t = run(d, t, t + 300);
    try eq(machine.State.s4_searching, d.state);
    const s = lastSeq(d, .search) orelse return error.NoSearch;
    d.event(.{ .searched = .{ .seq = s, .reply = reply(200, network_rows) } }, t + 10);
    try eq(machine.State.s3_typing, d.state);
    return t + 20;
}

// ---- node.zig: what Drop asks ----

test "an owner's own route runs through owner call_route on this node, with its id and the inputs left filled" {
    const a = std.testing.allocator;
    var ar: std.heap.ArenaAllocator = .init(a);
    defer ar.deinit();
    const rs = try node.routes(ar.allocator(), own_routes, 1700000000 + 7200);
    const req = try node.plan(ar.allocator(), .{ .route = &rs[1], .values = &.{ "serde", "downloads" } });
    try eq(node.Door.owner, req.door);
    try eq(std.http.Method.POST, req.method);
    try eqs("/owner/call_route", req.path);
    try eqs("{\"id\":\"r-crates\",\"inputs\":{\"q\":\"serde\",\"sort\":\"downloads\"}}", req.body.?);
}

test "a route another node listed calls this node's agent door by its entry, with only the typed inputs: never a secret, the lister's link or name (UNB-279)" {
    const a = std.testing.allocator;
    var ar: std.heap.ArenaAllocator = .init(a);
    defer ar.deinit();
    const rs = try node.network(ar.allocator(), network_rows);
    try eq(@as(usize, 1), rs.len);
    const r = rs[0];
    try expect(r.network);
    try eqs("lib.rs", r.site);
    // The secret input isn't one Drop shows or sends: the node fills it from its own owner's vault.
    try eq(@as(usize, 1), r.inputs.len);
    try eqs("q", r.inputs[0].name);
    const req = try node.plan(ar.allocator(), .{ .route = &r, .values = &.{"zig"} });
    try eq(node.Door.agent, req.door);
    try eqs("/v1/routes/" ++ entry ++ "/call", req.path);
    try eqs("{\"inputs\":{\"q\":\"zig\"}}", req.body.?);
    for ([_][]const u8{ "lister", "unbrowse://", "session", "contributor" }) |bad| try expect(std.mem.indexOf(u8, req.body.?, bad) == null);
    // A secret on a route made by hand is still not sent, even with a value.
    const hand: mock.Route = .{ .id = entry, .site = "lib.rs", .what = "x", .path = "", .network = true, .inputs = &.{ .{ .name = "q" }, .{ .name = "password", .secret = true } } };
    const req2 = try node.plan(ar.allocator(), .{ .route = &hand, .values = &.{ "zig", "hunter2" } });
    try eqs("{\"inputs\":{\"q\":\"zig\"}}", req2.body.?);
}

test "a network id that isn't 64 hex never reaches a call's path" {
    try expect(node.isEntry(entry));
    try expect(!node.isEntry("../owner/call_route"));
    try expect(!node.isEntry(comptime rep("ab", 31) ++ "zz"));
    try expect(!node.isEntry(comptime rep("ab", 33)));
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const bad: mock.Route = .{ .id = "../owner/call_route", .site = "", .what = "", .path = "", .network = true };
    try std.testing.expectError(error.NotAnEntry, node.plan(ar.allocator(), .{ .route = &bad }));
}

test "network rows are the remote ones only, none over the owner's maximum and none a site took down" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const rs = try node.network(ar.allocator(), network_rows);
    try eq(@as(usize, 1), rs.len);
    try eqs(entry, rs[0].id);
    try eqs("lister-node-7", rs[0].contributor);
    try eq(@as(usize, 0), (try node.network(ar.allocator(), "{}")).len);
    try std.testing.expectError(error.NotJson, node.network(ar.allocator(), "<html>"));
}

test "the owner's routes: no secret input shown, options and defaults kept, ran-ago from the last run" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const rs = try node.routes(ar.allocator(), own_routes, 1700000000 + 7200);
    try eq(@as(usize, 2), rs.len);
    try eqs("GitHub status incidents", rs[0].what);
    try eq(@as(u32, 12), rs[0].calls);
    try eq(@as(?u32, 7200), rs[0].ran_ago);
    try eq(@as(?u32, null), rs[1].ran_ago);
    try eq(@as(usize, 2), rs[1].inputs.len);
    for (rs[1].inputs) |in| try expect(!std.mem.eql(u8, in.name, "api_key"));
    try eqs("tokio", rs[1].inputs[0].default.?);
    try eq(@as(usize, 2), rs[1].inputs[1].options.len);
    try eqs("recent", rs[1].inputs[1].options[1]);
    try std.testing.expectError(error.NotRoutes, node.routes(ar.allocator(), "{}", 0));
}

test "a search asks the agent door with the words encoded" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const req = try node.search(ar.allocator(), "hn top & new");
    try eq(node.Door.agent, req.door);
    try eq(std.http.Method.GET, req.method);
    try eqs("/v1/routes?query=hn%20top%20%26%20new", req.path);
}

test "goal mode asks /v1/do with the words and the page; a goal still being worked on is collected by its ask" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const r: mock.Route = .{ .id = "", .site = "", .what = "Ask the node", .path = "" };
    const g = try node.plan(ar.allocator(), .{ .route = &r, .goal = "top stories", .url = "https://lobste.rs/" });
    try eq(node.Door.agent, g.door);
    try eqs("/v1/do", g.path);
    try eqs("{\"goal\":\"top stories\",\"url\":\"https://lobste.rs/\"}", g.body.?);
    const c = try node.plan(ar.allocator(), .{ .route = &r, .goal = "top stories", .ask = "ask-9" });
    try eqs("/v1/do", c.path);
    try eqs("{\"ask\":\"ask-9\",\"wait_ms\":20000}", c.body.?);
}

// ---- node.zig: what the node's answers mean ----

test "the node's answers: down, over the maximum, several sites, retry as said, still working, learned, empty" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const a = ar.allocator();
    const K = node.Kind;
    try eq(K.node_down, node.verdict(a, 0, "", false).kind);
    try eq(K.over_max, node.verdict(a, 402, "{\"error\":\"fee above your per-call maximum\"}", false).kind);
    const v409 = node.verdict(a, 409, "{\"error\":\"routes on news.ycombinator.com, lobste.rs and www.reddit.com do that: give url, or name the site\"}", false);
    try eq(K.several_sites, v409.kind);
    try eq(@as(usize, 3), v409.sites.len);
    try eqs("news.ycombinator.com", v409.sites[0]);
    try eqs("lobste.rs", v409.sites[1]);
    try eqs("www.reddit.com", v409.sites[2]);
    try eq(K.never, node.verdict(a, 409, "{\"error\":\"conflict\"}", false).kind);
    try eq(K.as_is, node.verdict(a, 500, "{\"error\":\"timed out\",\"retry\":\"as_is\"}", true).kind);
    try eq(K.check_first, node.verdict(a, 500, "{\"error\":\"x\",\"retry\":\"check_first\"}", false).kind);
    try eq(K.check_first, node.verdict(a, 502, "{\"error\":\"x\",\"possible_commit\":true}", false).kind);
    try eq(K.never, node.verdict(a, 500, "{\"error\":\"x\"}", true).kind);
    try eq(K.as_is, node.verdict(a, 500, "{\"error\":\"x\"}", false).kind);
    try eq(K.needs_owner, node.verdict(a, 403, "{\"outcome\":\"needs_person\",\"error\":\"sign in\"}", false).kind);
    try eq(K.never, node.verdict(a, 500, "<html>oops</html>", false).kind);
    const w = node.verdict(a, 200, "{\"how\":\"working\",\"ask\":\"ask-1\"}", false);
    try eq(K.still_working, w.kind);
    try eqs("ask-1", w.ask);
    const l = node.verdict(a, 200, "{\"how\":\"learned\",\"route\":{\"id\":\"r9\",\"site\":\"lobste.rs\",\"what\":\"Top stories\"},\"result\":{\"ok\":true,\"data\":[{\"title\":\"a\"}]}}", false);
    try eq(K.ok, l.kind);
    try expect(l.learned);
    try eqs("lobste.rs", l.route.?.get("site").?.string);
    try eq(K.empty, node.verdict(a, 200, "{\"ok\":true,\"data\":[]}", false).kind);
    try eq(K.empty, node.verdict(a, 200, "{\"ok\":true,\"outcome\":\"answered_empty\",\"data\":{}}", false).kind);
    const f = node.verdict(a, 200, "{\"ok\":false,\"error\":\"the site said 503\",\"retry\":\"as_is\"}", false);
    try eq(K.as_is, f.kind);
    try eqs("the site said 503", f.text);
}

// ---- views.zig: results the node sent without kinds ----

fn parsed(a: std.mem.Allocator, s: []const u8) !json.Value {
    return json.parseFromSliceLeaky(json.Value, a, s, .{});
}

test "a result no view fits (a list of numbers) shows as plain text, one value a line" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    const data = try parsed(ar.allocator(), "[46012345,46012346,46012347]");
    var fb: [views.max_fields]views.Field = undefined;
    var nb: [1024]u8 = undefined;
    const fl = views.typeData(data, &fb, &nb);
    try eq(@as(usize, 0), fl.len);
    const p = views.pick(data, fl);
    try eq(views.View.plain, p.view);
    var out: [256]u8 = undefined;
    var w: std.Io.Writer = .fixed(&out);
    views.plainText(data, 0, &w);
    try eqs("46012345\n46012346\n46012347\n", w.buffered());
    try eq(@as(usize, 3), views.plainCount(data));
}

test "records the node sent without kinds are typed from their values and picked by the rule" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    var fb: [views.max_fields]views.Field = undefined;
    var nb: [1024]u8 = undefined;
    // crates.io-like: a name, a count, a link → link list (§6: a link and a text).
    const crates = try parsed(ar.allocator(), "{\"crates\":[{\"name\":\"tokio\",\"downloads\":5,\"repository\":\"https://github.com/tokio-rs/tokio\",\"empty\":null}," ++
        "{\"name\":\"serde\",\"downloads\":7,\"repository\":\"https://github.com/serde-rs/serde\",\"empty\":null}],\"meta\":{\"total\":2}}");
    const fl = views.typeData(crates, &fb, &nb);
    try eq(@as(usize, 3), fl.len);
    try eqs("crates[].name", fl[0].path);
    try eq(views.Kind.text, fl[0].kind);
    try eq(views.Kind.number, fl[1].kind);
    try eq(views.Kind.link, fl[2].kind);
    try eq(views.View.link_list, views.pick(crates, fl).view);
    // Dated records with one more field → timeline.
    const inc = try parsed(ar.allocator(), "[{\"name\":\"Degraded Actions\",\"created_at\":\"2026-11-20T10:00:00Z\"}]");
    const fl2 = views.typeData(inc, &fb, &nb);
    try eq(views.View.timeline, views.pick(inc, fl2).view);
}

// ---- the machine, live: driven by the node's answers ----

test "live: no rows before the node's routes come, then S2 lists the owner's routes from the node" {
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    d.event(.hotkey, 0);
    try expect(has(&d, .load_routes));
    try eq(@as(usize, 0), d.rowCount());
    try expect(!d.routes_known);
    d.now_unix = 1700000000 + 60;
    d.event(.{ .routes = reply(200, own_routes) }, 20);
    try expect(d.routes_known);
    try eq(machine.State.s2_idle, d.state);
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    try eq(@as(usize, 2), rs.len);
    // Run in the last 7 days first.
    try eqs("r-status", rs[0].route.?.id);
}

test "live: a query runs the owner's route on Enter and shows its result in the rule's view" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    const t = try typedLive(&d, "github status");
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    try eqs("r-status", rs[0].route.?.id);
    d.event(.enter, t);
    try eq(machine.State.s8_running, d.state);
    const seq = lastSeq(&d, .call) orelse return error.NoCall;
    const req = try planned(&d, ar.allocator());
    try eq(node.Door.owner, req.door);
    try eqs("/owner/call_route", req.path);
    try eqs("{\"id\":\"r-status\",\"inputs\":{}}", req.body.?);
    // The owner's call_route types nothing it returns (`returned: ["*"]`): Drop types it.
    d.event(.{ .answered = .{ .seq = seq, .reply = reply(200,
        \\{"ok":true,"ms":180,"data":{"incidents":[{"name":"Degraded Actions","created_at":"2026-11-20T10:00:00Z"},
        \\ {"name":"Pages slow","created_at":"2026-11-19T08:00:00Z"}]},"fields":{"returned":["*"],"more":[]}}
    ) } }, t + 200);
    try eq(machine.State.s9_result, d.state);
    try eq(@as(u8, 9), d.code());
    try eq(views.View.timeline, d.view);
}

test "live: a route with no rule for its result shows plain text" {
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    const t = try typedLive(&d, "github status");
    d.event(.enter, t);
    const seq = lastSeq(&d, .call) orelse return error.NoCall;
    d.event(.{ .answered = .{ .seq = seq, .reply = reply(200, "{\"ok\":true,\"data\":[46012345,46012346],\"fields\":{\"returned\":[\"*\"]}}") } }, t + 100);
    try eq(machine.State.s9_result, d.state);
    try eq(views.View.plain, d.view);
}

test "live: a network row runs through this node's agent door, signed in as this node's owner (UNB-279)" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    const t = try typedLive(&d, "crates");
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    // Own "Search crates", the network's lib.rs row, Ask the node.
    try eq(@as(usize, 3), rs.len);
    try expect(rs[1].network);
    d.event(.down, t);
    d.event(.enter, t + 1);
    // Its one input has no default: S6 to fill it.
    try eq(machine.State.s6_inputs, d.state);
    d.event(.{ .chars = "zig" }, t + 2);
    d.event(.enter, t + 3);
    try eq(machine.State.s8_running, d.state);
    _ = lastSeq(&d, .call) orelse return error.NoCall;
    const req = try planned(&d, ar.allocator());
    try eq(node.Door.agent, req.door);
    try eqs("/v1/routes/" ++ entry ++ "/call", req.path);
    try eqs("{\"inputs\":{\"q\":\"zig\"}}", req.body.?);
}

test "live: nothing on the node's port at open is S15 'not running'; Start starts it and its routes bring S2" {
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    d.event(.hotkey, 0);
    try expect(has(&d, .load_routes));
    d.event(.{ .routes = reply(0, "") }, 30);
    try eq(machine.State.s15_error, d.state);
    try eq(machine.ErrKind.node_down, d.err);
    var buf: [24]machine.Row = undefined;
    try eq(machine.RowKind.start, d.rows(&buf)[0].kind);
    const t = run(&d, 0, 300);
    d.event(.enter, t);
    try expect(has(&d, .start_node));
    // A second Enter while it starts does nothing.
    d.event(.enter, t + 1);
    try expect(!has(&d, .start_node));
    d.event(.{ .routes = reply(200, own_routes) }, t + 900);
    try eq(machine.State.s2_idle, d.state);
    try eq(@as(usize, 2), d.rowCount());
}

test "live: a goal several sites answer lists the sites, and picking one asks again with its page" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    const t = try typedLive(&d, "top news");
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    try eq(machine.RowKind.ask, rs[rs.len - 1].kind);
    d.sel = rs.len - 1;
    d.event(.enter, t);
    const seq = lastSeq(&d, .call) orelse return error.NoCall;
    const g = try planned(&d, ar.allocator());
    try eqs("/v1/do", g.path);
    try eqs("{\"goal\":\"top news\"}", g.body.?);
    d.event(.{ .answered = .{ .seq = seq, .reply = reply(409, "{\"error\":\"routes on news.ycombinator.com, lobste.rs do that: give url\"}") } }, t + 50);
    try eq(machine.State.s15_error, d.state);
    try eq(machine.ErrKind.several_sites, d.err);
    const sr = d.rows(&buf);
    try eq(@as(usize, 2), sr.len);
    try eqs("lobste.rs", sr[1].site);
    d.sel = 1;
    d.event(.enter, t + 60);
    try eq(machine.State.s8_running, d.state);
    _ = lastSeq(&d, .call) orelse return error.NoCall;
    const g2 = try planned(&d, ar.allocator());
    try eqs("{\"goal\":\"top news\",\"url\":\"https://lobste.rs/\"}", g2.body.?);
}

test "live: a goal the node is still on shows S12 and is collected, then shows its result" {
    var ar: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer ar.deinit();
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    const t = try typedLive(&d, "top news");
    d.sel = d.rowCount() - 1;
    d.event(.enter, t);
    const s1 = lastSeq(&d, .call) orelse return error.NoCall;
    d.event(.{ .answered = .{ .seq = s1, .reply = reply(200, "{\"how\":\"working\",\"ask\":\"ask-42\"}") } }, t + 50);
    try eq(machine.State.s12_still_working, d.state);
    const s2 = lastSeq(&d, .call) orelse return error.NoCollect;
    try expect(s2 != s1);
    const c = try planned(&d, ar.allocator());
    try eqs("{\"ask\":\"ask-42\",\"wait_ms\":20000}", c.body.?);
    d.event(.{ .answered = .{ .seq = s2, .reply = reply(200,
        \\{"how":"learned","route":{"id":"r-new","site":"lobste.rs","what":"Top stories"},
        \\ "result":{"ok":true,"data":[{"title":"Zig 0.17","url":"https://ziglang.org/"}]}}
    ) } }, t + 900);
    try eq(machine.State.s9_result, d.state);
    try eq(views.View.link_list, d.view);
    try eqs("Top stories", d.route.?.what);
    try expect(d.route.?.learned);
}

test "live: an answer to an older call or search is dropped" {
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    d.event(.hotkey, 0);
    d.event(.{ .routes = reply(200, own_routes) }, 20);
    var t = run(&d, 0, 300);
    d.event(.{ .chars = "git" }, t);
    t = run(&d, t, t + 300);
    const s = lastSeq(&d, .search) orelse return error.NoSearch;
    // Stale search: still searching.
    d.event(.{ .searched = .{ .seq = s -% 1, .reply = reply(200, network_rows) } }, t);
    try eq(machine.State.s4_searching, d.state);
    d.event(.{ .searched = .{ .seq = s, .reply = reply(500, "{}") } }, t + 1);
    // A failed search leaves the owner's own rows.
    try eq(machine.State.s3_typing, d.state);
    d.event(.enter, t + 2);
    const c = lastSeq(&d, .call) orelse return error.NoCall;
    d.event(.{ .answered = .{ .seq = c -% 1, .reply = reply(200, "{\"ok\":true,\"data\":[1]}") } }, t + 3);
    try eq(machine.State.s8_running, d.state);
    d.event(.{ .answered = .{ .seq = c, .reply = reply(402, "{\"error\":\"over\"}") } }, t + 4);
    try eq(machine.State.s15_error, d.state);
    try eq(machine.ErrKind.over_max, d.err);
}

test "live: 'not running' answered before the drop-in shows content is the opening state, with no crossfade (spotlight.sh check 6, 2026-11-23)" {
    // The first open drew S2 and S15 at once for 120 ms, and its frame took 52-67 ms on a loaded box.
    var d = Drop.init(std.testing.allocator, .{ .live = true });
    defer d.deinit();
    d.event(.hotkey, 1000);
    d.event(.{ .routes = reply(0, "") }, 1002);
    try eq(machine.State.s15_error, d.state);
    try eq(@as(f32, 1), d.crossfade(1050));
    // After the content is up, a change still crossfades.
    var t = run(&d, 1002, 1400);
    d.event(.enter, t);
    t += 1;
    d.event(.{ .routes = reply(200, own_routes) }, t);
    try eq(machine.State.s2_idle, d.state);
    try expect(d.crossfade(t + 30) < 1);
}
