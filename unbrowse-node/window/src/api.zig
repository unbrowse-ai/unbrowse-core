//! The window's line to the node on 127.0.0.1: owner commands as
//! `POST /owner/<command>`, live events from `GET /owner/events`, and the
//! node started when nothing answers. Everything here runs on background
//! threads; nothing is printed of the owner's token or of any answer.
const std = @import("std");

/// What the window says of an answer it couldn't read, wherever it meets one.
pub const unread_text = "The node's answer couldn't be read.";

pub const Reply = struct {
    /// 0 when the node could not be reached, or its answer couldn't be read.
    status: u16,
    body: []u8,
    /// Status 0 with the node reached: it took the request and something went wrong after. Says nothing of the line.
    unread: bool = false,

    /// A reply the window makes up itself, its text copied into `a`: every body is wiped once read
    /// (`store.Job.done`), so none may be a string literal, which lives in read-only memory.
    pub fn said(a: std.mem.Allocator, status: u16, text: []const u8) Reply {
        return .{ .status = status, .body = a.dupe(u8, text) catch &.{} };
    }
};

/// How a try at the node's event line ended.
pub const Line = enum {
    /// It opened, and has dropped.
    ended,
    /// Something answered and turned the window away: a token from before a restart, most often. A node is up there, and
    /// another started now would only fight it for the port.
    refused,
    unreached,

    pub fn startsNode(l: Line) bool {
        return l == .unreached;
    }
};

