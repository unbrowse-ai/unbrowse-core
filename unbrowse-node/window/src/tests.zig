//! The window driven by ui.Tester against canned answers shaped like the
//! node's: no network, no window. With UNB_SNAP_DIR set, each test also
//! writes its frame there as a PNG.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const App = @import("app.zig").App;
const shell = @import("shell.zig");

test {
    _ = @import("types.zig");
    _ = @import("fmt.zig");
    _ = @import("api.zig");
    _ = @import("store.zig");
    _ = @import("live.zig");
}

const canned = .{
    .{ .node_info, "{\"name\":\"studio-mac\",\"version\":\"0.1.0\",\"api_port\":7788,\"dev\":true}" },
    .{ .settings, "{\"map_while_browsing\":true,\"hold_routes\":false,\"signed_in_calls\":false,\"paused\":false,\"api_port\":7788,\"storage_gb\":5,\"excluded\":[],\"auto_buy\":false,\"auto_buy_level\":0}" },
    .{ .chain_status, "{\"up\":true,\"error\":null,\"rpc\":\"http://127.0.0.1:8545\",\"deployment\":null}" },
    .{ .routes, "[{\"id\":\"r1\",\"site\":\"crates.io\",\"what\":\"search Rust crates\",\"method\":\"GET\",\"path\":\"/api/v1/crates?q={q}\",\"root\":\"crates.io\",\"inputs\":[{\"name\":\"q\",\"secret\":false,\"default\":null}],\"steps\":1,\"browser_assisted\":false,\"write\":false,\"provisional\":false,\"learned_at\":1,\"stats\":{\"calls\":7,\"passed\":7,\"last_ms\":420,\"last_at\":1,\"last_error\":null},\"listing\":null}," ++
        "{\"id\":\"r2\",\"site\":\"www.npmjs.com\",\"what\":\"search npm packages\",\"method\":\"GET\",\"path\":\"/search?q={q}\",\"root\":\"www.npmjs.com\",\"inputs\":[],\"steps\":1,\"browser_assisted\":false,\"write\":false,\"provisional\":false,\"learned_at\":1,\"stats\":{\"calls\":3,\"passed\":1,\"last_ms\":311,\"last_at\":1,\"last_error\":\"the target answered, but not in the recorded shape\"},\"listing\":null}]" },
    .{ .sites, "[{\"host\":\"crates.io\",\"walked\":1},{\"host\":\"unbrowse.ai\",\"walked\":null}]" },
    .{ .wallet, "{\"address\":\"0xabcdef0123456789abcdef0123456789abcdef01\",\"earned\":{\"entries\":1.5,\"holding\":0.25,\"lines\":12,\"by_day\":[[20745,0.5],[20746,1.25]]}}" },
    .{ .approvals, "[]" },
};

fn load(a: *App) void {
    inline for (canned) |entry| a.store.put(entry[0], entry[1]);
}

fn snap(t: *ui.Tester, name: []const u8) void {
    const dir = std.c.getenv("UNB_SNAP_DIR") orelse return;
    var buf: [512]u8 = undefined;
    const path = std.fmt.bufPrint(&buf, "{s}/{s}.png", .{ std.mem.span(dir), name }) catch return;
    t.screenshot(path) catch {};
}

fn scratch() std.heap.ArenaAllocator {
    return .init(std.testing.allocator);
}

test "overview shows the node, its routes and what needs a look" {
    const a = try std.testing.allocator.create(App);
    defer std.testing.allocator.destroy(a);
    a.init(std.testing.allocator, null, null);
    defer a.deinit();
    load(a);
    var t: ui.Tester = undefined;
    try t.init(std.testing.allocator, .init(a, shell.view), .{ .width = 1180, .height = 780 });
    defer t.deinit();
    t.settle(1);
    try std.testing.expect(t.hasText("studio-mac"));
    try std.testing.expect(t.containsText("2 routes learned."));
    try std.testing.expect(t.hasText("search npm packages failed its last call"));
    try std.testing.expect(t.hasText("1.750"));
    try std.testing.expect(t.hasText("Online"));
    // Pause node saves the settings with paused set, keeping the rest.
    try t.clickText("Pause node");
    try std.testing.expect(std.mem.startsWith(u8, a.store.lastLog(), "save_settings {\"settings\":{"));
    try std.testing.expect(std.mem.indexOf(u8, a.store.lastLog(), "\"paused\":true") != null);
    try std.testing.expect(std.mem.indexOf(u8, a.store.lastLog(), "\"storage_gb\":5") != null);
    snap(&t, "test-overview");
}

