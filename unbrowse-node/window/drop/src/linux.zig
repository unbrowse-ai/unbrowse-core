//! What nanoui 0.6.4 doesn't do on Linux and Drop needs (ux-spec §8), done against GTK 3 / GDK / GLib directly
//! (loaded with dlsym, as nanoui loads them): a frameless see-through window kept above others and off the
//! taskbar, the screen under the pointer, a key-focus-lost signal, one-shot timers for the mocked node, and, through
//! Xlib, the global hotkey (a passive key grab on the root window) and handing key focus back to the app that had it.
//! Runs on X11, or on Wayland through Xwayland (main.zig asks GTK for x11): GTK 4 and native Wayland don't let an
//! app place its own window.
const std = @import("std");

pub const Rect = extern struct { x: c_int = 0, y: c_int = 0, width: c_int = 0, height: c_int = 0 };

const Api = struct {
    gtk_window_set_decorated: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_widget_set_app_paintable: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_widget_get_screen: *const fn (*anyopaque) callconv(.c) ?*anyopaque,
    gtk_widget_set_visual: *const fn (*anyopaque, ?*anyopaque) callconv(.c) void,
    gtk_window_set_skip_taskbar_hint: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_window_set_skip_pager_hint: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_window_set_type_hint: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_window_move: *const fn (*anyopaque, c_int, c_int) callconv(.c) void,
    gtk_window_set_keep_above: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_window_present_with_time: *const fn (*anyopaque, u32) callconv(.c) void,
    gtk_widget_input_shape_combine_region: *const fn (*anyopaque, ?*anyopaque) callconv(.c) void,
    gdk_screen_get_rgba_visual: *const fn (*anyopaque) callconv(.c) ?*anyopaque,
    gdk_screen_is_composited: *const fn (*anyopaque) callconv(.c) c_int,
    gdk_display_get_default: *const fn () callconv(.c) ?*anyopaque,
    gdk_display_get_default_seat: *const fn (*anyopaque) callconv(.c) ?*anyopaque,
    gdk_seat_get_pointer: *const fn (*anyopaque) callconv(.c) ?*anyopaque,
    gdk_device_get_position: *const fn (*anyopaque, ?*?*anyopaque, *c_int, *c_int) callconv(.c) void,
    gdk_display_get_monitor_at_point: *const fn (*anyopaque, c_int, c_int) callconv(.c) ?*anyopaque,
    gdk_monitor_get_geometry: *const fn (*anyopaque, *Rect) callconv(.c) void,
    gdk_x11_get_server_time: ?*const fn (*anyopaque) callconv(.c) u32 = null,
    gtk_widget_get_window: *const fn (*anyopaque) callconv(.c) ?*anyopaque,
    cairo_region_create_rectangle: *const fn (*const Rect) callconv(.c) ?*anyopaque,
    cairo_region_destroy: *const fn (*anyopaque) callconv(.c) void,
    g_signal_connect_data: *const fn (*anyopaque, [*:0]const u8, *const anyopaque, ?*anyopaque, ?*anyopaque, c_int) callconv(.c) c_ulong,
    g_timeout_add: *const fn (c_uint, *const fn (?*anyopaque) callconv(.c) c_int, ?*anyopaque) callconv(.c) c_uint,
    g_idle_add: *const fn (*const fn (?*anyopaque) callconv(.c) c_int, ?*anyopaque) callconv(.c) c_uint,
    g_source_remove: *const fn (c_uint) callconv(.c) c_int,
    gtk_gl_area_set_has_alpha: ?*const fn (*anyopaque, c_int) callconv(.c) void = null,
    gtk_widget_set_opacity: *const fn (*anyopaque, f64) callconv(.c) void,
    gtk_window_set_accept_focus: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_window_set_focus_on_map: *const fn (*anyopaque, c_int) callconv(.c) void,
    gtk_window_is_active: *const fn (*anyopaque) callconv(.c) c_int,
    gdk_window_add_filter: *const fn (?*anyopaque, *const FilterFn, ?*anyopaque) callconv(.c) void,
    gdk_x11_display_get_xdisplay: ?*const fn (*anyopaque) callconv(.c) ?*anyopaque = null,
    gdk_x11_window_get_xid: ?*const fn (*anyopaque) callconv(.c) c_ulong = null,
    gdk_x11_display_error_trap_push: ?*const fn (*anyopaque) callconv(.c) void = null,
    gdk_x11_display_error_trap_pop: ?*const fn (*anyopaque) callconv(.c) c_int = null,
};

