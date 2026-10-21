//! What arrives live from the node: the agent's eye (a learn walk's
//! responses as they land, the calls it weighed, the one it kept) and the
//! calls agents make. Each event is copied in on the main thread.
const std = @import("std");
const types = @import("types.zig");

pub const shown = 8;

pub const Sort = enum { page, data, asset, gate, noise };

pub const Seen = struct { n: f64, method: []const u8, host: []const u8, path: []const u8, status: f64, bytes: f64, sort: Sort };

pub const Walk = struct {
    arena: std.heap.ArenaAllocator,
    id: []const u8,
    url: []const u8,
    goal: []const u8,
    agent: []const u8,
    /// Newest first, at most `shown`.
    seen: [shown]Seen = undefined,
    seen_len: usize = 0,
    total: f64 = 0,
    sorts: [5]f64 = .{ 0, 0, 0, 0, 0 },
    scored: ?struct { exchanges: f64, candidates: []const types.Scored } = null,
    picked: ?struct { method: []const u8, host: []const u8, path: []const u8, by: []const u8, reasons: []const []const u8 } = null,
    saved: ?struct { steps: f64, inputs: []const []const u8 } = null,
    failed: ?[]const u8 = null,
    /// Bumped on each change, keying the rows that slide in.
    rev: u64 = 0,

    pub fn count(w: *const Walk, s: Sort) f64 {
        return w.sorts[@intFromEnum(s)];
    }
};

pub const Eye = struct {
    gpa: std.mem.Allocator,
    walk: ?*Walk = null,

    pub fn deinit(e: *Eye) void {
        if (e.walk) |w| {
            w.arena.deinit();
            e.gpa.destroy(w);
        }
        e.walk = null;
    }

    /// Takes one eye event (its JSON), as AgentsEye.tsx's reducer does.
    pub fn apply(e: *Eye, scratch: std.mem.Allocator, data: []const u8) void {
        const ev = std.json.parseFromSliceLeaky(types.Eye, scratch, data, types.parse_options) catch return;
        if (std.mem.eql(u8, ev.kind, "started")) {
            e.deinit();
            const w = e.gpa.create(Walk) catch return;
            w.* = .{ .arena = .init(e.gpa), .id = "", .url = "", .goal = "", .agent = "" };
            const a = w.arena.allocator();
            w.id = a.dupe(u8, ev.walk) catch "";
            w.url = a.dupe(u8, ev.url) catch "";
            w.goal = a.dupe(u8, ev.goal) catch "";
            w.agent = a.dupe(u8, ev.agent) catch "";
            e.walk = w;
            return;
        }
        const w = e.walk orelse return;
        if (!std.mem.eql(u8, w.id, ev.walk)) return;
        const a = w.arena.allocator();
        w.rev += 1;
        if (std.mem.eql(u8, ev.kind, "seen")) {
            const sort = std.meta.stringToEnum(Sort, ev.sort) orelse .noise;
            const row: Seen = .{
                .n = ev.n,
                .method = a.dupe(u8, ev.method) catch "",
                .host = a.dupe(u8, ev.host) catch "",
                .path = a.dupe(u8, ev.path) catch "",
                .status = ev.status,
                .bytes = ev.bytes,
                .sort = sort,
            };
            const keep: usize = @min(w.seen_len, shown - 1);
            std.mem.copyBackwards(Seen, w.seen[1 .. keep + 1], w.seen[0..keep]);
            w.seen[0] = row;
            w.seen_len = keep + 1;
            w.total += 1;
            w.sorts[@intFromEnum(sort)] += 1;
        } else if (std.mem.eql(u8, ev.kind, "scored")) {
            const cs = a.alloc(types.Scored, ev.candidates.len) catch return;
            for (ev.candidates, cs) |src, *dst| {
                dst.* = src;
                dst.host = a.dupe(u8, src.host) catch "";
                dst.path = a.dupe(u8, src.path) catch "";
                dst.method = a.dupe(u8, src.method) catch "";
            }
            w.scored = .{ .exchanges = ev.exchanges, .candidates = cs };
        } else if (std.mem.eql(u8, ev.kind, "picked")) {
            const rs = a.alloc([]const u8, ev.reasons.len) catch return;
            for (ev.reasons, rs) |src, *dst| dst.* = a.dupe(u8, src) catch "";
            w.picked = .{ .method = a.dupe(u8, ev.method) catch "", .host = a.dupe(u8, ev.host) catch "", .path = a.dupe(u8, ev.path) catch "", .by = a.dupe(u8, ev.by) catch "", .reasons = rs };
        } else if (std.mem.eql(u8, ev.kind, "saved")) {
            const ins = a.alloc([]const u8, ev.inputs.len) catch return;
            for (ev.inputs, ins) |src, *dst| dst.* = a.dupe(u8, src) catch "";
            w.saved = .{ .steps = ev.steps, .inputs = ins };
        } else if (std.mem.eql(u8, ev.kind, "failed")) {
            w.failed = a.dupe(u8, ev.@"error") catch "";
        }
    }
};

