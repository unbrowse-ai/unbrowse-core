//! Drop's line to the node, the pure half: what each request is, and what each answer means. No I/O here: the host
//! (`client.zig`) sends what `plan` and `search` say and hands the answers back as machine events; the machine reads
//! them through `routes`, `network` and `verdict`. Every request goes to the node on 127.0.0.1, never to another node.
//!
//! - The owner's routes: owner command `routes`; a run is owner command `call_route` (fee-free, the owner's own).
//! - Search, network routes and goal mode: the agent API with Drop's own agent key (§10 Q9): `GET /v1/routes?query=`,
//!   `POST /v1/routes/{entry}/call`, `POST /v1/do`.
//! - A route another node listed runs in this node, signed in as this node's owner from this node's vault, never as the
//!   lister (UNB-279; the node enforces it in `run::call_watched`). Drop's part: it sends such a call only to its own
//!   node, with only the inputs the owner typed, never a secret, and never to the lister's address.
const std = @import("std");
const json = std.json;
const mock = @import("mock.zig");
const Route = mock.Route;
const Input = mock.Input;

/// Which key a request is signed with: the owner's token (`~/.unbrowse/owner.token`) or Drop's agent key.
pub const Door = enum { owner, agent };

pub const Request = struct {
    door: Door,
    method: std.http.Method,
    /// Path and query on the node: `/owner/call_route`, `/v1/do`.
    path: []const u8,
    body: ?[]const u8 = null,
};

fn parse(a: std.mem.Allocator, body: []const u8) ?json.Value {
    return json.parseFromSliceLeaky(json.Value, a, body, .{ .allocate = .alloc_always }) catch null;
}

fn str(o: json.ObjectMap, k: []const u8) []const u8 {
    const v = o.get(k) orelse return "";
    return if (v == .string) v.string else "";
}

fn num(o: json.ObjectMap, k: []const u8) f64 {
    const v = o.get(k) orelse return 0;
    return switch (v) {
        .integer => |n| @floatFromInt(n),
        .float => |f| f,
        else => 0,
    };
}

fn yes(o: json.ObjectMap, k: []const u8) bool {
    const v = o.get(k) orelse return false;
    return v == .bool and v.bool;
}

/// The inputs a route shows in Drop's form. A secret input is never one of them (§7: Drop shows no password field):
/// the node fills it from its own vault.
fn inputsOf(a: std.mem.Allocator, v: ?json.Value) ![]const Input {
    const arr = v orelse return &.{};
    if (arr != .array) return &.{};
    var out: std.ArrayList(Input) = .empty;
    for (arr.array.items) |it| {
        if (it != .object) continue;
        const o = it.object;
        if (yes(o, "secret")) continue;
        const name = str(o, "name");
        if (name.len == 0) continue;
        const def = o.get("default");
        var in: Input = .{ .name = name, .optional = yes(o, "optional") };
        if (def != null and def.? == .string) in.default = def.?.string;
        if (std.mem.eql(u8, str(o, "kind"), "file")) in.kind = .file;
        if (o.get("options")) |opts| if (opts == .array) {
            var os: std.ArrayList([]const u8) = .empty;
            for (opts.array.items) |op| switch (op) {
                .string => |s| try os.append(a, s),
                .object => |oo| if (str(oo, "value").len > 0) try os.append(a, str(oo, "value")),
                else => {},
            };
            in.options = try os.toOwnedSlice(a);
        };
        try out.append(a, in);
    }
    return out.toOwnedSlice(a);
}

/// The owner's routes from owner command `routes` (`[]KeptRoute`), in `a`. `now_unix` dates "ran 2 h ago".
pub fn routes(a: std.mem.Allocator, body: []const u8, now_unix: i64) ![]Route {
    const v = parse(a, body) orelse return error.NotJson;
    if (v != .array) return error.NotRoutes;
    var out: std.ArrayList(Route) = .empty;
    for (v.array.items) |it| {
        if (it != .object) continue;
        const o = it.object;
        const id = str(o, "id");
        if (id.len == 0) continue;
        var r: Route = .{ .id = id, .site = str(o, "site"), .what = str(o, "what"), .path = str(o, "path"), .write = yes(o, "write") };
        r.inputs = try inputsOf(a, o.get("inputs"));
        if (o.get("stats")) |st| if (st == .object) {
            r.calls = @intFromFloat(@max(0, num(st.object, "calls")));
            const at: i64 = @intFromFloat(num(st.object, "last_at"));
            if (at > 0 and now_unix >= at) r.ran_ago = @intCast(@min(now_unix - at, std.math.maxInt(u32)));
        };
        try out.append(a, r);
    }
    return out.toOwnedSlice(a);
}