pub const Net = struct {
    gpa: std.mem.Allocator,
    io: std.Io,
    client: std.http.Client,
    /// ~/.unbrowse
    dir: []const u8,
    /// Where `unbrowse-node` is looked for first: beside this program.
    exe_dir: []const u8,
    port: std.atomic.Value(u16) = .init(7788),
    /// When the node was last started from here (seconds), so a node that is
    /// slow to come up is not started twice.
    spawned_at: std.atomic.Value(i64) = .init(0),
    /// Whether the node the window reached was one it found running, not
    /// one it started: a service's or a terminal's. Whoever started it brings
    /// it back when it goes; a node started here then would take its port.
    found: std.atomic.Value(bool) = .init(false),
    /// When nothing first answered since the node was last reached (seconds;
    /// 0 while it answers).
    down_since: std.atomic.Value(i64) = .init(0),

    /// `gpa` serves the jobs' threads and the HTTP client; `arena` holds what lives as long as the window (the paths).
    pub fn init(n: *Net, gpa: std.mem.Allocator, arena: std.mem.Allocator, io: std.Io, home: []const u8, exe_dir: []const u8) !void {
        n.* = .{
            .gpa = gpa,
            .io = io,
            .client = .{ .allocator = gpa, .io = io },
            .dir = try std.fs.path.join(arena, &.{ home, ".unbrowse" }),
            .exe_dir = exe_dir,
        };
        n.readPort();
    }

    /// The port from ~/.unbrowse/settings.json (`api_port`), else 7788.
    pub fn readPort(n: *Net) void {
        var buf: [512]u8 = undefined;
        const path = std.fmt.bufPrint(&buf, "{s}/settings.json", .{n.dir}) catch return;
        const bytes = std.Io.Dir.cwd().readFileAlloc(n.io, path, n.gpa, .limited(1 << 20)) catch return;
        defer n.gpa.free(bytes);
        const S = struct { api_port: u16 = 7788 };
        const parsed = std.json.parseFromSlice(S, n.gpa, bytes, .{ .ignore_unknown_fields = true }) catch return;
        defer parsed.deinit();
        n.port.store(parsed.value.api_port, .release);
    }

    /// "Bearer <token>" into `buf`, read fresh each time: the node writes a new
    /// token every start.
    fn bearer(n: *Net, buf: []u8) ?[]const u8 {
        var pbuf: [512]u8 = undefined;
        const path = std.fmt.bufPrint(&pbuf, "{s}/owner.token", .{n.dir}) catch return null;
        var tbuf: [256]u8 = undefined;
        const raw = std.Io.Dir.cwd().readFile(n.io, path, &tbuf) catch return null;
        const token = std.mem.trim(u8, raw, " \r\n\t");
        defer std.crypto.secureZero(u8, &tbuf);
        if (token.len == 0) return null;
        return std.fmt.bufPrint(buf, "Bearer {s}", .{token}) catch null;
    }

    fn url(n: *Net, buf: []u8, path: []const u8) []const u8 {
        return std.fmt.bufPrint(buf, "http://127.0.0.1:{d}{s}", .{ n.port.load(.acquire), path }) catch "";
    }

    /// One owner command; the body is the reply's (owned by `a`). A node that
    /// isn't running is started, and the command tried again while it comes up.
    pub fn post(n: *Net, a: std.mem.Allocator, cmd: []const u8, body: []const u8) Reply {
        var tries: u32 = 0;
        while (true) : (tries += 1) {
            const r = n.postOnce(a, cmd, body) catch |e| switch (e) {
                error.Unreachable => {
                    if (tries >= 40) return .said(a, 0, "Can't reach the node on this machine.");
                    if (tries == 0) n.readPort();
                    n.startNode();
                    n.io.sleep(.fromMilliseconds(250), .awake) catch {};
                    continue;
                },
                error.Failed => {
                    var r: Reply = .said(a, 0, unread_text);
                    r.unread = true;
                    return r;
                },
            };
            n.up();
            return r;
        }
    }

    fn postOnce(n: *Net, a: std.mem.Allocator, cmd: []const u8, body: []const u8) error{ Unreachable, Failed }!Reply {
        var ubuf: [256]u8 = undefined;
        var pbuf: [128]u8 = undefined;
        const path = std.fmt.bufPrint(&pbuf, "/owner/{s}", .{cmd}) catch return error.Failed;
        var abuf: [300]u8 = undefined;
        defer std.crypto.secureZero(u8, &abuf);
        const auth = n.bearer(&abuf) orelse return error.Unreachable;
        var out: std.Io.Writer.Allocating = .init(a);
        const res = n.client.fetch(.{
            .location = .{ .url = n.url(&ubuf, path) },
            .method = .POST,
            .payload = body,
            .response_writer = &out.writer,
            .headers = .{ .content_type = .{ .override = "application/json" }, .authorization = .{ .override = auth } },
        }) catch |e| return if (retryable(e)) error.Unreachable else error.Failed;
        return .{ .status = @intFromEnum(res.status), .body = out.written() };
    }

    /// A GET of `path` (a walk's picture): its body owned by `a`. Never starts
    /// the node; status 0 when it can't be reached.
    pub fn get(n: *Net, a: std.mem.Allocator, path: []const u8) Reply {
        var ubuf: [256]u8 = undefined;
        var abuf: [300]u8 = undefined;
        defer std.crypto.secureZero(u8, &abuf);
        const auth = n.bearer(&abuf) orelse return .{ .status = 0, .body = &.{} };
        var out: std.Io.Writer.Allocating = .init(a);
        const res = n.client.fetch(.{
            .location = .{ .url = n.url(&ubuf, path) },
            .method = .GET,
            .response_writer = &out.writer,
            .headers = .{ .authorization = .{ .override = auth } },
        }) catch return .{ .status = 0, .body = &.{} };
        return .{ .status = @intFromEnum(res.status), .body = out.written() };
    }

    /// The node answered: it is up, and, if the window never started one,
    /// it is one the window found running.
    pub fn up(n: *Net) void {
        n.down_since.store(0, .release);
        if (n.spawned_at.load(.acquire) == 0) n.found.store(true, .release);
    }

    /// Starts `unbrowse-node` (beside this program, else on PATH) detached:
    /// it outlives the window. At most once every ten seconds, never for a
    /// node the window found running, and only once nothing has answered for
    /// a few seconds (`mayStart`).
    pub fn startNode(n: *Net) void {
        const now = std.Io.Clock.real.now(n.io).toSeconds();
        _ = n.down_since.cmpxchgStrong(0, now, .acq_rel, .acquire);
        if (!mayStart(n.found.load(.acquire), now - n.down_since.load(.acquire))) return;
        const last = n.spawned_at.load(.acquire);
        if (now - last < 10) return;
        if (n.spawned_at.cmpxchgStrong(last, now, .acq_rel, .acquire) != null) return;
        const windows = @import("builtin").os.tag == .windows;
        const name = if (windows) "unbrowse-node.exe" else "unbrowse-node";
        var buf: [1024]u8 = undefined;
        const beside = std.fmt.bufPrint(&buf, "{s}/{s}", .{ n.exe_dir, name }) catch return;
        const exe = if (std.Io.Dir.cwd().access(n.io, beside, .{}) catch null) |_| beside else name;
        var lbuf: [600]u8 = undefined;
        const log = std.fmt.bufPrint(&lbuf, "{s}/node.log", .{n.dir}) catch return;
        if (windows) {
            // A child outlives its parent on Windows; it runs without a console window, this run's output in node.log.
            std.Io.Dir.cwd().createDirPath(n.io, n.dir) catch {};
            const f = std.Io.Dir.cwd().createFile(n.io, log, .{}) catch return;
            defer f.close(n.io);
            _ = std.process.spawn(n.io, .{ .argv = &.{exe}, .stdin = .ignore, .stdout = .{ .file = f }, .stderr = .{ .file = f }, .create_no_window = true }) catch return;
            return;
        }
        // The shell starts it in the background and exits at once: the node
        // is the system's child then, not this window's.
        var child = std.process.spawn(n.io, .{
            .argv = &.{ "/bin/sh", "-c", "nohup \"$0\" >>\"$1\" 2>&1 </dev/null &", exe, log },
            .stdin = .ignore,
            .stdout = .ignore,
            .stderr = .ignore,
            .pgid = 0,
        }) catch return;
        _ = child.wait(n.io) catch {};
    }

    /// Server-sent events, forever: `on(name, data)` for each, `on("open", "")`
    /// once connected and `on("closed", "")` when the line drops. Reconnects
    /// with backoff, starting the node if it isn't up.
    pub fn events(n: *Net, ctx: *anyopaque, on: *const fn (ctx: *anyopaque, name: []const u8, data: []const u8) void) void {
        var backoff: i64 = 250;
        while (true) {
            n.readPort();
            const line = n.stream(ctx, on) catch Line.unreached;
            if (line == .ended) {
                on(ctx, "closed", "");
                backoff = 250;
            }
            if (line.startsNode()) n.startNode();
            n.io.sleep(.fromMilliseconds(backoff), .awake) catch {};
            backoff = @min(backoff * 2, 5000);
        }
    }

    fn stream(n: *Net, ctx: *anyopaque, on: *const fn (ctx: *anyopaque, name: []const u8, data: []const u8) void) !Line {
        var ubuf: [256]u8 = undefined;
        var abuf: [300]u8 = undefined;
        defer std.crypto.secureZero(u8, &abuf);
        const auth = n.bearer(&abuf) orelse return .unreached;
        const uri = try std.Uri.parse(n.url(&ubuf, "/owner/events"));
        var req = try n.client.request(.GET, uri, .{
            .keep_alive = false,
            .redirect_behavior = .unhandled,
            .headers = .{ .authorization = .{ .override = auth }, .accept_encoding = .omit },
            .extra_headers = &.{.{ .name = "accept", .value = "text/event-stream" }},
        });
        defer req.deinit();
        try req.sendBodiless();
        var response = try req.receiveHead(&.{});
        if (response.head.status != .ok) return .refused;
        n.up();
        on(ctx, "open", "");
        var tbuf: [64 * 1024]u8 = undefined;
        const r = response.reader(&tbuf);
        var name: [64]u8 = undefined;
        var name_len: usize = 0;
        var data: std.ArrayList(u8) = .empty;
        defer data.deinit(n.gpa);
        while (true) {
            const raw = (r.takeDelimiter('\n') catch break) orelse break;
            const line = std.mem.trimEnd(u8, raw, "\r");
            if (line.len == 0) {
                if (data.items.len > 0 or name_len > 0) on(ctx, if (name_len > 0) name[0..name_len] else "message", data.items);
                data.clearRetainingCapacity();
                name_len = 0;
            } else if (line[0] == ':') {
                // A keep-alive comment.
            } else if (field(line, "event")) |v| {
                name_len = @min(v.len, name.len);
                @memcpy(name[0..name_len], v[0..name_len]);
            } else if (field(line, "data")) |v| {
                if (data.items.len > 0) data.append(n.gpa, '\n') catch {};
                data.appendSlice(n.gpa, v) catch {};
            }
        }
        return .ended;
    }
};