test "the agent's eye follows a walk and the calls" {
    const a = try std.testing.allocator.create(App);
    defer std.testing.allocator.destroy(a);
    a.init(std.testing.allocator, null, null);
    defer a.deinit();
    load(a);
    var arena = scratch();
    defer arena.deinit();
    const s = arena.allocator();
    var t: ui.Tester = undefined;
    try t.init(std.testing.allocator, .init(a, shell.view), .{ .width = 1180, .height = 900 });
    defer t.deinit();
    a.event("eye", "{\"kind\":\"started\",\"walk\":\"w1\",\"url\":\"https://hn.algolia.com/?q=rust\",\"goal\":\"Search Hacker News stories\",\"agent\":\"Claude Code\"}", s);
    a.event("eye", "{\"kind\":\"seen\",\"walk\":\"w1\",\"n\":1,\"method\":\"GET\",\"host\":\"hn.algolia.com\",\"path\":\"/\",\"status\":200,\"bytes\":30000,\"sort\":\"page\"}", s);
    a.event("eye", "{\"kind\":\"seen\",\"walk\":\"w1\",\"n\":2,\"method\":\"POST\",\"host\":\"uj5wyc0l7x-dsn.algolia.net\",\"path\":\"/1/indexes/Item_dev/query\",\"status\":200,\"bytes\":48000,\"sort\":\"data\"}", s);
    a.event("eye", "{\"kind\":\"seen\",\"walk\":\"w1\",\"n\":3,\"method\":\"GET\",\"host\":\"px.ads\",\"path\":\"/ping\",\"status\":204,\"bytes\":0,\"sort\":\"noise\"}", s);
    t.settle(1);
    try std.testing.expect(t.hasText("Walking"));
    try std.testing.expect(t.hasText("Claude Code wants to search Hacker News stories"));
    try std.testing.expect(t.containsText("3 responses from hn.algolia.com: 1 with data"));
    a.event("eye", "{\"kind\":\"picked\",\"walk\":\"w1\",\"index\":1,\"method\":\"POST\",\"host\":\"uj5wyc0l7x-dsn.algolia.net\",\"path\":\"/1/indexes/Item_dev/query\",\"by\":\"the scorer\",\"reasons\":[\"its answer holds the query's words\",\"it is JSON\"]}", s);
    a.event("eye", "{\"kind\":\"saved\",\"walk\":\"w1\",\"route\":\"r9\",\"what\":\"search stories\",\"site\":\"hn.algolia.com\",\"steps\":1,\"inputs\":[\"q\"]}", s);
    a.event("call", "{\"phase\":\"start\",\"route\":\"r1\",\"site\":\"crates.io\",\"what\":\"search Rust crates\",\"agent\":\"Claude Code\",\"agent_index\":0,\"ok\":null,\"ms\":null,\"paid_unb\":null,\"at\":1}", s);
    t.settle(1);
    try std.testing.expect(t.hasText("Calling"));
    a.event("call", "{\"phase\":\"end\",\"route\":\"r1\",\"site\":\"crates.io\",\"what\":\"search Rust crates\",\"agent\":\"Claude Code\",\"agent_index\":0,\"ok\":true,\"ms\":412,\"paid_unb\":null,\"at\":2}", s);
    t.settle(1);
    try std.testing.expect(t.hasText("Kept a route"));
    try std.testing.expect(t.hasText("Kept, picked by the scorer"));
    try std.testing.expect(t.hasText("Its answer holds the query's words"));
    try std.testing.expect(t.hasText("Saved as a route: 1 step, takes q"));
    try std.testing.expect(t.hasText("412 ms"));
    snap(&t, "test-eye");
}

