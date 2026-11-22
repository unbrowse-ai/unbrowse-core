//! Drop's line to the node, the impure half: carries out what node.zig plans, each request on its own thread, and
//! hands the answer to the main thread as a machine event. Requests go only to the node on 127.0.0.1 (the window's
//! signed line, `src/api.zig`), never to another node; none starts the node except S15's Start.
//!
//! Drop's agent key (§10 Q9): made once with owner command `agent_create` (name "Drop", a cap of 0 USDC a day, so it
//! pays for nothing until the owner raises it under Agent access), kept in `~/.unbrowse/drop.key` (0600). A key the
//! node turns away (401) is made again, once per run.
const std = @import("std");
const nanoui = @import("nanoui");
const api = @import("node_api");
const node = @import("node.zig");
const machine = @import("machine.zig");

extern "c" fn open(path: [*:0]const u8, flags: c_int, ...) c_int;
extern "c" fn write(fd: c_int, buf: [*]const u8, n: usize) isize;
extern "c" fn close(fd: c_int) c_int;
extern "c" fn unlink(path: [*:0]const u8) c_int;

const O_WRONLY = 1;
const O_CREAT = 0o100;
const O_TRUNC = 0o1000;

/// The agent key's name under Agent access, and its cap a day in USDC (0: it pays for nothing until the owner says).
pub const key_name = "Drop";
pub const key_cap_usdc = 0;
pub const key_days = 365;

pub const Kind = enum { routes, start, search, call };