/// How long nothing must answer before the window starts a node: a service
/// restarting its node has it back within that.
pub const grace_s: i64 = 3;

/// Whether the window may start a node, nothing having answered for
/// `down_for_s`: never when the node it reached was one it found running (a
/// service's or a terminal's; whoever started it brings it back, and a second
/// node would take its port), and only after `grace_s`.
pub fn mayStart(found: bool, down_for_s: i64) bool {
    return !found and down_for_s >= grace_s;
}

/// Whether a failed command may be sent again. Only a refused connection is retried: a command that reached the node
/// (a faucet, a payment) must never run twice.
pub fn retryable(e: anyerror) bool {
    return e == error.ConnectionRefused;
}

fn field(line: []const u8, comptime name: []const u8) ?[]const u8 {
    if (!std.mem.startsWith(u8, line, name ++ ":")) return null;
    const v = line[name.len + 1 ..];
    return if (v.len > 0 and v[0] == ' ') v[1..] else v;
}

/// The message in a node's error answer, `{"error":"…"}`, else the body.
pub fn errorText(a: std.mem.Allocator, r: Reply) []const u8 {
    if (r.status == 0) return r.body;
    const E = struct { @"error": []const u8 = "" };
    if (std.json.parseFromSliceLeaky(E, a, r.body, .{ .ignore_unknown_fields = true, .allocate = .alloc_always })) |e| {
        if (e.@"error".len > 0) return e.@"error";
    } else |_| {}
    if (r.body.len > 0) return r.body;
    return std.fmt.allocPrint(a, "The node answered {d}.", .{r.status}) catch "The node refused.";
}