/// GdkFilterFunc: (GdkXEvent *, GdkEvent *, gpointer) -> GdkFilterReturn (0 continue, 1 translate, 2 remove).
pub const FilterFn = fn (?*anyopaque, ?*anyopaque, ?*anyopaque) callconv(.c) c_int;

/// Xlib, loaded when GDK runs on X11: the hotkey and the window-manager requests GTK 3 has no call for.
const X = struct {
    XInternAtom: *const fn (*anyopaque, [*:0]const u8, c_int) callconv(.c) c_ulong,
    XGetWindowProperty: *const fn (*anyopaque, c_ulong, c_ulong, c_long, c_long, c_int, c_ulong, *c_ulong, *c_int, *c_ulong, *c_ulong, *?[*]u8) callconv(.c) c_int,
    XFree: *const fn (?*anyopaque) callconv(.c) c_int,
    XSendEvent: *const fn (*anyopaque, c_ulong, c_int, c_long, *anyopaque) callconv(.c) c_int,
    XChangeProperty: *const fn (*anyopaque, c_ulong, c_ulong, c_ulong, c_int, c_int, [*]const u8, c_int) callconv(.c) c_int,
    XGrabKey: *const fn (*anyopaque, c_int, c_uint, c_ulong, c_int, c_int, c_int) callconv(.c) c_int,
    XUngrabKey: *const fn (*anyopaque, c_int, c_uint, c_ulong) callconv(.c) c_int,
    XKeysymToKeycode: *const fn (*anyopaque, c_ulong) callconv(.c) u8,
    XDefaultRootWindow: *const fn (*anyopaque) callconv(.c) c_ulong,
    XFlush: *const fn (*anyopaque) callconv(.c) c_int,
    XSync: *const fn (*anyopaque, c_int) callconv(.c) c_int,
    XkbSetDetectableAutoRepeat: *const fn (*anyopaque, c_int, ?*c_int) callconv(.c) c_int,
};
var xl: X = undefined;
var x_loaded = false;

pub var api: Api = undefined;
var loaded = false;

pub fn load() !void {
    if (loaded) return;
    const libs = [_][:0]const u8{ "libgtk-3.so.0", "libgdk-3.so.0", "libcairo.so.2", "libgobject-2.0.so.0", "libglib-2.0.so.0" };
    var handles: [libs.len]*anyopaque = undefined;
    for (libs, 0..) |l, i| handles[i] = std.c.dlopen(l, .{ .NOW = true, .GLOBAL = true }) orelse return error.LibraryMissing;
    inline for (@typeInfo(Api).@"struct".field_names) |name| {
        var sym: ?*anyopaque = null;
        for (handles) |h| {
            sym = std.c.dlsym(h, name);
            if (sym != null) break;
        }
        if (sym) |s| {
            @field(api, name) = @ptrCast(@alignCast(s));
        } else if (@typeInfo(@FieldType(Api, name)) == .optional) {
            @field(api, name) = null;
        } else {
            std.log.err("drop: {s} missing", .{name});
            return error.SymbolMissing;
        }
    }
    loaded = true;
    loadX() catch |e| std.log.warn("drop: no Xlib ({s}): no global hotkey, focus goes back as the desktop decides", .{@errorName(e)});
}

fn loadX() !void {
    if (api.gdk_x11_display_get_xdisplay == null or api.gdk_x11_window_get_xid == null) return error.NotX11;
    const h = std.c.dlopen("libX11.so.6", .{ .NOW = true, .GLOBAL = true }) orelse return error.LibraryMissing;
    inline for (@typeInfo(X).@"struct".field_names) |name| {
        const sym = std.c.dlsym(h, name) orelse return error.SymbolMissing;
        @field(xl, name) = @ptrCast(@alignCast(sym));
    }
    x_loaded = true;
}

/// The X display GDK talks to, when it runs on X11.
fn xdisplay() ?*anyopaque {
    if (!x_loaded) return null;
    const display = api.gdk_display_get_default() orelse return null;
    return api.gdk_x11_display_get_xdisplay.?(display);
}

/// The X window id of a GTK window (0 before it is realized, or off X11).
pub fn xid(win: *anyopaque) c_ulong {
    if (!x_loaded) return 0;
    const gw = api.gtk_widget_get_window(win) orelse return 0;
    return api.gdk_x11_window_get_xid.?(gw);
}

// X11 constants (X.h).
const key_press = 2;
const key_release = 3;
const control_mask: c_uint = 1 << 2;
const lock_mask: c_uint = 1 << 1;
const mod2_mask: c_uint = 1 << 4; // Num Lock on most layouts
const grab_mode_async = 1;
const xa_cardinal: c_ulong = 6;
const xa_window: c_ulong = 33;
const prop_mode_replace = 0;
const client_message = 33;
const substructure_notify: c_long = 1 << 19;
const substructure_redirect: c_long = 1 << 20;

