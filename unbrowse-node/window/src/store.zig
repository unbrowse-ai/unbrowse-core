//! What the window knows of the node: each resource's last answer, parsed on
//! a background thread into an arena of its own and handed to the main
//! thread whole (`objc.dispatchMain`), which swaps it in and asks for a
//! frame. Nothing polls: resources are fetched when a screen opens and when
//! the node says something changed.
const std = @import("std");
const nanoui = @import("nanoui");
const types = @import("types.zig");
const api = @import("api.zig");
const Res = types.Res;

pub const n_res = @typeInfo(Res).@"enum".field_names.len;

const Slot = struct {
    arena: ?std.heap.ArenaAllocator = null,
    value: ?*const anyopaque = null,
    /// The answer as it came (settings are saved by patching it).
    raw: []const u8 = "",
    /// The last fetch's error, owned by `err_buf`.
    err_buf: [240]u8 = undefined,
    err_len: usize = 0,
    inflight: bool = false,
    dirty: bool = false,
};

/// What an action's answer is for, so the app can take it.
pub const Tag = enum { generic, settings, call_route, agent_create, vault_reveal, vault_import, wallet_phrase, wallet_restore, decide, close };

pub const Done = struct {
    tag: Tag,
    label: []const u8,
    ok: bool,
    /// The answer's body on success, the error's message otherwise. Valid
    /// for the call only.
    text: []const u8,
    arena: std.mem.Allocator,
};

pub const Hooks = struct {
    ctx: *anyopaque,
    redraw: *const fn (ctx: *anyopaque) void,
    /// A live event from the node (not open or closed); `data` valid for the call.
    event: *const fn (ctx: *anyopaque, name: []const u8, data: []const u8, a: std.mem.Allocator) void,
    done: *const fn (ctx: *anyopaque, d: Done) void,
    /// The event line opened: everything may be stale.
    opened: *const fn (ctx: *anyopaque) void,
};

pub const Conn = enum { connecting, up, down };