test "a node that turned the window away is never joined by a second" {
    try std.testing.expect(!Line.refused.startsNode());
    try std.testing.expect(!Line.ended.startsNode());
    try std.testing.expect(Line.unreached.startsNode());
}

test "a node the window found running is never started by it" {
    // The window found a node up (a systemd service's), and it went away (`systemctl restart`): the service brings
    // it back. A node started here would take its port, and the service's would crash-loop on "Address in use".
    try std.testing.expect(!mayStart(true, 0));
    try std.testing.expect(!mayStart(true, 3600));
    // Nothing was running when the window came up: it starts one, once nothing has answered for a few seconds.
    try std.testing.expect(!mayStart(false, 0));
    try std.testing.expect(!mayStart(false, grace_s - 1));
    try std.testing.expect(mayStart(false, grace_s));

    var n: Net = undefined;
    n.spawned_at = .init(0);
    n.found = .init(false);
    n.down_since = .init(5);
    n.up();
    try std.testing.expect(n.found.load(.acquire));
    try std.testing.expectEqual(@as(i64, 0), n.down_since.load(.acquire));
    // A node the window started itself is its own to start again.
    n.found = .init(false);
    n.spawned_at = .init(100);
    n.up();
    try std.testing.expect(!n.found.load(.acquire));
}

test "only a refused connection is sent again: a command that reached the node never runs twice" {
    try std.testing.expect(retryable(error.ConnectionRefused));
    try std.testing.expect(!retryable(error.ConnectionResetByPeer));
    try std.testing.expect(!retryable(error.ConnectionTimedOut));
    try std.testing.expect(!retryable(error.EndOfStream));
}

test "a reply the window makes up is its own to wipe" {
    var arena: std.heap.ArenaAllocator = .init(std.testing.allocator);
    defer arena.deinit();
    const r: Reply = .said(arena.allocator(), 0, "Can't reach the node on this machine.");
    // What Job.done does to every reply: a string literal here would fault.
    std.crypto.secureZero(u8, r.body);
    try std.testing.expect(std.mem.allEqual(u8, r.body, 0));
}

test "sse fields" {
    try std.testing.expectEqualStrings("eye", field("event: eye", "event").?);
    try std.testing.expectEqualStrings("{}", field("data:{}", "data").?);
    try std.testing.expect(field("id: 1", "data") == null);
}
