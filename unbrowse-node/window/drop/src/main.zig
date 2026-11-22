//! unbrowse-drop: Drop, the node's spotlight, as a desktop panel. The node window starts it (src/spotlight.zig) and
//! it keeps running, hidden and warm, after the window closes. Routes are still mocked (mock.zig; step 5 calls the node).
//!
//!   unbrowse-drop [--open] [--demo] [--trace=FILE] [--notch] [--reduced-motion] [--empty-node] [--node-down]
//!              [--notify] [--keep-open]
//!   unbrowse-drop toggle | result | quit        (sent to the running one, for a desktop shortcut)
//!
//! One runs per desktop session: a second start exits at once. Linux: the panel is a frameless, see-through window
//! kept above others at the top centre of the screen the pointer is on. Ctrl+Space anywhere opens and closes it (a
//! key grab on X11); where that can't be had (Wayland, or another app holds the keys) the owner binds
//! `unbrowse-drop toggle` in the desktop's shortcut settings (§10 Q2). On dismiss, key focus goes back to the app
//! that had it, unless the owner dismissed Drop by clicking into another one. `--demo` plays every state on a
//! script; `--trace` (or UNB_DROP_TRACE) writes one JSON line per drawn frame for tools/check_trace.py.
const std = @import("std");
const builtin = @import("builtin");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const spec = @import("spec.zig");
const machine = @import("machine.zig");
const panel_mod = @import("panel.zig");
const linux = @import("linux.zig");
const focus = @import("focus.zig");
const demo = @import("demo.zig");
const Drop = machine.Drop;
const Panel = panel_mod.Panel;

extern "c" fn setenv(name: [*:0]const u8, value: [*:0]const u8, overwrite: c_int) c_int;
extern "c" fn fopen(path: [*:0]const u8, mode: [*:0]const u8) ?*anyopaque;
extern "c" fn fputs(s: [*:0]const u8, f: *anyopaque) c_int;
extern "c" fn fflush(f: *anyopaque) c_int;
extern "c" fn mkfifo(path: [*:0]const u8, mode: c_uint) c_int;
extern "c" fn open(path: [*:0]const u8, flags: c_int, ...) c_int;
extern "c" fn read(fd: c_int, buf: [*]u8, n: usize) isize;
extern "c" fn write(fd: c_int, buf: [*]const u8, n: usize) isize;
extern "c" fn close(fd: c_int) c_int;
extern "c" fn system(cmd: [*:0]const u8) c_int;
extern "c" fn exit(code: c_int) noreturn;

const O_RDWR = 2;
const O_WRONLY = 1;
const O_NONBLOCK = 0o4000;
/// How long the unseen warm-up map lasts (not a spec number: long enough for the first frame to be presented).
const warm_ms = 700;
/// How long after focus out Drop looks again (not a spec number: the hotkey's key press comes ~10 ms after its grab's
/// focus out on a loaded box, 2026-11-23). A click into another app dismisses this much later than the click.
const focus_settle_ms = 40;