pub const Store = struct {
    gpa: std.mem.Allocator,
    net: ?*api.Net,
    hooks: ?Hooks = null,
    slots: [n_res]Slot = @splat(.{}),
    conn: Conn = .connecting,
    /// The Keychain is locked: key-needing commands wait on the owner.
    keychain: bool = false,
    /// The action running, by its label ("" for none).
    busy_buf: [32]u8 = undefined,
    busy_len: usize = 0,
    /// Actions asked for with no node behind the store (tests): "cmd body".
    log: std.ArrayList([]u8) = .empty,

    pub fn deinit(s: *Store) void {
        for (&s.slots) |*sl| if (sl.arena) |*a| a.deinit();
        for (s.log.items) |l| s.gpa.free(l);
        s.log.deinit(s.gpa);
    }

    fn slot(s: *Store, r: Res) *Slot {
        return &s.slots[@intFromEnum(r)];
    }

    /// The resource's last answer, if there was one.
    pub fn get(s: *Store, comptime r: Res) ?r.Type() {
        const v = s.slot(r).value orelse return null;
        return @as(*const r.Type(), @ptrCast(@alignCast(v))).*;
    }

    /// A slice resource, empty until it loads.
    pub fn list(s: *Store, comptime r: Res) r.Type() {
        return s.get(r) orelse &.{};
    }

    pub fn loaded(s: *Store, r: Res) bool {
        return s.slot(r).value != null;
    }

    pub fn err(s: *Store, r: Res) ?[]const u8 {
        const sl = s.slot(r);
        return if (sl.err_len > 0) sl.err_buf[0..sl.err_len] else null;
    }

    pub fn raw(s: *Store, r: Res) []const u8 {
        return s.slot(r).raw;
    }

    pub fn busy(s: *Store) []const u8 {
        return s.busy_buf[0..s.busy_len];
    }

    pub fn isBusy(s: *Store, label: []const u8) bool {
        return std.mem.eql(u8, s.busy(), label);
    }

    /// Parses `body` as `r`'s answer and keeps it (tests, and answers that
    /// carry a resource, as save_settings does).
    pub fn put(s: *Store, r: Res, body: []const u8) void {
        var arena: std.heap.ArenaAllocator = .init(s.gpa);
        const value = parse(r, arena.allocator(), body) catch {
            arena.deinit();
            return;
        };
        s.swap(r, arena, value, body);
    }

    fn swap(s: *Store, r: Res, arena: std.heap.ArenaAllocator, value: *const anyopaque, body: []const u8) void {
        const sl = s.slot(r);
        if (sl.arena) |*old| old.deinit();
        sl.arena = arena;
        sl.value = value;
        sl.raw = sl.arena.?.allocator().dupe(u8, body) catch "";
        sl.err_len = 0;
    }

    fn setErr(sl: *Slot, msg: []const u8) void {
        sl.err_len = @min(msg.len, sl.err_buf.len);
        @memcpy(sl.err_buf[0..sl.err_len], msg[0..sl.err_len]);
    }

    /// Fetches `r` on a background thread; asked again while one is out, it
    /// fetches once more after.
    pub fn fetch(s: *Store, r: Res) void {
        const net = s.net orelse return;
        const sl = s.slot(r);
        if (sl.inflight) {
            sl.dirty = true;
            return;
        }
        sl.inflight = true;
        sl.dirty = false;
        s.spawn(net, .{ .fetch = r }, @tagName(r), r.body()) catch {
            sl.inflight = false;
        };
    }

    /// Runs a command for an action; its answer goes to `Hooks.done`.
    pub fn act(s: *Store, tag: Tag, label: []const u8, cmd: []const u8, body: []const u8) void {
        s.busy_len = @min(label.len, s.busy_buf.len);
        @memcpy(s.busy_buf[0..s.busy_len], label[0..s.busy_len]);
        const net = s.net orelse {
            const line = std.fmt.allocPrint(s.gpa, "{s} {s}", .{ cmd, body }) catch return;
            s.log.append(s.gpa, line) catch s.gpa.free(line);
            return;
        };
        var buf: [32]u8 = undefined;
        @memcpy(buf[0..s.busy_len], label[0..s.busy_len]);
        s.spawn(net, .{ .action = .{ .tag = tag, .label = buf, .label_len = s.busy_len } }, cmd, body) catch {
            s.busy_len = 0;
        };
    }

    /// Runs the action with its arguments as JSON (`.{ .id = id, .approve = true }`).
    pub fn actWith(s: *Store, tag: Tag, label: []const u8, cmd: []const u8, args: anytype) void {
        const body = std.json.Stringify.valueAlloc(s.gpa, args, .{}) catch return;
        defer {
            std.crypto.secureZero(u8, body);
            s.gpa.free(body);
        }
        s.act(tag, label, cmd, body);
    }

    /// The last action's line in the test log, if any.
    pub fn lastLog(s: *Store) []const u8 {
        return if (s.log.items.len > 0) s.log.items[s.log.items.len - 1] else "";
    }

    fn spawn(s: *Store, net: *api.Net, kind: Job.Kind, cmd: []const u8, body: []const u8) !void {
        const job = try s.gpa.create(Job);
        job.* = .{ .store = s, .net = net, .arena = .init(s.gpa), .kind = kind };
        const a = job.arena.allocator();
        job.cmd = a.dupe(u8, cmd) catch "";
        job.body = a.dupe(u8, body) catch "";
        const t = std.Thread.spawn(.{ .stack_size = 1 << 20 }, Job.run, .{job}) catch |e| {
            job.arena.deinit();
            s.gpa.destroy(job);
            return e;
        };
        t.detach();
    }

    /// Starts the event line on its own thread.
    pub fn listen(s: *Store) !void {
        const net = s.net orelse return;
        const t = try std.Thread.spawn(.{ .stack_size = 1 << 20 }, api.Net.events, .{ net, @as(*anyopaque, s), onEvent });
        t.detach();
    }

    /// On the event thread: copied into a job and sent to the main thread.
    fn onEvent(ctx: *anyopaque, name: []const u8, data: []const u8) void {
        const s: *Store = @ptrCast(@alignCast(ctx));
        const job = s.gpa.create(Job) catch return;
        job.* = .{ .store = s, .net = s.net.?, .arena = .init(s.gpa), .kind = .event };
        const a = job.arena.allocator();
        job.cmd = a.dupe(u8, name) catch "";
        job.body = a.dupe(u8, data) catch "";
        nanoui.App.onMain(job, Job.done);
    }

    /// On the main thread: the job's answer taken in.
    fn finish(s: *Store, job: *Job) void {
        const h = s.hooks;
        switch (job.kind) {
            .event => {
                if (std.mem.eql(u8, job.cmd, "open")) {
                    s.conn = .up;
                    if (h) |hk| hk.opened(hk.ctx);
                } else if (std.mem.eql(u8, job.cmd, "closed")) {
                    s.conn = .down;
                } else if (h) |hk| hk.event(hk.ctx, job.cmd, job.body, job.arena.allocator());
            },
            .fetch => |r| {
                const sl = s.slot(r);
                sl.inflight = false;
                s.note(job.reply);
                if (job.value) |v| {
                    s.swap(r, job.arena, v, job.reply.body);
                    job.arena = .init(s.gpa);
                    if (r == .identity) s.keychain = false;
                } else setErr(sl, api.errorText(job.arena.allocator(), job.reply));
                if (sl.dirty) s.fetch(r);
            },
            .action => |ac| {
                if (std.mem.eql(u8, s.busy(), ac.label[0..ac.label_len])) s.busy_len = 0;
                s.note(job.reply);
                const ok = job.reply.status == 200;
                const a = job.arena.allocator();
                if (ok and ac.tag == .settings) s.put(.settings, job.reply.body);
                if (h) |hk| hk.done(hk.ctx, .{ .tag = ac.tag, .label = ac.label[0..ac.label_len], .ok = ok, .text = if (ok) job.reply.body else api.errorText(a, job.reply), .arena = a });
            },
        }
        if (h) |hk| hk.redraw(hk.ctx);
    }

    /// What every answer says about the line and the Keychain.
    fn note(s: *Store, r: api.Reply) void {
        if (r.status == 0) s.conn = .down else if (s.conn == .down) s.conn = .connecting;
        if (r.status == 503 and std.mem.indexOf(u8, r.body, "Keychain") != null) s.keychain = true;
    }
};