test "an approval comes up at once, and Approve decides it" {
    const a = try std.testing.allocator.create(App);
    defer std.testing.allocator.destroy(a);
    a.init(std.testing.allocator, null, null);
    defer a.deinit();
    load(a);
    a.now = 1000;
    var arena = scratch();
    defer arena.deinit();
    var t: ui.Tester = undefined;
    try t.init(std.testing.allocator, .init(a, shell.view), .{ .width = 1180, .height = 780 });
    defer t.deinit();
    t.settle(1);
    try std.testing.expect(!t.containsText("wants to pay"));
    // The event alone brings the sheet, before any refetch.
    a.event("approval", "{\"id\":\"p1\",\"agent\":\"Claude Code\",\"site\":\"www.booking.com\",\"what\":\"book a room\",\"amount_usd\":42.5,\"threshold_usd\":25,\"asked_at\":990,\"expires_at\":2000000000}", arena.allocator());
    t.settle(1);
    try std.testing.expect(a.approval_open);
    try std.testing.expect(t.hasText("Claude Code wants to pay $42.50"));
    try std.testing.expect(t.hasText("$42.50, over the key's $25.00 threshold"));
    try std.testing.expect(t.hasText("Review approval"));
    try std.testing.expect(t.hasText("Waiting on you"));
    snap(&t, "test-approval");
    try t.clickText("Approve");
    try std.testing.expectEqualStrings("decide {\"id\":\"p1\",\"approve\":true}", a.store.lastLog());
    // The node answers; the list it sends next is empty, and the sheet goes.
    a.done(.{ .tag = .decide, .label = "approve", .ok = true, .text = "null", .arena = arena.allocator() });
    a.store.put(.approvals, "[]");
    t.settle(1);
    try std.testing.expect(!a.approval_open);
    try std.testing.expect(!t.containsText("wants to pay $42.50"));
}

test "Decline answers no, and an error stays in the sheet" {
    const a = try std.testing.allocator.create(App);
    defer std.testing.allocator.destroy(a);
    a.init(std.testing.allocator, null, null);
    defer a.deinit();
    load(a);
    var arena = scratch();
    defer arena.deinit();
    var t: ui.Tester = undefined;
    try t.init(std.testing.allocator, .init(a, shell.view), .{ .width = 1180, .height = 780 });
    defer t.deinit();
    a.event("approval", "{\"id\":\"p2\",\"agent\":\"Scraper\",\"site\":\"x.com\",\"what\":\"post\",\"amount_usd\":null,\"threshold_usd\":0,\"asked_at\":1,\"expires_at\":2000000000}", arena.allocator());
    t.settle(1);
    try std.testing.expect(t.hasText("Scraper wants to make a payment"));
    try t.clickText("Decline");
    try std.testing.expectEqualStrings("decide {\"id\":\"p2\",\"approve\":false}", a.store.lastLog());
    a.done(.{ .tag = .decide, .label = "decline", .ok = false, .text = "Waiting for Keychain access: allow Unbrowse in the macOS dialog.", .arena = arena.allocator() });
    t.settle(1);
    try std.testing.expect(a.approval_open);
    try std.testing.expect(t.hasText("Waiting for Keychain access: allow Unbrowse in the macOS dialog."));
}

test "a new agent key's setup is shown once and wiped on close" {
    const a = try std.testing.allocator.create(App);
    defer std.testing.allocator.destroy(a);
    a.init(std.testing.allocator, null, null);
    defer a.deinit();
    load(a);
    var arena = scratch();
    defer arena.deinit();
    var t: ui.Tester = undefined;
    try t.init(std.testing.allocator, .init(a, shell.view), .{ .width = 1180, .height = 900 });
    defer t.deinit();
    a.go(.wallet);
    t.settle(1);
    try t.clickText("New agent key");
    t.settle(1);
    try t.clickText("Claude Code"); // the name field's placeholder
    t.typeText("Claude Code");
    try t.clickText("Create key");
    try std.testing.expect(std.mem.startsWith(u8, a.store.lastLog(), "agent_create {\"name\":\"Claude Code\",\"cap_unb\":100,\"days\":30,\"approval_usd\":25}"));
    a.done(.{ .tag = .agent_create, .label = "create", .ok = true, .text = "{\"agent\":{\"index\":0,\"name\":\"Claude Code\"},\"setup\":\"UNBROWSE_AGENT_TOKEN=secret-setup\"}", .arena = arena.allocator() });
    t.settle(1);
    try std.testing.expect(t.hasText("Claude Code's key is ready"));
    try std.testing.expect(t.containsText("secret-setup"));
    snap(&t, "test-new-key");
    t.settle(2);
    try t.clickText("Copy setup string");
    t.settle(0.5);
    try std.testing.expectEqualStrings("UNBROWSE_AGENT_TOKEN=secret-setup", t.clipboard.items);
    try t.clickText("Done");
    t.settle(1);
    try std.testing.expect(a.setup == null);
    try std.testing.expect(!t.containsText("secret-setup"));
}