pub const Host = struct {
    gpa: std.mem.Allocator,
    d: Drop,
    p: Panel,
    win: *nanoui.Window,
    w: f32,
    h: f32,
    opts: machine.Options = .{},
    see_through: bool = false,
    trace: ?*anyopaque = null,
    notify: bool = false,
    keep_open: bool = false,
    timer: c_uint = 0,
    idle_queued: bool = false,
    region_h: f32 = -1,
    fifo_fd: c_int = -1,
    fifo_path: [256:0]u8 = @splat(0),
    demo: ?demo.Player = null,
    /// Mapped unseen at start so the first hotkey doesn't pay for realizing the window and its GL context.
    warming: bool = false,
    warm_timer: c_uint = 0,
    /// What to do once warm: open (--open) or play the demo (--demo).
    after_warm: enum { nothing, open, demo } = .nothing,
    hotkey: linux.Hotkey = .{ .on_press = onHotkey, .ctx = null },
    /// The app that had key focus when Drop opened: it gets it back on dismiss (X11 id, 0 for none).
    prev_active: c_ulong = 0,
    /// The dismiss came from Drop losing focus: the owner clicked into another app, which keeps it.
    lost_focus: bool = false,
    /// Global hotkey presses so far, and their count when focus last went out (see onFocusOut).
    hotkeys: u32 = 0,
    focus_hotkeys: u32 = 0,
    focus_timer: c_uint = 0,

    /// The panel's clock (ms): the surface's, so events from outside line up with the frames.
    pub fn now(host: *Host) f64 {
        const start = if (host.win.surface) |s| s.start_time else 0;
        return (ui.clock.now() - start) * 1000 + host.p.time_offset;
    }

    /// An event from outside the panel's own keys: the hotkey, the demo, a notification.
    pub fn send(host: *Host, ev: machine.Event) void {
        host.endWarm(); // a hotkey during the warm-up: the real open starts from scratch
        host.mark("ev", @tagName(ev));
        host.d.event(ev, host.now());
        host.effects();
        host.win.redraw();
    }

    /// One trace line for something that isn't a frame: an event sent in, a demo caption.
    pub fn mark(host: *Host, key: []const u8, what: []const u8) void {
        const file = host.trace orelse return;
        var buf: [512]u8 = undefined;
        const line = std.fmt.bufPrintSentinel(&buf, "{{\"t\":{d:.2},\"{s}\":\"{s}\"}}\n", .{ host.now(), key, what }, 0) catch return;
        _ = fputs(line.ptr, file);
        _ = fflush(file);
    }

    /// Plays one drop-in unseen at start, then hides and starts the machine afresh: GTK realizes the window and
    /// its GL context, the compositor knows it, and the rows' fonts are loaded, before anyone presses the hotkey
    /// (else the first drop-in stalls for ~0.3–0.5 s on that).
    fn warm(host: *Host) void {
        const gw = host.win.gtkwindow orelse return;
        host.warming = true;
        host.mark("warm", "start");
        linux.ghost(gw, true);
        host.d.event(.hotkey, host.now());
        var out: [8]machine.Effect = undefined;
        _ = host.d.takeEffects(&out); // its .show: map unseen, and nothing else
        host.win.show();
        linux.skipCloseAnimation(gw);
        host.win.redraw();
        host.warm_timer = linux.timeout(warm_ms, onWarm, host);
    }

    /// Ends the warm-up: hidden, seen again, and the machine as if it had never opened.
    fn endWarm(host: *Host) void {
        if (!host.warming) return;
        host.warming = false;
        linux.cancel(host.warm_timer);
        host.warm_timer = 0;
        host.win.hide();
        if (host.win.gtkwindow) |gw| linux.ghost(gw, false);
        host.d.deinit();
        host.d = Drop.init(host.gpa, host.opts);
        host.mark("warm", "done");
    }

    fn onWarm(ctx: ?*anyopaque) callconv(.c) c_int {
        const host: *Host = @ptrCast(@alignCast(ctx));
        host.warm_timer = 0;
        host.endWarm();
        switch (host.after_warm) {
            .nothing => {},
            .open => host.send(.hotkey),
            .demo => {
                host.demo = demo.Player.init(host);
                host.demo.?.start();
            },
        }
        return 0;
    }

    fn onFrame(ctx: *anyopaque, f: panel_mod.Frame) void {
        const host: *Host = @ptrCast(@alignCast(ctx));
        if (host.trace) |file| {
            var buf: [512]u8 = undefined;
            const line = std.fmt.bufPrintSentinel(&buf, "{{\"t\":{d:.2},\"s\":{d},\"w\":{d:.2},\"h\":{d:.2},\"ink\":{d:.3},\"content\":{d:.3},\"caret\":{},\"visible\":{},\"thread\":\"{s}\",\"thread_alpha\":{d:.3},\"row0_dy\":{d:.2},\"row0_alpha\":{d:.3},\"rows\":{d},\"fade\":{d:.3}}}\n", .{ f.t, f.code, f.w, f.h, f.ink, f.content, f.caret, f.visible, @tagName(f.thread), f.thread_alpha, f.row0_dy, f.row0_alpha, f.rows, f.crossfade }, 0) catch return;
            _ = fputs(line.ptr, file);
            _ = fflush(file);
        }
        // Clicks reach Drop only on the panel's shape; elsewhere they go to what's under it.
        if (host.see_through and @abs(f.h - host.region_h) >= 1) {
            host.region_h = f.h;
            if (host.win.gtkwindow) |gw| linux.inputRegion(gw, .{ .x = @intFromFloat((host.w - f.w) / 2), .y = 0, .width = @intFromFloat(f.w), .height = @intFromFloat(@max(1, f.h)) });
        }
        if (host.d.n_effects > 0 and !host.idle_queued) {
            host.idle_queued = true;
            linux.idle(onIdle, host);
        }
    }

    fn onIdle(ctx: ?*anyopaque) callconv(.c) c_int {
        const host: *Host = @ptrCast(@alignCast(ctx));
        host.idle_queued = false;
        host.effects();
        return 0;
    }

    /// Carries out what the machine asked for: show, hide, notify, open, copy.
    fn effects(host: *Host) void {
        var out: [8]machine.Effect = undefined;
        for (host.d.takeEffects(&out)) |e| switch (e) {
            .show => host.show(),
            .hide => {
                host.win.hide();
                host.giveFocusBack();
                host.armTimer();
            },
            .notify => |s| {
                std.debug.print("drop: notification: {s}\n", .{s});
                if (host.notify) {
                    var buf: [256]u8 = undefined;
                    const cmd = std.fmt.bufPrintSentinel(&buf, "notify-send -a Drop '{s}' >/dev/null 2>&1 &", .{s}, 0) catch continue;
                    _ = system(cmd.ptr);
                }
            },
            .open_url => |u| std.debug.print("drop: open {s}\n", .{u}),
            .open_window => |id| std.debug.print("drop: open route {s} in the node window\n", .{id}),
            .copy => |s| nanoui.clipboard.writeText(s),
        };
    }

    fn show(host: *Host) void {
        linux.cancel(host.timer);
        host.timer = 0;
        const gw = host.win.gtkwindow orelse return;
        // Top centre of the screen the pointer is on (one panel at a time: it moves there).
        if (linux.pointerMonitor()) |m| {
            const x = m.x + @divFloor(m.width - @as(c_int, @intFromFloat(host.w)), 2);
            linux.move(gw, x, m.y);
        }
        host.region_h = -1;
        // Who had the keys, before Drop takes them (a hotkey during a dismiss keeps the first one's).
        const own = linux.xid(gw);
        const active = linux.activeWindow();
        if (active != 0 and active != own) host.prev_active = active;
        host.lost_focus = false;
        host.win.show();
        linux.present(gw, host.hotkey.time);
        host.hotkey.time = 0;
        host.win.redraw();
    }

    /// Dismissed by a key (Esc, the hotkey) or a finished run: the app that had the keys gets them back. Dismissed by
    /// a click into another app: that app has them already, and keeps them.
    fn giveFocusBack(host: *Host) void {
        const prev = focus.giveBackTo(host.prev_active, host.lost_focus);
        host.prev_active = 0;
        if (prev == 0) {
            host.mark("focus", "left");
            return;
        }
        const gw = host.win.gtkwindow orelse return;
        var buf: [32]u8 = undefined;
        const id = std.fmt.bufPrint(&buf, "0x{x}", .{prev}) catch "?";
        host.mark("focus", if (linux.activate(prev, linux.serverTime(gw))) id else "gone");
    }

    fn onHotkey(ctx: ?*anyopaque) void {
        const host: *Host = @ptrCast(@alignCast(ctx));
        host.hotkeys +%= 1;
        host.send(.hotkey);
    }

    /// While hidden, the mocked node's next answer is the only timer (§7: Drop itself holds none).
    fn armTimer(host: *Host) void {
        linux.cancel(host.timer);
        host.timer = 0;
        const due = host.d.nextDue() orelse return;
        const ms: u32 = @intFromFloat(@max(1, due - host.now()));
        host.timer = linux.timeout(ms, onTimer, host);
    }

    fn onTimer(ctx: ?*anyopaque) callconv(.c) c_int {
        const host: *Host = @ptrCast(@alignCast(ctx));
        host.timer = 0;
        host.d.tick(host.now());
        host.effects();
        if (!host.d.visible()) host.armTimer();
        return 0;
    }

    /// Focus out isn't always the owner leaving: the hotkey's own key grab reports focus out just before the
    /// key, with Drop still holding the keys. So Drop looks again a moment later: no hotkey since, and still not
    /// the active window, is the owner gone to another app.
    fn onFocusOut(_: *anyopaque, _: *anyopaque, ctx: ?*anyopaque) callconv(.c) c_int {
        const host: *Host = @ptrCast(@alignCast(ctx));
        if (host.keep_open or !host.d.visible() or host.d.phase == .dismissing) return 0;
        linux.cancel(host.focus_timer);
        host.focus_hotkeys = host.hotkeys;
        host.focus_timer = linux.timeout(focus_settle_ms, onFocusSettled, host);
        return 0;
    }

    fn onFocusSettled(ctx: ?*anyopaque) callconv(.c) c_int {
        const host: *Host = @ptrCast(@alignCast(ctx));
        host.focus_timer = 0;
        const gw = host.win.gtkwindow orelse return 0;
        if (!focus.ownerLeft(.{
            .hotkeys = host.hotkeys,
            .hotkeys_at_out = host.focus_hotkeys,
            .visible = host.d.visible(),
            .dismissing = host.d.phase == .dismissing,
            .active = linux.isActive(gw),
        })) return 0;
        host.lost_focus = true;
        host.send(.focus_lost);
        return 0;
    }

    fn onFifo(ctx: ?*anyopaque) callconv(.c) void {
        const host: *Host = @ptrCast(@alignCast(ctx));
        var buf: [256]u8 = undefined;
        const n = read(host.fifo_fd, &buf, buf.len);
        if (n <= 0) return;
        var it = std.mem.tokenizeAny(u8, buf[0..@intCast(n)], " \n");
        while (it.next()) |cmd| {
            if (std.mem.eql(u8, cmd, "toggle")) host.send(.hotkey);
            if (std.mem.eql(u8, cmd, "result")) host.send(.open_result);
            if (std.mem.eql(u8, cmd, "quit")) exit(0);
        }
    }
};