/// The network's routes from `GET /v1/routes?query=` (`{routes:[…]}`), in `a`: the remote ones only (the owner's own
/// are filtered in Drop as they're typed), and none the node refused (`over_max`: above the owner's per-call maximum;
/// `site_policy`: the site took it down).
pub fn network(a: std.mem.Allocator, body: []const u8) ![]Route {
    const v = parse(a, body) orelse return error.NotJson;
    if (v != .object) return error.NotRoutes;
    const list = v.object.get("routes") orelse return &.{};
    if (list != .array) return &.{};
    var out: std.ArrayList(Route) = .empty;
    for (list.array.items) |it| {
        if (it != .object) continue;
        const o = it.object;
        if (!yes(o, "remote")) continue;
        if (o.get("over_max") != null or o.get("site_policy") != null) continue;
        const id = str(o, "id");
        if (!isEntry(id)) continue;
        var r: Route = .{ .id = id, .site = "", .what = "", .path = "", .network = true, .contributor = str(o, "contributor"), .fee = num(o, "fee"), .link = str(o, "link") };
        if (o.get("listed_as")) |la| if (la == .object) {
            r.site = str(la.object, "site");
            r.what = str(la.object, "what");
        };
        r.inputs = try inputsOf(a, o.get("inputs"));
        try out.append(a, r);
    }
    return out.toOwnedSlice(a);
}

/// A network entry's id: 64 hex digits (the node's `is_network_entry`). Nothing else goes into a call's path.
pub fn isEntry(id: []const u8) bool {
    if (id.len != 64) return false;
    for (id) |c| if (!std.ascii.isHex(c)) return false;
    return true;
}

/// What a run asks the node.
pub const Ask = struct {
    route: *const Route,
    /// One per `route.inputs`, as the owner left them; empty ones aren't sent (the route's default stands).
    values: []const []const u8 = &.{},
    /// Goal mode: the words typed, and the page address for "Teach it from a page" or a site picked after a 409.
    goal: ?[]const u8 = null,
    url: []const u8 = "",
    /// A goal the node is still working on (`how: working`): its ask id, to collect the answer.
    ask: []const u8 = "",
};

/// How long one collect of a goal still being worked on waits at the node.
pub const collect_wait_ms = 20000;

/// The request for a run: the owner's `call_route` for the owner's own routes, Drop's agent key for a network
/// route and for goal mode. Owned by `a`.
pub fn plan(a: std.mem.Allocator, ask: Ask) !Request {
    var w: std.Io.Writer.Allocating = .init(a);
    var s: json.Stringify = .{ .writer = &w.writer };
    const r = ask.route;
    if (ask.ask.len > 0) {
        try s.beginObject();
        try s.objectField("ask");
        try s.write(ask.ask);
        try s.objectField("wait_ms");
        try s.write(collect_wait_ms);
        try s.endObject();
        return .{ .door = .agent, .method = .POST, .path = "/v1/do", .body = w.written() };
    }
    if (ask.goal) |g| {
        try s.beginObject();
        try s.objectField("goal");
        try s.write(g);
        if (ask.url.len > 0) {
            try s.objectField("url");
            try s.write(ask.url);
        }
        try s.endObject();
        return .{ .door = .agent, .method = .POST, .path = "/v1/do", .body = w.written() };
    }
    try s.beginObject();
    if (!r.network) {
        try s.objectField("id");
        try s.write(r.id);
    }
    try s.objectField("inputs");
    try s.beginObject();
    for (r.inputs, 0..) |in, i| {
        if (in.secret) continue;
        const v = if (i < ask.values.len) ask.values[i] else "";
        if (v.len == 0) continue;
        try s.objectField(in.name);
        try s.write(v);
    }
    try s.endObject();
    try s.endObject();
    if (!r.network) return .{ .door = .owner, .method = .POST, .path = "/owner/call_route", .body = w.written() };
    if (!isEntry(r.id)) return error.NotAnEntry;
    return .{ .door = .agent, .method = .POST, .path = try std.fmt.allocPrint(a, "/v1/routes/{s}/call", .{r.id}), .body = w.written() };
}

/// The request for the network rows of a query (S4).
pub fn search(a: std.mem.Allocator, q: []const u8) !Request {
    var w: std.Io.Writer.Allocating = .init(a);
    try w.writer.writeAll("/v1/routes?query=");
    for (q) |c| {
        if (std.ascii.isAlphanumeric(c) or c == '-' or c == '_' or c == '.' or c == '~') {
            try w.writer.writeByte(c);
        } else try w.writer.print("%{X:0>2}", .{c});
    }
    return .{ .door = .agent, .method = .GET, .path = w.written() };
}

pub const Kind = enum { ok, empty, still_working, needs_owner, as_is, check_first, never, several_sites, over_max, node_down };

/// What an answer means for Drop.
pub const Verdict = struct {
    kind: Kind,
    /// The CallResult (`{ok, ms, data, fields, …}`), when there is one.
    result: json.Value = .null,
    /// What failed, as the node said it (shown under Details).
    text: []const u8 = "",
    /// `how: working`: the ask id to collect it by.
    ask: []const u8 = "",
    /// Goal mode: the route the node used (`route`, or a network `entry`), and whether it was just learned.
    route: ?json.ObjectMap = null,
    learned: bool = false,
    /// A 409 for a goal several sites answer: the sites, from the node's sentence.
    sites: []const []const u8 = &.{},
};