fn parse(r: Res, a: std.mem.Allocator, body: []const u8) !*const anyopaque {
    switch (r) {
        inline else => |tag| {
            const T = tag.Type();
            const p = try a.create(T);
            p.* = try std.json.parseFromSliceLeaky(T, a, body, types.parse_options);
            return @ptrCast(p);
        },
    }
}

const Job = struct {
    store: *Store,
    net: *api.Net,
    arena: std.heap.ArenaAllocator,
    kind: Kind,
    cmd: []const u8 = "",
    body: []const u8 = "",
    reply: api.Reply = .{ .status = 0, .body = &.{} },
    value: ?*const anyopaque = null,

    const Kind = union(enum) {
        fetch: Res,
        action: struct { tag: Tag, label: [32]u8, label_len: usize },
        event,
    };

    fn run(job: *Job) void {
        const a = job.arena.allocator();
        job.reply = job.net.post(a, job.cmd, job.body);
        // What was sent may hold a password: gone before the answer is read.
        std.crypto.secureZero(u8, @constCast(job.body));
        if (job.kind == .fetch and job.reply.status == 200) job.value = parse(job.kind.fetch, a, job.reply.body) catch null;
        nanoui.App.onMain(job, done);
    }

    fn done(ctx: ?*anyopaque) callconv(.c) void {
        const job: *Job = @ptrCast(@alignCast(ctx));
        const s = job.store;
        s.finish(job);
        // A reply may hold a secret (a revealed password, a setup string).
        if (job.reply.body.len > 0 and job.kind != .event) std.crypto.secureZero(u8, job.reply.body);
        job.arena.deinit();
        s.gpa.destroy(job);
    }
};

test "put and get" {
    var s: Store = .{ .gpa = std.testing.allocator, .net = null };
    defer s.deinit();
    s.put(.approvals, "[{\"id\":\"p1\",\"agent\":\"Claude\",\"site\":\"x.com\",\"what\":\"Buy\",\"amount_usd\":30,\"threshold_usd\":25,\"asked_at\":1,\"expires_at\":300}]");
    try std.testing.expectEqual(@as(usize, 1), s.list(.approvals).len);
    try std.testing.expectEqualStrings("Claude", s.list(.approvals)[0].agent);
    s.actWith(.decide, "approve", "decide", .{ .id = "p1", .approve = true });
    try std.testing.expectEqualStrings("decide {\"id\":\"p1\",\"approve\":true}", s.lastLog());
}
