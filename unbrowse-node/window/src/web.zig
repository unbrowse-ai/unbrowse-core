//! The window as a page: the node's web window (app/ui) in nanoui's webview,
//! talking to the node through the same SDK it uses in a browser. The page's
//! `fetch` for /owner/* comes here over the bridge instead of the network
//! (app/ui/src/core.ts), and this side sends it on with the owner's token, as
//! the native screens do: the token never reaches the page, and no key or
//! proxy is needed.
const std = @import("std");
const nanoui = @import("nanoui");
const api = @import("api.zig");
const door = @import("door.zig");

/// A request's answer, under the id the page gave it. A picture comes back in
/// base64; status 0 means the node couldn't be reached.
pub const Reply = nanoui.Event("owner_reply", struct { id: u32, status: u16, body: []const u8, base64: bool });

/// One of the node's events as it came, or the line to it coming up (`open`)
/// or dropping (`closed`).
pub const NodeEvent = nanoui.Event("owner_event", struct { name: []const u8, data: []const u8 });

/// What pages call, as `Owner.request(...)` and `Owner.connected()`.
pub const Owner = struct {
    net: *api.Net,
    gpa: std.mem.Allocator,
    /// The origin of the page the app loaded (`nanoui://localhost`, or the
    /// `--web=<url>`'s): a document from anywhere else gets nothing here.
    origin: []const u8,
    window: ?*nanoui.Window = null,
    up: std.atomic.Value(bool) = .init(false),

    /// Whether the line to the node's events is up now: a page that loads
    /// after it opened missed the `open`.
    pub fn connected(self: *Owner) bool {
        return self.up.load(.acquire);
    }

    /// One request to the node's owner door, answered later with
    /// `owner_reply` under `id`: a command can take minutes (a call that heals
    /// by walking the site again), and the main thread must not wait on it.
    /// Only the page the app loaded is answered, and only with the commands
    /// it sends and its walks' pictures (door.zig); a command that hands it a
    /// secret waits on the owner's yes in a native dialog the page can't press.
    pub fn request(self: *Owner, call: *nanoui.Call, id: u32, method: []const u8, path: []const u8, body: []const u8) !void {
        if (!door.isOurs(self.origin, pageUrl(call.window))) return error.NotTheOwnerDoor;
        switch (door.judge(method, path)) {
            .refuse => return error.NotTheOwnerDoor,
            .send => {},
            .ask => |question| {
                const answer = nanoui.dialog.message(.{ .title = question, .kind = .warning, .buttons = &.{ "Cancel", "Allow" } });
                if (answer.button != 1) return error.RefusedByOwner;
            },
        }
        const post = std.mem.eql(u8, method, "POST");
        const job = try self.gpa.create(Job);
        errdefer self.gpa.destroy(job);
        job.* = .{ .owner = self, .window = call.window, .id = id, .post = post, .arena = .init(self.gpa) };
        const a = job.arena.allocator();
        job.path = try a.dupe(u8, path);
        job.body = try a.dupe(u8, body);
        const t = std.Thread.spawn(.{ .stack_size = 1 << 20 }, Job.run, .{job}) catch |e| {
            job.arena.deinit();
            return e;
        };
        t.detach();
    }
};

/// The address of the document the window shows now ("" when none). Read on
/// the main thread, where a page's call arrives.
fn pageUrl(window: *nanoui.Window) []const u8 {
    const objc = nanoui.objc;
    const page = window.page orelse return "";
    const url = objc.msg(?objc.Object, page.webview, "URL", .{}) orelse return "";
    return objc.fromNSString(objc.msg(?objc.Object, url, "absoluteString", .{}));
}

const Job = struct {
    owner: *Owner,
    window: *nanoui.Window,
    id: u32,
    post: bool,
    path: []const u8 = "",
    body: []const u8 = "",
    arena: std.heap.ArenaAllocator,

    fn run(job: *Job) void {
        const gpa = job.owner.gpa;
        defer {
            job.arena.deinit();
            gpa.destroy(job);
        }
        const a = job.arena.allocator();
        const net = job.owner.net;
        if (job.post) {
            const r = net.post(a, job.path["/owner/".len..], job.body);
            Reply.emit(job.window, .{ .id = job.id, .status = r.status, .body = r.body, .base64 = false });
        } else {
            // A GET is a walk's picture: bytes, carried as base64.
            const r = net.get(a, job.path);
            const enc = std.base64.standard.Encoder;
            const text = a.alloc(u8, enc.calcSize(r.body.len)) catch return Reply.emit(job.window, .{ .id = job.id, .status = 0, .body = "", .base64 = false });
            Reply.emit(job.window, .{ .id = job.id, .status = r.status, .body = enc.encode(text, r.body), .base64 = true });
        }
    }
};

/// Passes the node's events on to the page, forever, on a thread of its own.
pub fn listen(owner: *Owner) !void {
    const t = try std.Thread.spawn(.{ .stack_size = 1 << 20 }, api.Net.events, .{ owner.net, @as(*anyopaque, owner), onEvent });
    t.detach();
}

fn onEvent(ctx: *anyopaque, name: []const u8, data: []const u8) void {
    const owner: *Owner = @ptrCast(@alignCast(ctx));
    if (std.mem.eql(u8, name, "open")) owner.up.store(true, .release);
    if (std.mem.eql(u8, name, "closed")) owner.up.store(false, .release);
    if (owner.window) |w| NodeEvent.emit(w, .{ .name = name, .data = data });
}

/// The built web window, read from `dir` into memory: every file, served to
/// the page at its path under `nanoui://localhost/`.
pub fn assets(gpa: std.mem.Allocator, io: std.Io, dir_path: []const u8) ![]nanoui.Asset {
    var dir = try std.Io.Dir.cwd().openDir(io, dir_path, .{ .iterate = true });
    defer dir.close(io);
    var walker = try dir.walk(gpa);
    defer walker.deinit();
    var list: std.ArrayList(nanoui.Asset) = .empty;
    while (try walker.next(io)) |entry| {
        if (entry.kind != .file) continue;
        const data = try dir.readFileAlloc(io, entry.path, gpa, .limited(64 << 20));
        const path = try std.fmt.allocPrint(gpa, "/{s}", .{entry.path});
        try list.append(gpa, .{ .path = path, .data = data, .mime = mimeOf(path) });
    }
    return list.toOwnedSlice(gpa);
}

/// Types nanoui's own table leaves out; the rest it knows.
fn mimeOf(path: []const u8) ?[]const u8 {
    const ext = std.fs.path.extension(path);
    if (std.ascii.eqlIgnoreCase(ext, ".woff")) return "font/woff";
    if (std.ascii.eqlIgnoreCase(ext, ".ico")) return "image/x-icon";
    if (std.ascii.eqlIgnoreCase(ext, ".jpeg")) return "image/jpeg";
    return null;
}