fn kindOfOutcome(o: []const u8) ?Kind {
    const map = .{
        .{ "answered", Kind.ok },          .{ "answered_cut", Kind.ok },          .{ "answered_empty", Kind.empty },
        .{ "still_working", Kind.still_working }, .{ "needs_hands", Kind.needs_owner }, .{ "needs_person", Kind.needs_owner },
        .{ "challenge", Kind.needs_owner }, .{ "owner_unavailable", Kind.needs_owner }, .{ "browser_declined", Kind.needs_owner },
        .{ "browser_missing", Kind.needs_owner }, .{ "budget_spent", Kind.over_max },
    };
    inline for (map) |m| if (std.mem.eql(u8, o, m[0])) return m[1];
    return null;
}

fn isEmpty(v: json.Value) bool {
    return switch (v) {
        .null => true,
        .array => |x| x.items.len == 0,
        .object => |x| x.count() == 0,
        .string => |x| std.mem.trim(u8, x, " \t\r\n").len == 0,
        else => false,
    };
}

/// A failed call by its `retry`: `as_is` may run again as it was, `check_first` may have gone through, `never` won't
/// change. None said: a call that may have written is `check_first`; a write is never offered again; else `as_is`.
fn failed(o: json.ObjectMap, write: bool) Kind {
    const r = str(o, "retry");
    if (std.mem.eql(u8, r, "as_is")) return .as_is;
    if (std.mem.eql(u8, r, "check_first")) return .check_first;
    if (std.mem.eql(u8, r, "never")) return .never;
    if (yes(o, "possible_commit")) return .check_first;
    return if (write) .never else .as_is;
}

/// The sites in the node's 409 sentence: "routes on a.com, b.com do that: give url, …".
fn sitesOf(a: std.mem.Allocator, text: []const u8) []const []const u8 {
    const from = (std.mem.indexOf(u8, text, "routes on ") orelse return &.{}) + "routes on ".len;
    const to = std.mem.indexOfPos(u8, text, from, " do ") orelse return &.{};
    var out: std.ArrayList([]const u8) = .empty;
    var it = std.mem.tokenizeAny(u8, text[from..to], ", ");
    while (it.next()) |s| {
        if (std.mem.eql(u8, s, "and")) continue;
        out.append(a, s) catch break;
    }
    return out.items;
}

/// What the node's answer to a run means. `status` 0: nothing answered on the node's port. Values live in `a`.
pub fn verdict(a: std.mem.Allocator, status: u16, body: []const u8, write: bool) Verdict {
    if (status == 0) return .{ .kind = .node_down, .text = "nothing answers on the node's port" };
    const v = parse(a, body) orelse return .{ .kind = if (status >= 200 and status < 300) .never else .never, .text = a.dupe(u8, body[0..@min(body.len, 400)]) catch "" };
    const o = if (v == .object) v.object else return .{ .kind = .never, .text = "the node's answer wasn't an object" };
    const err = str(o, "error");
    switch (status) {
        200...299 => {},
        402 => return .{ .kind = .over_max, .text = err },
        409 => {
            const sites = sitesOf(a, err);
            if (sites.len > 1) return .{ .kind = .several_sites, .text = err, .sites = sites };
            return .{ .kind = .never, .text = err };
        },
        else => {
            if (kindOfOutcome(str(o, "outcome"))) |k| if (k != .ok and k != .empty) return .{ .kind = k, .text = err };
            return .{ .kind = failed(o, write), .text = if (err.len > 0) err else (std.fmt.allocPrint(a, "the node answered {d}", .{status}) catch "") };
        },
    }
    // Goal mode wraps the CallResult: `{how, route | entry, result}`.
    var out: Verdict = .{ .kind = .ok };
    var res = o;
    if (o.get("how")) |h| if (h == .string) {
        out.learned = std.mem.eql(u8, h.string, "learned");
        if (std.mem.eql(u8, h.string, "working")) return .{ .kind = .still_working, .ask = str(o, "ask") };
        if (o.get("route")) |rv| if (rv == .object) {
            out.route = rv.object;
        };
        if (o.get("entry")) |e| if (e == .object) if (e.object.get("listed_as")) |la| if (la == .object) {
            out.route = la.object;
        };
        if (o.get("result")) |rv| if (rv == .object) {
            res = rv.object;
        };
    };
    out.result = .{ .object = res };
    if (kindOfOutcome(str(res, "outcome"))) |k| {
        out.kind = k;
        if (k == .still_working) out.ask = str(o, "ask");
        if (k != .ok) out.text = str(res, "error");
        return out;
    }
    const ok = res.get("ok");
    if (ok != null and ok.? == .bool and !ok.?.bool) {
        out.kind = failed(res, write);
        out.text = str(res, "error");
        return out;
    }
    if (isEmpty(res.get("data") orelse .null)) out.kind = .empty;
    return out;
}