/// XKeyEvent's head, as Xlib lays it out on LP64 (the only Linux ABI Drop builds for).
const KeyEvent = extern struct {
    type: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: ?*anyopaque,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
};

const ClientMessage = extern struct {
    type: c_int = client_message,
    serial: c_ulong = 0,
    send_event: c_int = 1,
    display: ?*anyopaque = null,
    window: c_ulong,
    message_type: c_ulong,
    format: c_int = 32,
    data: [5]c_long,
    // XEvent is 24 longs; XSendEvent reads that many.
    pad: [24 - 12]c_long = @splat(0),
};

/// The global hotkey: Ctrl+Space grabbed on the root window, whatever app has the keys.
pub const Hotkey = struct {
    keycode: c_int = 0,
    down: bool = false,
    /// The X server time of the last press: the window manager lets a window take focus with the time of the
    /// key that asked for it.
    time: u32 = 0,
    on_press: *const fn (?*anyopaque) void,
    ctx: ?*anyopaque,

    pub const Grab = enum { grabbed, taken, no_x11 };

    /// Grabs Ctrl+Space (with Caps Lock and Num Lock on or off). `taken`: another app holds it (an input-method
    /// switcher, the desktop's own shortcut), so the owner binds `unbrowse-drop toggle` instead (ux-spec §10 Q2).
    pub fn grab(h: *Hotkey) Grab {
        const dpy = xdisplay() orelse return .no_x11;
        const display = api.gdk_display_get_default() orelse return .no_x11;
        const root = xl.XDefaultRootWindow(dpy);
        h.keycode = xl.XKeysymToKeycode(dpy, 0x20); // XK_space
        if (h.keycode == 0) return .no_x11;
        // Held keys repeat as presses alone, so holding the hotkey doesn't flicker the panel.
        _ = xl.XkbSetDetectableAutoRepeat(dpy, 1, null);
        api.gdk_x11_display_error_trap_push.?(display);
        for ([_]c_uint{ 0, lock_mask, mod2_mask, lock_mask | mod2_mask }) |extra| {
            _ = xl.XGrabKey(dpy, h.keycode, control_mask | extra, root, 0, grab_mode_async, grab_mode_async);
        }
        _ = xl.XSync(dpy, 0);
        if (api.gdk_x11_display_error_trap_pop.?(display) != 0) {
            // BadAccess: someone has it. Leave none of the four half-grabbed.
            api.gdk_x11_display_error_trap_push.?(display);
            for ([_]c_uint{ 0, lock_mask, mod2_mask, lock_mask | mod2_mask }) |extra| _ = xl.XUngrabKey(dpy, h.keycode, control_mask | extra, root);
            _ = xl.XSync(dpy, 0);
            _ = api.gdk_x11_display_error_trap_pop.?(display);
            return .taken;
        }
        api.gdk_window_add_filter(null, onXEvent, h);
        return .grabbed;
    }

    fn onXEvent(xev: ?*anyopaque, _: ?*anyopaque, ctx: ?*anyopaque) callconv(.c) c_int {
        const h: *Hotkey = @ptrCast(@alignCast(ctx));
        const e: *const KeyEvent = @ptrCast(@alignCast(xev orelse return 0));
        if (e.type != key_press and e.type != key_release) return 0;
        if (e.keycode != h.keycode) return 0;
        // Space let go, whatever the modifiers are by then (Ctrl is often let go first): the next press counts.
        if (e.type == key_release) {
            const was = h.down;
            h.down = false;
            return if (was) 2 else 0;
        }
        if (e.state & control_mask == 0) return 0;
        const others = e.state & ~(control_mask | lock_mask | mod2_mask) & 0xff;
        if (others != 0) return 0;
        if (h.down) return 2; // a held key's repeat
        h.down = true;
        h.time = @truncate(e.time);
        h.on_press(h.ctx);
        return 2; // GDK_FILTER_REMOVE: the hotkey is Drop's alone
    }
};

/// The window the desktop has active now (`_NET_ACTIVE_WINDOW`), 0 when none or off X11.
pub fn activeWindow() c_ulong {
    const dpy = xdisplay() orelse return 0;
    const v = rootWindows(dpy, "_NET_ACTIVE_WINDOW", 1);
    return if (v.n > 0) v.ids[0] else 0;
}

const Windows = struct { ids: [256]c_ulong = undefined, n: usize = 0 };