/// A call agents made, as the call events tell it: started, then answered.
pub const Call = struct {
    route: Text = .{},
    what: Text = .{},
    site: Text = .{},
    agent: Text = .{},
    done: bool = false,
    ok: bool = false,
    ms: f64 = 0,
    paid: ?f64 = null,
    at: f64 = 0,
    /// Unique per call, for its row's key.
    seq: u64 = 0,
};

/// A short string kept in place (no allocation per event).
pub const Text = struct {
    buf: [256]u8 = undefined,
    len: usize = 0,
    pub fn set(t: *Text, s: []const u8) void {
        t.len = @min(s.len, t.buf.len);
        @memcpy(t.buf[0..t.len], s[0..t.len]);
    }
    pub fn get(t: *const Text) []const u8 {
        return t.buf[0..t.len];
    }
};

pub const Calls = struct {
    pub const max = 6;
    /// Newest first.
    items: [max]Call = undefined,
    len: usize = 0,
    seq: u64 = 0,

    pub fn apply(cs: *Calls, scratch: std.mem.Allocator, data: []const u8) void {
        const ev = std.json.parseFromSliceLeaky(types.CallEvent, scratch, data, types.parse_options) catch return;
        if (std.mem.eql(u8, ev.phase, "end")) {
            // The newest started call to this route takes the answer.
            for (cs.items[0..cs.len]) |*c| {
                if (!c.done and std.mem.eql(u8, c.route.get(), ev.route) and std.mem.eql(u8, c.agent.get(), ev.agent)) {
                    c.done = true;
                    c.ok = ev.ok orelse false;
                    c.ms = ev.ms orelse 0;
                    c.paid = ev.paid_unb;
                    return;
                }
            }
        }
        const keep: usize = @min(cs.len, max - 1);
        std.mem.copyBackwards(Call, cs.items[1 .. keep + 1], cs.items[0..keep]);
        cs.seq += 1;
        var c: Call = .{ .at = ev.at, .seq = cs.seq };
        c.route.set(ev.route);
        c.what.set(ev.what);
        c.site.set(ev.site);
        c.agent.set(ev.agent);
        if (std.mem.eql(u8, ev.phase, "end")) {
            c.done = true;
            c.ok = ev.ok orelse false;
            c.ms = ev.ms orelse 0;
            c.paid = ev.paid_unb;
        }
        cs.items[0] = c;
        cs.len = keep + 1;
    }
};

test "a walk and its calls" {
    var arena: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer arena.deinit();
    const a = arena.allocator();
    var e: Eye = .{ .gpa = std.testing.allocator };
    defer e.deinit();
    e.apply(a, "{\"kind\":\"started\",\"walk\":\"w1\",\"url\":\"https://hn.algolia.com/?q=rust\",\"goal\":\"Search stories\",\"agent\":\"Claude\"}");
    for (0..10) |i| e.apply(a, if (i % 2 == 0) "{\"kind\":\"seen\",\"walk\":\"w1\",\"n\":1,\"method\":\"GET\",\"host\":\"h\",\"path\":\"/a\",\"status\":200,\"bytes\":2048,\"sort\":\"data\"}" else "{\"kind\":\"seen\",\"walk\":\"w1\",\"n\":2,\"method\":\"GET\",\"host\":\"h\",\"path\":\"/b\",\"status\":200,\"bytes\":0,\"sort\":\"asset\"}");
    try std.testing.expectEqual(@as(usize, shown), e.walk.?.seen_len);
    try std.testing.expectEqual(@as(f64, 5), e.walk.?.count(.data));
    e.apply(a, "{\"kind\":\"picked\",\"walk\":\"w1\",\"index\":0,\"method\":\"GET\",\"host\":\"h\",\"path\":\"/a\",\"by\":\"score\",\"reasons\":[\"has the query\"]}");
    try std.testing.expectEqualStrings("score", e.walk.?.picked.?.by);

    var cs: Calls = .{};
    cs.apply(a, "{\"phase\":\"start\",\"route\":\"r\",\"site\":\"s\",\"what\":\"w\",\"agent\":\"A\",\"at\":1}");
    cs.apply(a, "{\"phase\":\"end\",\"route\":\"r\",\"site\":\"s\",\"what\":\"w\",\"agent\":\"A\",\"ok\":true,\"ms\":40,\"at\":2}");
    try std.testing.expectEqual(@as(usize, 1), cs.len);
    try std.testing.expect(cs.items[0].ok);
}