pub const Client = struct {
    gpa: std.mem.Allocator,
    net: api.Net,
    /// On the main thread, with each answer as the machine's event.
    deliver: *const fn (ctx: *anyopaque, ev: machine.Event) void,
    ctx: *anyopaque,
    /// A key is being made: other jobs wait for it rather than make another.
    minting: std.atomic.Value(bool) = .init(false),
    remade: std.atomic.Value(bool) = .init(false),
    /// No main loop (`unbrowse-drop ask`): each request is sent and answered on the calling thread.
    sync: bool = false,

    pub fn init(c: *Client, gpa: std.mem.Allocator, io: std.Io, home: []const u8, exe_dir: []const u8) !void {
        try c.net.init(gpa, io, home, exe_dir);
    }

    /// Sends `req` on a thread of its own; its answer comes back as `kind`'s event with `seq`.
    pub fn send(c: *Client, kind: Kind, seq: u32, req: ?node.Request) void {
        const job = c.gpa.create(Job) catch return c.deliver(c.ctx, failedEvent(kind, seq));
        job.* = .{ .client = c, .arena = .init(c.gpa), .kind = kind, .seq = seq };
        if (req) |r| {
            const a = job.arena.allocator();
            job.req = .{ .door = r.door, .method = r.method, .path = a.dupe(u8, r.path) catch "", .body = if (r.body) |b| a.dupe(u8, b) catch null else null };
        } else if (kind == .search or kind == .call) {
            job.arena.deinit();
            c.gpa.destroy(job);
            return c.deliver(c.ctx, failedEvent(kind, seq));
        }
        if (c.sync) {
            job.reply = c.perform(job.arena.allocator(), kind, job.req);
            return Job.done(job);
        }
        const t = std.Thread.spawn(.{ .stack_size = 1 << 20 }, Job.run, .{job}) catch {
            job.arena.deinit();
            c.gpa.destroy(job);
            return c.deliver(c.ctx, failedEvent(kind, seq));
        };
        t.detach();
    }

    fn failedEvent(kind: Kind, seq: u32) machine.Event {
        const r: machine.Reply = .{ .status = 0, .body = "" };
        return switch (kind) {
            .routes, .start => .{ .routes = r },
            .search => .{ .searched = .{ .seq = seq, .reply = r } },
            .call => .{ .answered = .{ .seq = seq, .reply = r } },
        };
    }

    fn keyPath(c: *Client, buf: []u8) ?[:0]const u8 {
        return std.fmt.bufPrintSentinel(buf, "{s}/drop.key", .{c.net.dir}, 0) catch null;
    }

    /// Drop's agent key, made if there is none yet. Null if it can't be had (no node, or the node refused).
    fn agentKey(c: *Client, a: std.mem.Allocator) ?[]const u8 {
        var pb: [600]u8 = undefined;
        const path = c.keyPath(&pb) orelse return null;
        var waited: u32 = 0;
        while (true) : (waited += 1) {
            if (std.Io.Dir.cwd().readFileAlloc(c.net.io, path, a, .limited(4096))) |raw| {
                const t = std.mem.trim(u8, raw, " \r\n\t");
                if (t.len > 0) return t;
            } else |_| {}
            if (c.minting.cmpxchgStrong(false, true, .acq_rel, .acquire) == null) break;
            if (waited > 100) return null;
            c.net.io.sleep(.fromMilliseconds(50), .awake) catch {};
        }
        defer c.minting.store(false, .release);
        var body: [128]u8 = undefined;
        const b = std.fmt.bufPrint(&body, "{{\"name\":\"{s}\",\"cap_usdc\":{d},\"days\":{d}}}", .{ key_name, key_cap_usdc, key_days }) catch return null;
        const r = c.net.once(a, .POST, "/owner/agent_create", b, null);
        defer std.crypto.secureZero(u8, r.body);
        if (r.status != 200) return null;
        const V = struct { token: []const u8 = "" };
        const v = std.json.parseFromSliceLeaky(V, a, r.body, .{ .ignore_unknown_fields = true, .allocate = .alloc_always }) catch return null;
        if (v.token.len == 0) return null;
        const fd = open(path.ptr, O_WRONLY | O_CREAT | O_TRUNC, @as(c_uint, 0o600));
        if (fd >= 0) {
            _ = write(fd, v.token.ptr, v.token.len);
            _ = close(fd);
        }
        return v.token;
    }

    fn forgetKey(c: *Client) void {
        var pb: [600]u8 = undefined;
        const path = c.keyPath(&pb) orelse return;
        _ = unlink(path.ptr);
    }

    fn perform(c: *Client, a: std.mem.Allocator, kind: Kind, req: node.Request) api.Reply {
        switch (kind) {
            // Never starts the node: a Drop opened with no node shows S15 with Start (§7).
            .routes => return c.net.once(a, .POST, "/owner/routes", "{}", null),
            // Starts it, and asks again while it comes up (the window's own way, `Net.post`).
            .start => return c.net.post(a, "routes", "{}"),
            .search, .call => {},
        }
        if (req.door == .owner) return c.net.once(a, req.method, req.path, req.body, null);
        const key = c.agentKey(a) orelse return api.said(a, 401, "Drop has no agent key from this node yet.");
        const r = c.net.once(a, req.method, req.path, req.body, key);
        // A key the node no longer knows (revoked, or a node started afresh): made again once, and the request, which
        // the node turned away before it ran, sent again.
        if (r.status == 401 and c.remade.cmpxchgStrong(false, true, .acq_rel, .acquire) == null) {
            c.forgetKey();
            const again = c.agentKey(a) orelse return r;
            return c.net.once(a, req.method, req.path, req.body, again);
        }
        return r;
    }

    const Job = struct {
        client: *Client,
        arena: std.heap.ArenaAllocator,
        kind: Kind,
        seq: u32,
        req: node.Request = .{ .door = .owner, .method = .POST, .path = "" },
        reply: api.Reply = .{ .status = 0, .body = &.{} },

        fn run(job: *Job) void {
            const a = job.arena.allocator();
            job.reply = job.client.perform(a, job.kind, job.req);
            // What was sent may hold what the owner typed: gone before the answer is read.
            if (job.req.body) |b| std.crypto.secureZero(u8, @constCast(b));
            nanoui.App.onMain(job, done);
        }

        fn done(ctx: ?*anyopaque) callconv(.c) void {
            const job: *Job = @ptrCast(@alignCast(ctx));
            const c = job.client;
            const r: machine.Reply = .{ .status = job.reply.status, .body = job.reply.body };
            c.deliver(c.ctx, switch (job.kind) {
                .routes, .start => .{ .routes = r },
                .search => .{ .searched = .{ .seq = job.seq, .reply = r } },
                .call => .{ .answered = .{ .seq = job.seq, .reply = r } },
            });
            std.crypto.secureZero(u8, job.reply.body);
            job.arena.deinit();
            c.gpa.destroy(job);
        }
    };

    /// Opens the node window beside Drop: on `screen` (`routes`, `vault`), or at an `unbrowse://` link.
    pub fn openWindow(c: *Client, screen: []const u8, link: []const u8) void {
        var eb: [1024]u8 = undefined;
        const exe = std.fmt.bufPrint(&eb, "{s}/unbrowse-window", .{c.net.exe_dir}) catch return;
        var ab: [700]u8 = undefined;
        const arg = if (link.len > 0) link else std.fmt.bufPrint(&ab, "--screen={s}", .{screen}) catch return;
        var child = std.process.spawn(c.net.io, .{
            .argv = &.{ "/bin/sh", "-c", "nohup \"$0\" \"$1\" >/dev/null 2>&1 </dev/null &", exe, arg },
            .stdin = .ignore,
            .stdout = .ignore,
            .stderr = .ignore,
            .pgid = 0,
        }) catch return;
        _ = child.wait(c.net.io) catch {};
    }
};