fn rootWindows(dpy: *anyopaque, name: [*:0]const u8, max: usize) Windows {
    var out: Windows = .{};
    const atom = xl.XInternAtom(dpy, name, 1);
    if (atom == 0) return out;
    var actual: c_ulong = 0;
    var format: c_int = 0;
    var n: c_ulong = 0;
    var after: c_ulong = 0;
    var data: ?[*]u8 = null;
    if (xl.XGetWindowProperty(dpy, xl.XDefaultRootWindow(dpy), atom, 0, @intCast(@min(max, out.ids.len)), 0, xa_window, &actual, &format, &n, &after, &data) != 0) return out;
    defer _ = xl.XFree(data);
    if (actual != xa_window or format != 32) return out;
    const p = data orelse return out;
    // Format 32 comes back as longs.
    const ids: [*]const c_ulong = @ptrCast(@alignCast(p));
    out.n = @min(@as(usize, @intCast(n)), out.ids.len);
    @memcpy(out.ids[0..out.n], ids[0..out.n]);
    return out;
}

/// Asks the window manager to make `w` active again, as a pager would (source 2: not refused as focus stealing).
/// Only a window it still manages: one closed since is left alone. True when asked.
pub fn activate(w: c_ulong, time: u32) bool {
    if (w == 0) return false;
    const dpy = xdisplay() orelse return false;
    const clients = rootWindows(dpy, "_NET_CLIENT_LIST", 256);
    if (std.mem.indexOfScalar(c_ulong, clients.ids[0..clients.n], w) == null) return false;
    var ev: ClientMessage = .{ .window = w, .message_type = xl.XInternAtom(dpy, "_NET_ACTIVE_WINDOW", 0), .data = .{ 2, @intCast(time), 0, 0, 0 } };
    _ = xl.XSendEvent(dpy, xl.XDefaultRootWindow(dpy), 0, substructure_redirect | substructure_notify, &ev);
    _ = xl.XFlush(dpy);
    return true;
}

/// KWin draws no closing animation of its own over Drop's dismiss (`_KDE_NET_WM_SKIP_CLOSE_ANIMATION`).
pub fn skipCloseAnimation(win: *anyopaque) void {
    const dpy = xdisplay() orelse return;
    const w = xid(win);
    if (w == 0) return;
    const one: c_long = 1;
    _ = xl.XChangeProperty(dpy, w, xl.XInternAtom(dpy, "_KDE_NET_WM_SKIP_CLOSE_ANIMATION", 0), xa_cardinal, 32, prop_mode_replace, @ptrCast(&one), 1);
    _ = xl.XFlush(dpy);
}

/// The X server's time now (a round trip), for a request that has no key press to carry.
pub fn serverTime(win: *anyopaque) u32 {
    if (api.gdk_x11_get_server_time) |f| if (api.gtk_widget_get_window(win)) |gw| return f(gw);
    return 0;
}

/// Before the window is first shown: no frame, an RGBA visual (see-through where the panel isn't), kept above,
/// off the taskbar and pager, an alpha GL area. False when the screen has no compositor (then it stays opaque).
pub fn prepare(win: *anyopaque, gl_area: ?*anyopaque) bool {
    api.gtk_window_set_decorated(win, 0);
    api.gtk_window_set_skip_taskbar_hint(win, 1);
    api.gtk_window_set_skip_pager_hint(win, 1);
    // GDK_WINDOW_TYPE_HINT_UTILITY: a panel that takes keys; KWin keeps it above with keep_above.
    api.gtk_window_set_type_hint(win, 5);
    api.gtk_window_set_keep_above(win, 1);
    api.gtk_widget_set_app_paintable(win, 1);
    const screen = api.gtk_widget_get_screen(win) orelse return false;
    if (api.gdk_screen_is_composited(screen) == 0) return false;
    const visual = api.gdk_screen_get_rgba_visual(screen) orelse return false;
    api.gtk_widget_set_visual(win, visual);
    if (gl_area) |a| if (api.gtk_gl_area_set_has_alpha) |f| f(a, 1);
    return true;
}

/// The screen the pointer is on, in the desktop's points.
pub fn pointerMonitor() ?Rect {
    const display = api.gdk_display_get_default() orelse return null;
    var x: c_int = 0;
    var y: c_int = 0;
    if (api.gdk_display_get_default_seat(display)) |seat| if (api.gdk_seat_get_pointer(seat)) |dev| api.gdk_device_get_position(dev, null, &x, &y);
    const mon = api.gdk_display_get_monitor_at_point(display, x, y) orelse return null;
    var r: Rect = .{};
    api.gdk_monitor_get_geometry(mon, &r);
    return r;
}