fn fifoPath(buf: *[256:0]u8, environ: anytype) [:0]const u8 {
    const dir = environ.get("XDG_RUNTIME_DIR") orelse "/tmp";
    return std.fmt.bufPrintSentinel(buf, "{s}/unbrowse-drop.ctl", .{dir}, 0) catch "/tmp/unbrowse-drop.ctl";
}

var the_host: Host = undefined;

pub fn main(init: std.process.Init) !void {
    const gpa = std.heap.smp_allocator;
    const args = try init.minimal.args.toSlice(init.arena.allocator());
    var opts: machine.Options = .{};
    var notch = false;
    var open_now = false;
    var demo_on = false;
    var trace_path: ?[]const u8 = null;
    var notify = false;
    var keep_open = false;
    var command: ?[]const u8 = null;
    for (args[1..]) |a| {
        if (std.mem.eql(u8, a, "--notch")) notch = true;
        if (std.mem.eql(u8, a, "--reduced-motion")) opts.reduced_motion = true;
        if (std.mem.eql(u8, a, "--empty-node")) opts.empty_node = true;
        if (std.mem.eql(u8, a, "--node-down")) opts.node_down = true;
        if (std.mem.eql(u8, a, "--open")) open_now = true;
        if (std.mem.eql(u8, a, "--demo")) demo_on = true;
        if (std.mem.eql(u8, a, "--notify")) notify = true;
        if (std.mem.eql(u8, a, "--keep-open")) keep_open = true;
        if (std.mem.startsWith(u8, a, "--trace=")) trace_path = a["--trace=".len..];
        if (a.len > 0 and a[0] != '-') command = a;
    }

    var pbuf: [256:0]u8 = @splat(0);
    const path = fifoPath(&pbuf, init.environ_map);
    if (trace_path == null) trace_path = init.environ_map.get("UNB_DROP_TRACE");

    // `unbrowse-drop toggle`: tell the running one, and exit.
    if (command) |cmd| {
        const fd = open(path.ptr, O_WRONLY | O_NONBLOCK);
        if (fd < 0) {
            std.debug.print("Drop isn't running ({s})\n", .{path});
            exit(1);
        }
        _ = write(fd, cmd.ptr, cmd.len);
        _ = write(fd, "\n", 1);
        _ = close(fd);
        return;
    }
    // One per session: the window starts Drop every time it opens. A pipe with a reader is a Drop running.
    {
        const fd = open(path.ptr, O_WRONLY | O_NONBLOCK);
        if (fd >= 0) {
            _ = close(fd);
            std.debug.print("drop: already running ({s})\n", .{path});
            return;
        }
    }

    // GTK 3 on X11 (Xwayland under a Wayland desktop): the only Linux toolkit path that lets Drop place its
    // own window at the top of the screen and keep it above (§8).
    if (builtin.os.tag == .linux) {
        _ = setenv("NANOUI_GTK", "3", 1);
        _ = setenv("GDK_BACKEND", "x11", 1);
    }

    const app = try nanoui.App.create(init, .{ .name = "Drop", .quit_on_last_window_closed = false });
    defer app.destroy();
    try linux.load();

    const mon = linux.pointerMonitor() orelse linux.Rect{ .width = 1280, .height = 800 };
    opts.screen_h = @floatFromInt(mon.height);
    the_host = .{ .gpa = gpa, .d = Drop.init(gpa, opts), .p = undefined, .win = undefined, .w = 0, .h = 0, .notify = notify, .keep_open = keep_open, .opts = opts };
    the_host.p = .{ .d = &the_host.d, .notch = notch, .hook = .{ .ctx = &the_host, .frame = Host.onFrame } };
    const size = panel_mod.windowSize(&the_host.d);
    the_host.w = size[0];
    the_host.h = size[1];
    the_host.win = try app.newWindow(.{
        .title = "Drop",
        .width = size[0],
        .height = size[1],
        .min_width = size[0],
        .min_height = size[1],
        .resizable = false,
        .theme = panel_mod.theme,
        .visible = false,
        .always_on_top = true,
        .x = @floatFromInt(mon.x + @divFloor(mon.width - @as(c_int, @intFromFloat(size[0])), 2)),
        .y = @floatFromInt(mon.y),
        .content = .{ .view = .init(&the_host.p, Panel.view) },
    });
    const gw = the_host.win.gtkwindow orelse return error.NoWindow;
    const gl_area: ?*anyopaque = if (the_host.win.surface) |s| (if (s.gl) @ptrCast(s.area) else null) else null;
    the_host.see_through = linux.prepare(gw, gl_area);
    if (!the_host.see_through) std.debug.print("drop: no compositor here: the window's margin shows opaque\n", .{});
    linux.onFocusOut(gw, &the_host, Host.onFocusOut);

    if (trace_path) |tp| {
        var tb: [512]u8 = undefined;
        const z = try std.fmt.bufPrintSentinel(&tb, "{s}", .{tp}, 0);
        the_host.trace = fopen(z.ptr, "w");
    }

    // The control pipe a desktop shortcut writes to (`unbrowse-drop toggle`).
    @memcpy(the_host.fifo_path[0..path.len], path);
    _ = mkfifo(path.ptr, 0o600);
    the_host.fifo_fd = open(path.ptr, O_RDWR | O_NONBLOCK);
    if (the_host.fifo_fd >= 0) _ = try nanoui.fdwatch.readable(the_host.fifo_fd, &the_host, Host.onFifo);

    the_host.hotkey.ctx = &the_host;
    switch (the_host.hotkey.grab()) {
        .grabbed => std.debug.print("drop: ready. Ctrl+Space opens Drop.\n", .{}),
        .taken => std.debug.print("drop: ready. Another app holds Ctrl+Space: bind `unbrowse-drop toggle` in the desktop's shortcut settings.\n", .{}),
        .no_x11 => std.debug.print("drop: ready. No global hotkey here: bind `unbrowse-drop toggle` in the desktop's shortcut settings.\n", .{}),
    }
    the_host.after_warm = if (demo_on) .demo else if (open_now) .open else .nothing;
    the_host.warm();
    try app.run();
}