pub fn move(win: *anyopaque, x: c_int, y: c_int) void {
    api.gtk_window_move(win, x, y);
}

/// Brings the window to the front with key focus. `time`: the hotkey press's, so the window manager doesn't refuse
/// it as focus stealing; 0 takes the server's time now.
pub fn present(win: *anyopaque, time: u32) void {
    api.gtk_window_present_with_time(win, if (time != 0) time else serverTime(win));
}

/// Clicks pass through the window except inside `r` (window coordinates): the see-through margin isn't Drop's.
pub fn inputRegion(win: *anyopaque, r: Rect) void {
    const region = api.cairo_region_create_rectangle(&r) orelse return;
    defer api.cairo_region_destroy(region);
    api.gtk_widget_input_shape_combine_region(win, region);
}

/// The window has key focus now.
pub fn isActive(win: *anyopaque) bool {
    return api.gtk_window_is_active(win) != 0;
}

pub fn onFocusOut(win: *anyopaque, ctx: ?*anyopaque, cb: *const fn (*anyopaque, *anyopaque, ?*anyopaque) callconv(.c) c_int) void {
    _ = api.g_signal_connect_data(win, "focus-out-event", @ptrCast(cb), ctx, null, 0);
}

/// Warm-up: mapped, but unseen and not taking keys (true), or back to normal (false). 1/255, not 0: KWin skips a
/// window at opacity 0, so its first real frame would wait ~80 ms on KWin setting the window up to composite.
pub fn ghost(win: *anyopaque, on: bool) void {
    api.gtk_widget_set_opacity(win, if (on) 1.0 / 255.0 else 1);
    api.gtk_window_set_accept_focus(win, @intFromBool(!on));
    api.gtk_window_set_focus_on_map(win, @intFromBool(!on));
}

pub fn timeout(ms: u32, cb: *const fn (?*anyopaque) callconv(.c) c_int, ctx: ?*anyopaque) c_uint {
    return api.g_timeout_add(ms, cb, ctx);
}

pub fn idle(cb: *const fn (?*anyopaque) callconv(.c) c_int, ctx: ?*anyopaque) void {
    _ = api.g_idle_add(cb, ctx);
}

pub fn cancel(id: c_uint) void {
    if (id != 0) _ = api.g_source_remove(id);
}

// Bug, 2026-11-23 (programme 3f81a9 step 4, drop/tools/spotlight.sh check 3): after the first Ctrl+Space the hotkey
// went dead. Space was let go after Ctrl, so its release carried no Ctrl and was passed over, and every later press
// looked like the first one's held repeat.
test "the hotkey works again after Ctrl is let go before Space" {
    const T = struct {
        var presses: u32 = 0;
        fn press(_: ?*anyopaque) void {
            presses += 1;
        }
        fn ev(h: *Hotkey, kind: c_int, state: c_uint, keycode: c_uint) c_int {
            var e = std.mem.zeroes(KeyEvent);
            e.type = kind;
            e.state = state;
            e.keycode = keycode;
            e.time = 1000 + presses;
            return Hotkey.onXEvent(&e, null, h);
        }
    };
    var h: Hotkey = .{ .keycode = 65, .on_press = T.press, .ctx = null };
    try std.testing.expectEqual(@as(c_int, 2), T.ev(&h, key_press, control_mask, 65));
    try std.testing.expectEqual(@as(u32, 1), T.presses);
    // held: the repeat is swallowed, not a second toggle
    _ = T.ev(&h, key_press, control_mask, 65);
    try std.testing.expectEqual(@as(u32, 1), T.presses);
    // Ctrl let go first: Space's release has no Ctrl
    _ = T.ev(&h, key_release, 0, 65);
    try std.testing.expectEqual(@as(c_int, 2), T.ev(&h, key_press, control_mask | mod2_mask, 65));
    try std.testing.expectEqual(@as(u32, 2), T.presses);
    // Space alone, Ctrl+Shift+Space, and another key are not the hotkey
    _ = T.ev(&h, key_release, control_mask, 65);
    try std.testing.expectEqual(@as(c_int, 0), T.ev(&h, key_press, 0, 65));
    try std.testing.expectEqual(@as(c_int, 0), T.ev(&h, key_press, control_mask | 1, 65));
    try std.testing.expectEqual(@as(c_int, 0), T.ev(&h, key_press, control_mask, 66));
    try std.testing.expectEqual(@as(u32, 2), T.presses);
    try std.testing.expectEqual(@as(u32, 1001), h.time);
}
