//! Drop drawn with nanoui: the panel the machine (machine.zig) describes, inside a fixed, see-through window at
//! the top centre of the screen. Each frame reads the keys into machine events, ticks the machine, and draws the
//! panel's shape (motion.zig) and the state's content. Nothing here decides a state or a time.
const std = @import("std");
const builtin = @import("builtin");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const Color = ui.Color;
const spec = @import("spec.zig");
const motion = @import("motion.zig");
const machine = @import("machine.zig");
const views = @import("views.zig");
const mock = @import("mock.zig");
const Drop = machine.Drop;
const lay = machine.lay;

/// Room around the panel, inside the window, for its shadow (and the lip's flange).
pub const margin: f32 = 32;

pub fn windowSize(d: *const Drop) [2]f32 {
    return .{ spec.width + 2 * margin, d.maxHeight() + margin };
}

const ink = Color.hex(spec.ink);
const black = Color.hex(spec.black);
const cream = Color.hex(spec.cream);
const run_blue = Color.hex(spec.run_blue);
const hair = cream.alpha(spec.hair_alpha);
const text2 = cream.alpha(0.80);
const text3 = cream.alpha(0.56);
const faint = cream.alpha(0.40);

/// Always dark (§10 Q4), on a see-through window.
pub const theme: ui.Theme = .{
    .dark = true,
    .background = Color.transparent,
    .surface = ink,
    .surface_hover = cream.alpha(0.04),
    .text = cream,
    .muted = text3,
    .border = hair,
    .accent = cream,
    .accent_hover = cream,
    .accent_text = ink,
    .track = cream.alpha(0.12),
    .knob = cream,
    .danger = Color.hex(spec.danger),
    .success = Color.hex(spec.success),
    .shadow = Color.black.alpha(0.45),
};

const mod = if (builtin.os.tag == .macos) "⌘" else "Ctrl+";

/// One drawn frame, as the trace and the tests read it.
pub const Frame = struct {
    t: f64 = 0,
    code: u8 = 0,
    w: f32 = 0,
    h: f32 = 0,
    ink: f32 = 0,
    content: f32 = 0,
    caret: bool = false,
    visible: bool = false,
    thread: motion.ThreadMode = .off,
    thread_x0: f32 = 0,
    thread_x1: f32 = 0,
    thread_alpha: f32 = 0,
    /// The first idle row's rise (drop-in): its offset and opacity.
    row0_dy: f32 = 0,
    row0_alpha: f32 = 1,
    rows: usize = 0,
    crossfade: f32 = 1,
};

pub const Hook = struct {
    ctx: *anyopaque,
    frame: *const fn (ctx: *anyopaque, f: Frame) void,
};

pub const Panel = struct {
    d: *Drop,
    /// A Mac with a notch: the top is the notch's black, fading to ink over 28 pt. Without: a 2 pt ink lip.
    notch: bool = false,
    last: Frame = .{},
    hook: ?Hook = null,
    /// Added to the context's clock (ms), so a test or a host can line the machine's time up with its own.
    time_offset: f64 = 0,

    pub fn now(p: *const Panel, c: *ui.Context) f64 {
        return c.time * 1000 + p.time_offset;
    }

    pub fn view(p: *Panel, c: *ui.Context) void {
        now_unix = p.d.now_unix;
        const d = p.d;
        const t = p.now(c);
        p.input(c, t);
        d.tick(t);
        const g = d.geom(t);
        _ = c.open(.{ .width = .fill, .height = .fill }, "root");
        if (g.visible) p.draw(c, g, t);
        c.end();
        p.record(g, t);
        p.schedule(c, t);
    }

    fn record(p: *Panel, g: motion.Geom, t: f64) void {
        const d = p.d;
        const th = d.threadAt(t, g.w);
        var f: Frame = .{ .t = t, .code = d.code(), .w = g.w, .h = g.h, .ink = g.ink, .content = g.content, .caret = g.caret, .visible = g.visible, .thread = th.mode, .thread_x0 = th.x0, .thread_x1 = th.x1, .thread_alpha = th.alpha, .rows = d.rowCount(), .crossfade = d.crossfade(t) };
        if (d.rise_rows and d.phase != .hidden) {
            const r = motion.rowRise(t - d.opened_at, 0, @max(1, f.rows), d.opts.reduced_motion);
            f.row0_dy = r.dy;
            f.row0_alpha = r.alpha;
        }
        p.last = f;
        if (p.hook) |h| h.frame(h.ctx, f);
    }

    /// Frames while anything moves; otherwise one when the next thing is due. Hidden: none (§7).
    fn schedule(p: *Panel, c: *ui.Context, t: f64) void {
        const d = p.d;
        if (!d.visible()) return;
        const moving = d.phase != .open or t - d.h_at < spec.height_ms + 20 or d.crossfade(t) < 1 or
            d.thread_mode == .travel or (d.thread_mode == .success and t - d.thread_at < spec.outcome_hold + spec.outcome_fade + 20) or
            (d.rise_rows and t - d.opened_at < spec.rows_to + 20) or d.noteShown(t) != null;
        if (moving) return c.animationFrame();
        if (d.nextDue()) |due| c.frameIn(@floatCast(@max(0.001, (due - t) / 1000)));
    }

    // ---- keys and clicks → events ----

    fn input(p: *Panel, c: *ui.Context, t: f64) void {
        const d = p.d;
        const S = ui.Shortcut;
        const ev = struct {
            fn send(dd: *Drop, cc: *ui.Context, e: machine.Event, tt: f64) void {
                dd.event(e, tt);
                cc.changed = true;
            }
        }.send;
        // The hotkey, while the panel has the keys (the global one is the host's: main.zig).
        if (c.shortcut(.{ .key = ' ', .ctrl = builtin.os.tag != .macos, .alt = builtin.os.tag == .macos })) ev(d, c, .hotkey, t);
        if (c.shortcut(.{ .key = S.up })) ev(d, c, .up, t);
        if (c.shortcut(.{ .key = S.down })) ev(d, c, .down, t);
        if (c.shortcut(.{ .key = S.escape })) ev(d, c, .escape, t);
        if (c.shortcut(.{ .key = S.tab, .shift = true })) ev(d, c, .shift_tab, t);
        if (c.shortcut(.{ .key = S.tab })) ev(d, c, .tab, t);
        if (c.shortcut(.{ .key = S.enter, .cmd = true })) ev(d, c, .cmd_enter, t);
        if (c.shortcut(.{ .key = 'l', .cmd = true })) ev(d, c, .goal_now, t);
        if (c.shortcut(.{ .key = '.', .cmd = true })) ev(d, c, .cancel, t);
        if (c.shortcut(.{ .key = 'c', .cmd = true, .shift = true })) ev(d, c, .copy_json, t);
        if (c.shortcut(.{ .key = 'c', .cmd = true })) ev(d, c, .copy, t);
        if (c.shortcut(.{ .key = 'r', .cmd = true })) ev(d, c, .run_again, t);
        if (c.shortcut(.{ .key = 'o', .cmd = true })) ev(d, c, .open_window, t);
        if (c.shortcut(.{ .key = 'i', .cmd = true })) ev(d, c, .details, t);
        if (c.shortcut(.{ .key = 'v', .cmd = true, .shift = true })) ev(d, c, .cycle_view, t);
        inline for (0..6) |i| if (c.shortcut(.{ .key = '1' + i, .cmd = true })) ev(d, c, .{ .recent = i }, t);
        if (c.input.key) |k| switch (k) {
            .enter => ev(d, c, if (c.input.ctrl or c.input.cmd) .cmd_enter else .enter, t),
            .backspace => ev(d, c, .backspace, t),
            .left => ev(d, c, .left, t),
            .right => ev(d, c, .right, t),
            .up => ev(d, c, .up, t),
            .down => ev(d, c, .down, t),
            .escape => ev(d, c, .escape, t),
            .tab => ev(d, c, if (c.input.shift) .shift_tab else .tab, t),
            else => {},
        };
        if (c.input.chars.len > 0) ev(d, c, .{ .chars = c.input.chars }, t);
        for (c.input.ops) |op| if (op == .insert) ev(d, c, .{ .chars = op.insert }, t);
        // A click outside the panel's shape (in the window's see-through margin) dismisses (§3).
        if (c.input.pressed and d.phase == .open) {
            const g = d.geom(t);
            const x0 = (c.size.w - g.w) / 2;
            const m = c.input.mouse;
            if (m.x < x0 or m.x > x0 + g.w or m.y > g.h) ev(d, c, .click_outside, t);
        }
    }

    // ---- the shape ----

    /// The panel's colour `y` points from its top: ink, the notch's black over the top 28 pt, and during the
    /// drop-in black where the ink hasn't risen to yet (soft-edged).
    fn colorAt(p: *const Panel, y: f32, g: motion.Geom) Color {
        var base = ink;
        if (p.notch and y < spec.blend_h) base = black.mix(ink, y / spec.blend_h);
        if (g.ink < 1) {
            const edge: f32 = 18;
            const risen = g.ink * (g.h + edge);
            const a = std.math.clamp((risen - (g.h - y)) / edge, 0, 1);
            return black.mix(base, a);
        }
        return base;
    }

    fn bands(p: *const Panel, c: *ui.Context, g: motion.Geom, y0: f32, y1: f32, step: f32) void {
        var y = y0;
        while (y < y1) : (y += step) {
            const h = @min(step, y1 - y);
            _ = c.leaf(.{ .absolute = true, .offset = .{ .y = y }, .width = .{ .px = g.w }, .height = .{ .px = h + 0.5 }, .background = p.colorAt(y + h / 2, g) }, .none, null);
        }
    }

    fn draw(p: *Panel, c: *ui.Context, g: motion.Geom, t: f64) void {
        const d = p.d;
        const x = (c.size.w - g.w) / 2;
        const top_h = @min(spec.radius, g.h);
        // Without a notch: the lip along the screen's edge, a little wider than the panel.
        if (!p.notch) _ = c.leaf(.{ .absolute = true, .offset = .{ .x = x - 8, .y = 0 }, .width = .{ .px = g.w + 16 }, .height = .{ .px = spec.lip_h }, .background = p.colorAt(0, g), .opacity = g.content }, .none, null);
        // Square top corners: the top strip, unclipped, under the rounded body.
        _ = c.open(.{ .absolute = true, .offset = .{ .x = x, .y = 0 }, .width = .{ .px = g.w }, .height = .{ .px = top_h } }, "top");
        p.bands(c, g, 0, top_h, 2);
        c.end();
        // The body: rounded at the bottom, its shadow below.
        _ = c.open(.{
            .absolute = true,
            .offset = .{ .x = x, .y = 0 },
            .width = .{ .px = g.w },
            .height = .{ .px = g.h },
            .radius = spec.radius,
            .clip = true,
            .background = if (g.ink < 1) black else ink,
            .shadow = .{ .color = Color.black.alpha(0.45), .blur = 26, .y = 12 },
        }, "body");
        if (g.ink < 1) p.bands(c, g, 0, g.h, 3) else if (p.notch) p.bands(c, g, 0, spec.blend_h, 2);
        // The content keeps its 640 pt layout and is cropped by the growing shape, centred on it.
        _ = c.open(.{ .absolute = true, .offset = .{ .x = (g.w - spec.width) / 2 }, .width = .{ .px = spec.width }, .height = .{ .px = @max(g.h, spec.input_h) }, .opacity = g.content }, "content");
        p.inputRow(c, g, t);
        _ = c.leaf(.{ .absolute = true, .offset = .{ .y = spec.input_h }, .width = .{ .px = spec.width }, .height = .{ .px = 1 }, .background = hair }, .none, null);
        const body_h = @max(0, g.h - spec.input_h - spec.footer_h);
        if (g.h > spec.input_h + 4) {
            const fade = d.crossfade(t);
            if (fade < 1 and d.phase == .open and d.prev_state != d.state) p.bodyLayer(c, d.prev_state, body_h, 1 - fade, t, "prev");
            p.bodyLayer(c, d.state, body_h, if (d.phase == .open) fade else 1, t, "cur");
            p.footer(c, g, t);
        }
        c.end();
        p.threadLine(c, g, t);
        c.end();
    }

    fn threadLine(p: *Panel, c: *ui.Context, g: motion.Geom, t: f64) void {
        const th = p.d.threadAt(t, g.w);
        if (th.mode == .off or th.alpha <= 0) return;
        const color = switch (th.mode) {
            .travel => run_blue,
            .success => Color.hex(spec.success),
            .warn => Color.hex(spec.warn),
            .danger => Color.hex(spec.danger),
            .off => unreachable,
        };
        _ = c.leaf(.{ .absolute = true, .offset = .{ .x = th.x0 * g.w, .y = g.h - spec.thread_h }, .width = .{ .px = @max(1, (th.x1 - th.x0) * g.w) }, .height = .{ .px = spec.thread_h }, .background = color.alpha(th.alpha) }, .none, null);
    }

    // ---- the input row ----

    fn inputFocused(d: *const Drop) bool {
        return switch (d.state) {
            .s2_idle, .s3_typing, .s4_searching, .s5_no_match => true,
            else => false,
        };
    }

    fn inputRow(p: *Panel, c: *ui.Context, g: motion.Geom, t: f64) void {
        _ = t;
        const d = p.d;
        ui.row(c, .{ .width = .{ .px = spec.width }, .height = .{ .px = spec.input_h }, .padding = .xy(20, 0), .gap = 12, .align_items = .center });
        ui.icon(c, "magnifyingglass", .{ .size = 17, .color = text3, .frame = 20 });
        const focused = inputFocused(d);
        const style: ui.TextStyle = .{ .size = spec.input_size, .weight = .semibold, .color = if (focused) cream else text3 };
        const caret = g.caret and focused;
        ui.row(c, .{ .gap = 1, .align_items = .center });
        if (d.qlen > 0) {
            ui.text(c, d.q(), style);
            if (caret) p.caretBox(c, 22);
        } else {
            if (caret) p.caretBox(c, 22);
            ui.text(c, if (d.teach) "page address to learn from" else "what do you want?", .{ .size = spec.input_size, .weight = .semibold, .color = faint });
        }
        ui.end(c);
        ui.spacer(c);
        if (!focused) if (d.route) |r| chip(c, r.site);
        ui.end(c);
    }

    fn caretBox(_: *Panel, c: *ui.Context, h: f32) void {
        _ = c.leaf(.{ .width = .{ .px = 2 }, .height = .{ .px = h }, .background = run_blue }, .none, null);
    }

    // ---- the state's content ----

    fn bodyLayer(p: *Panel, c: *ui.Context, s: machine.State, h: f32, alpha: f32, t: f64, key: []const u8) void {
        _ = c.open(.{ .absolute = true, .offset = .{ .y = spec.input_h + 1 }, .width = .{ .px = spec.width }, .height = .{ .px = h }, .scroll = p.d.contentHeight(s) > p.d.maxHeight(), .clip = true, .opacity = alpha, .padding = .{ .bottom = lay.pad } }, key);
        switch (s) {
            .s2_idle, .s3_typing, .s4_searching, .s5_no_match => p.list(c, s, t),
            .s6_inputs => {
                p.header(c);
                if (p.d.route.?.write) {
                    ui.row(c, .{ .height = .{ .px = lay.warn }, .padding = .xy(20, 0), .align_items = .center, .gap = 8 });
                    ui.icon(c, "exclamationmark.triangle", .{ .size = 12, .color = Color.hex(0xe8b45a) });
                    ui.textf(c, .{ .size = spec.body_size, .color = Color.hex(0xe8b45a) }, "This changes something on {s}.", .{p.d.route.?.site});
                    ui.end(c);
                }
                p.form(c);
            },
            .s8_running => {
                p.header(c);
                p.inputsLine(c);
            },
            .s9_result => {
                p.header(c);
                p.result(c);
                if (p.d.details) p.detailsBox(c);
            },
            .s10_empty => {
                p.header(c);
                p.message(c, c.print("The route ran and {s} returned nothing for these inputs.", .{p.d.route.?.site}), text2);
                p.form(c);
            },
            .s12_still_working => {
                p.header(c);
                p.message(c, "Still going. You'll get a notification when it's ready.", text2);
            },
            .s13_needs_owner => {
                p.header(c);
                p.message(c, c.print("{s} needs you to sign in. Drop never asks for a password: the window does.", .{p.d.route.?.site}), text2);
                p.list(c, s, t);
            },
            .s14_paid => {
                p.header(c);
                const r = p.d.route.?;
                p.message(c, c.print("Costs {d:.2} USDC from {s}. {s}↵ pays and runs it.", .{ r.fee, r.contributor, mod }), cream);
            },
            .s15_error => {
                const d = p.d;
                const site = if (d.route) |r| r.site else "the site";
                const msg = switch (d.err) {
                    .node_down => "The node isn't running.",
                    .as_is => c.print("{s} didn't answer this time.", .{site}),
                    .check_first => c.print("It may have gone through. Check {s} first.", .{site}),
                    .never => c.print("{s} refused this, and trying again won't change that.", .{site}),
                    .several_sites => "Several sites answer this. Which one?",
                    .over_max => if (d.opts.live) "This costs more than your per-call maximum, or more than Drop's key may spend." else c.print("This route now costs more than your per-call maximum ({d:.2} USDC).", .{mock.per_call_max}),
                };
                p.message(c, msg, cream);
                p.list(c, s, t);
                if (d.details) p.detailsBox(c);
            },
        }
        c.end();
    }

    fn message(_: *Panel, c: *ui.Context, s: []const u8, color: Color) void {
        ui.row(c, .{ .width = .fill, .height = .{ .px = lay.message }, .padding = .xy(20, 0), .align_items = .center });
        ui.text(c, s, .{ .size = spec.body_size, .color = color });
        ui.end(c);
    }

    fn header(p: *Panel, c: *ui.Context) void {
        const d = p.d;
        const r = d.route orelse return;
        ui.row(c, .{ .width = .fill, .height = .{ .px = lay.header }, .padding = .xy(20, 0), .gap = 10, .align_items = .center });
        if (r.learned and d.state == .s9_result) {
            ui.textf(c, .{ .size = spec.body_size, .color = text2 }, "Used {s} on", .{r.what});
            chip(c, r.site);
            ui.spacer(c);
            ui.row(c, .{ .padding = .xy(10, 3), .radius = 6, .background = cream.alpha(0.10) });
            ui.text(c, "Keep", .{ .size = 12.5, .weight = .medium });
            ui.end(c);
        } else {
            ui.text(c, r.what, .{ .size = 14.5, .weight = .medium });
            if (r.write) {
                ui.spacer(c);
                ui.text(c, "changes something", .{ .size = spec.mono_size, .mono = true, .color = Color.hex(0xe8b45a) });
            }
        }
        ui.end(c);
    }

    fn inputsLine(p: *Panel, c: *ui.Context) void {
        const d = p.d;
        const r = d.route orelse return;
        var buf: [512]u8 = undefined;
        var w: std.Io.Writer = .fixed(&buf);
        for (r.inputs, 0..) |in, i| {
            const v = d.value(i);
            if (v.len == 0) continue;
            w.print("{s}{s} {s}", .{ if (w.end > 0) "  ·  " else "", in.name, if (in.secret) "•••" else v }) catch {};
        }
        if (d.goal_site.len > 0) w.print("site {s}", .{d.goal_site}) catch {};
        if (r.learned and d.qlen > 0) w.print("goal ‘{s}’", .{d.q()}) catch {};
        ui.row(c, .{ .width = .fill, .height = .{ .px = lay.dim_line }, .padding = .xy(20, 0), .align_items = .center });
        ui.text(c, c.print("{s}", .{w.buffered()}), .{ .size = spec.mono_size, .mono = true, .color = text3 });
        ui.end(c);
    }

    fn form(p: *Panel, c: *ui.Context) void {
        const d = p.d;
        const r = d.route orelse return;
        for (r.inputs, 0..) |in, i| {
            const focused = i == d.field;
            ui.row(c, .{ .width = .fill, .height = .{ .px = lay.field }, .padding = .xy(20, 0), .gap = 12, .align_items = .center });
            ui.row(c, .{ .width = .{ .px = 96 }, .gap = 6, .align_items = .center });
            ui.text(c, in.name, .{ .size = spec.body_size, .color = if (focused) cream else text3 });
            if (in.optional) ui.text(c, "optional", .{ .size = 10.5, .color = faint });
            ui.end(c);
            if (in.options.len > 0) {
                ui.row(c, .{ .gap = 4 });
                for (in.options, 0..) |o, j| {
                    const on = d.choice[i] == j;
                    ui.row(c, .{ .padding = .xy(10, 4), .radius = 6, .background = if (on) cream.alpha(if (focused) 0.16 else 0.10) else null, .border = if (on) null else hair });
                    ui.text(c, o, .{ .size = 12.5, .color = if (on) cream else text3 });
                    ui.end(c);
                }
                ui.end(c);
            } else {
                ui.row(c, .{ .width = .fill, .height = .{ .px = 30 }, .padding = .xy(10, 0), .radius = 7, .align_items = .center, .background = cream.alpha(if (focused) 0.07 else 0.04), .border = if (focused) cream.alpha(0.22) else null });
                const v = d.value(i);
                if (in.kind == .file and v.len == 0) {
                    ui.icon(c, "paperclip", .{ .size = 12, .color = faint });
                    ui.text(c, "  a file from ~/.agent-browser/files", .{ .size = spec.body_size, .color = faint });
                } else if (in.secret) {
                    ui.text(c, c.print("{s}", .{"••••••••"[0..@min(v.len * 3, 24)]}), .{ .size = spec.body_size });
                } else ui.text(c, v, .{ .size = spec.body_size });
                if (focused) {
                    _ = c.leaf(.{ .width = .{ .px = 1 } }, .none, null);
                    p.caretBox(c, 16);
                }
                ui.end(c);
            }
            ui.end(c);
        }
    }

    fn list(p: *Panel, c: *ui.Context, s: machine.State, t: f64) void {
        const d = p.d;
        var buf: [24]machine.Row = undefined;
        const rs = d.rowsIn(s, &buf);
        if (s == .s2_idle and rs.len == 0) {
            // Live: until the node's list has come once, nothing (not "no routes").
            if (d.routes_known) p.message(c, "No routes yet. Type a goal and a page address to learn one.", text2);
            return;
        }
        if (s == .s5_no_match and !d.teach) p.message(c, "No route for this yet.", cream);
        if (s == .s5_no_match and d.teach) p.message(c, "Type the address of a page that does it, then ↵.", text2);
        const rise = d.rise_rows and s == .s2_idle and d.phase != .hidden;
        var hairline_done = false;
        for (rs, 0..) |row, i| {
            if (row.network and !hairline_done) {
                hairline_done = true;
                ui.row(c, .{ .width = .fill, .height = .{ .px = lay.hair }, .padding = .xy(20, 0), .align_items = .center });
                _ = c.leaf(.{ .width = .fill, .height = .{ .px = 1 }, .background = hair }, .none, null);
                ui.end(c);
            }
            const r = if (rise) motion.rowRise(t - d.opened_at, i, rs.len, d.opts.reduced_motion) else motion.Rise{ .dy = 0, .alpha = 1 };
            p.listRow(c, row, i, i == d.sel and s == d.state, r, t);
        }
    }

    fn listRow(p: *Panel, c: *ui.Context, row: machine.Row, i: usize, selected: bool, rise: motion.Rise, t: f64) void {
        const d = p.d;
        const it = ui.pressable(c, .{ .direction = .row, .width = .fill, .height = .{ .px = lay.row }, .padding = .xy(20, 0), .gap = 10, .align_items = .center, .background = if (selected) cream.alpha(spec.select_alpha) else null, .offset = .{ .y = rise.dy }, .opacity = rise.alpha }, cream.alpha(0.03));
        if (it.clicked) {
            d.event(.{ .click_row = i }, t);
            c.changed = true;
        }
        switch (row.kind) {
            .route => {
                const r = row.route.?;
                chip(c, r.site);
                p.matchText(c, r.what);
                ui.spacer(c);
                var b: [32]u8 = undefined;
                if (row.network) {
                    ui.text(c, r.contributor, .{ .size = spec.mono_size, .mono = true, .color = text3 });
                    ui.text(c, if (r.fee > 0) c.print("{d:.2} USDC", .{r.fee}) else "free", .{ .size = spec.mono_size, .mono = true, .color = if (r.fee > 0) cream else text3 });
                } else if (r.ran_ago) |ago| {
                    ui.text(c, c.print("{s}", .{views.relative(d.now_unix - @as(i64, ago), d.now_unix, &b)}), .{ .size = spec.mono_size, .mono = true, .color = text3 });
                } else ui.text(c, c.print("{d} calls", .{r.calls}), .{ .size = spec.mono_size, .mono = true, .color = text3 });
                if (r.write) ui.icon(c, "pencil", .{ .size = 11, .color = text3 });
            },
            .ask => {
                ui.icon(c, "sparkles", .{ .size = 14, .color = run_blue, .frame = 18 });
                ui.text(c, c.print("Ask the node: ‘{s}’", .{d.q()}), .{ .size = spec.body_size, .color = cream });
            },
            .teach => {
                ui.icon(c, "globe", .{ .size = 14, .color = text2, .frame = 18 });
                ui.text(c, "Teach it from a page", .{ .size = spec.body_size, .color = cream });
            },
            .site => {
                chip(c, row.site);
                ui.text(c, "use this site", .{ .size = spec.body_size, .color = text2 });
            },
            .start => {
                ui.icon(c, "play.fill", .{ .size = 12, .color = run_blue, .frame = 18 });
                ui.text(c, if (d.node_start_at != null) "Starting the node…" else "Start it", .{ .size = spec.body_size, .color = cream });
            },
            .try_again => {
                ui.icon(c, "arrow.clockwise", .{ .size = 13, .color = cream, .frame = 18 });
                ui.text(c, "Try again", .{ .size = spec.body_size, .color = cream });
            },
            .open_window => {
                ui.icon(c, "arrow.up.left.and.arrow.down.right", .{ .size = 13, .color = cream, .frame = 18 });
                ui.text(c, "Open in window", .{ .size = spec.body_size, .color = cream });
            },
        }
        ui.end(c);
    }

    /// A route's `what` with the query's words in cream and the rest dimmed (§2 S3).
    fn matchText(p: *Panel, c: *ui.Context, s: []const u8) void {
        const d = p.d;
        if (d.qlen == 0 or !inputFocused(d)) return ui.text(c, s, .{ .size = spec.body_size, .color = text2 });
        var spans: std.ArrayList(ui.Span) = .empty;
        var it = std.mem.tokenizeScalar(u8, d.q(), ' ');
        while (it.next()) |w| {
            if (std.ascii.findIgnoreCase(s, w)) |at| spans.append(c.alloc(), .{ .start = @intCast(at), .end = @intCast(at + w.len), .color = cream, .weight = .medium }) catch {};
        }
        ui.richText(c, s, spans.items, .{ .size = spec.body_size, .color = text3 });
    }

    // ---- the result (§6) ----

    fn result(p: *Panel, c: *ui.Context) void {
        const d = p.d;
        const pk = d.picked orelse return;
        const fl = pk.fieldList();
        var b2: [64]u8 = undefined;
        const n = @min(pk.records.len, 50);
        switch (d.view) {
            .link_list => for (pk.records[0..n], 0..) |rec, i| {
                if (rec != .object) continue;
                const ti = views.firstOf(fl, &.{ .text, .long_text }, 0);
                const li = views.firstOf(fl, &.{.link}, 0);
                p.recordRow(c, i, lay.link_row);
                ui.column(c, .{ .gap = 2 });
                if (ti) |x| ui.text(c, fv(c, rec.object, fl[x]), .{ .size = spec.body_size, .color = cream });
                ui.row(c, .{ .gap = 10 });
                if (li) |x| ui.text(c, fv(c, rec.object, fl[x]), .{ .size = spec.mono_size, .mono = true, .color = run_blue.alpha(0.85) });
                var shown: usize = 0;
                for (fl, 0..) |f, j| if (shown < 2 and j != ti and j != li) {
                    shown += 1;
                    ui.text(c, c.print("{s} {s}", .{ fv(c, rec.object, f), lbl(c, f.path) }), .{ .size = spec.mono_size, .mono = true, .color = text3 });
                };
                ui.end(c);
                ui.end(c);
                ui.end(c);
            },
            .table => {
                const cols = @min(fl.len, 5);
                ui.row(c, .{ .width = .fill, .height = .{ .px = lay.table_head }, .padding = .xy(20, 0), .align_items = .center });
                for (fl[0..cols]) |f| {
                    p.cell(c, lbl(c, f.path), f.kind, text3, false);
                }
                ui.end(c);
                for (pk.records[0..n], 0..) |rec, i| {
                    if (rec != .object) continue;
                    p.recordRow(c, i, lay.table_row);
                    for (fl[0..cols]) |f| p.cell(c, fv(c, rec.object, f), f.kind, cream, true);
                    ui.end(c);
                }
            },
            .timeline => {
                const di = views.firstOf(fl, &.{.date}, 0) orelse 0;
                var last_day: i64 = std.math.minInt(i64);
                // Newest first.
                var order: [50]usize = undefined;
                for (0..n) |i| order[i] = i;
                std.mem.sort(usize, order[0..n], Sort{ .recs = pk.records, .path = fl[di].path }, Sort.newer);
                for (order[0..n]) |i| {
                    const rec = pk.records[i];
                    if (rec != .object) continue;
                    const when = if (views.get(rec.object, fl[di].path)) |v| (if (v == .string) views.parseDate(v.string) orelse 0 else 0) else 0;
                    const day = @divFloor(when, 86400);
                    if (day != last_day) {
                        last_day = day;
                        ui.row(c, .{ .width = .fill, .height = .{ .px = lay.day_head }, .padding = .xy(20, 0), .align_items = .end });
                        ui.text(c, c.print("{s}", .{dayName(when, &b2)}), .{ .size = 11, .weight = .medium, .color = text3 });
                        ui.end(c);
                    }
                    p.recordRow(c, i, lay.table_row);
                    ui.text(c, c.print("{s}", .{hhmm(when, &b2)}), .{ .size = spec.mono_size, .mono = true, .color = text3 });
                    for (fl, 0..) |f, j| if (j != di) {
                        ui.text(c, fv(c, rec.object, f), .{ .size = spec.body_size, .color = if (j == 0) cream else text3 });
                    };
                    ui.end(c);
                }
            },
            .places => for (pk.records[0..n], 0..) |rec, i| {
                if (rec != .object) continue;
                p.recordRow(c, i, lay.place_row);
                ui.column(c, .{ .gap = 2 });
                if (views.firstOf(fl, &.{.text}, 0)) |x| ui.text(c, fv(c, rec.object, fl[x]), .{ .size = spec.body_size, .color = cream });
                if (views.firstOf(fl, &.{.address}, 0)) |x| ui.text(c, fv(c, rec.object, fl[x]), .{ .size = 12, .color = text3 });
                ui.end(c);
                ui.spacer(c);
                if (views.firstOf(fl, &.{ .number, .money }, 0)) |x| ui.text(c, fv(c, rec.object, fl[x]), .{ .size = spec.mono_size, .mono = true, .color = text2 });
                ui.end(c);
            },
            .cards => for (pk.records[0..n], 0..) |rec, i| {
                if (rec != .object) continue;
                _ = c.open(.{ .direction = .column, .width = .fill, .height = .{ .px = lay.card - 8 }, .padding = .xy(14, 8), .gap = 2, .radius = 10, .background = if (d.rec_sel == i) cream.alpha(spec.select_alpha * 2) else cream.alpha(0.03) }, null);
                const ti = views.firstOf(fl, &.{.text}, 0) orelse 0;
                ui.text(c, fv(c, rec.object, fl[ti]), .{ .size = spec.body_size, .weight = .medium });
                var shown: usize = 0;
                for (fl, 0..) |f, j| if (j != ti and shown < 3) {
                    shown += 1;
                    ui.text(c, c.print("{s}  {s}", .{ lbl(c, f.path), fv(c, rec.object, f) }), .{ .size = 12, .color = text3 });
                };
                c.end();
                _ = c.leaf(.{ .height = .{ .px = 8 } }, .none, null);
            },
            .figure => {
                const o = pk.single orelse return;
                const fi = views.firstOf(fl, &.{ .money, .number }, 0) orelse return;
                ui.column(c, .{ .width = .fill, .height = .{ .px = lay.figure }, .padding = .xy(20, 10), .gap = 4 });
                ui.text(c, lbl(c, fl[fi].path), .{ .size = 12, .color = text3 });
                ui.text(c, fv(c, o, fl[fi]), .{ .size = spec.input_size * 1.6, .weight = .semibold, .mono = true });
                ui.row(c, .{ .gap = 14 });
                for (fl, 0..) |f, j| if (j != fi) {
                    ui.text(c, c.print("{s} {s}", .{ lbl(c, f.path), fv(c, o, f) }), .{ .size = 12.5, .color = text2 });
                };
                ui.end(c);
                ui.end(c);
            },
            .reading => {
                ui.row(c, .{ .width = .fill, .height = .{ .px = lay.chips }, .padding = .xy(20, 0), .gap = 6, .align_items = .center });
                var long: []const u8 = pk.text;
                if (pk.single) |o| for (fl) |f| {
                    if (f.kind == .long_text) {
                        if (views.get(o, f.path)) |v| if (v == .string) {
                            long = v.string;
                        };
                    } else chip(c, fv(c, o, f));
                };
                ui.end(c);
                ui.column(c, .{ .width = .{ .px = 64 * 7.6 + 40 }, .padding = .xy(20, 0) });
                ui.text(c, long, .{ .size = spec.body_size, .color = text2, .wrap = true, .leading = 1.15 });
                ui.end(c);
            },
            .answer => {
                const o = pk.single orelse return;
                ui.row(c, .{ .width = .fill, .height = .{ .px = lay.answer }, .padding = .xy(20, 0), .gap = 12, .align_items = .center });
                const f = fl[0];
                const yes = if (views.get(o, f.path)) |v| v == .bool and v.bool else false;
                ui.text(c, if (yes) "Yes" else "No", .{ .size = 22, .weight = .semibold, .color = if (yes) Color.hex(0x4cc08e) else cream });
                ui.text(c, lbl(c, f.path), .{ .size = spec.body_size, .color = text3 });
                ui.end(c);
            },
            .fact_sheet => {
                const o = pk.single orelse return;
                for (fl) |f| {
                    ui.row(c, .{ .width = .fill, .height = .{ .px = lay.fact_row }, .padding = .xy(20, 0), .align_items = .center });
                    ui.row(c, .{ .width = .{ .px = 130 } });
                    ui.text(c, lbl(c, f.path), .{ .size = 12.5, .color = text3 });
                    ui.end(c);
                    ui.text(c, fv(c, o, f), .{ .size = spec.body_size, .mono = f.kind == .money or f.kind == .number, .color = cream });
                    ui.end(c);
                }
            },
            .plain => {
                var buf: [8192]u8 = undefined;
                var w: std.Io.Writer = .fixed(&buf);
                views.plainText(pk.data, d.now_unix, &w);
                ui.column(c, .{ .width = .fill, .padding = .{ .left = 20, .right = 20, .top = lay.pad / 2 } });
                var it = std.mem.splitScalar(u8, w.buffered(), '\n');
                while (it.next()) |line| if (line.len > 0) {
                    ui.row(c, .{ .width = .fill, .height = .{ .px = lay.reading_line }, .align_items = .center });
                    ui.text(c, c.print("{s}", .{line}), .{ .size = spec.body_size, .color = text2 });
                    ui.end(c);
                };
                ui.end(c);
            },
            .empty => {},
        }
    }

    fn recordRow(p: *Panel, c: *ui.Context, i: usize, h: f32) void {
        ui.row(c, .{ .width = .fill, .height = .{ .px = h }, .padding = .xy(20, 0), .gap = 12, .align_items = .center, .background = if (p.d.rec_sel == i) cream.alpha(spec.select_alpha) else null });
    }

    fn cell(_: *Panel, c: *ui.Context, s: []const u8, kind: views.Kind, color: Color, value: bool) void {
        const num = kind == .money or kind == .number;
        ui.row(c, .{ .width = .{ .px = 112 }, .justify = if (num) .end else .start, .padding = .{ .right = 12 } });
        ui.text(c, s, .{ .size = if (value and num) spec.mono_size + 0.5 else 12.5, .mono = value and num, .color = color });
        ui.end(c);
    }

    fn detailsBox(p: *Panel, c: *ui.Context) void {
        const d = p.d;
        _ = c.open(.{ .direction = .column, .width = .fill, .height = .{ .px = lay.details - 10 }, .padding = .all(12), .radius = 8, .background = black.alpha(0.35), .scroll = true }, "details");
        if (d.state == .s15_error) {
            ui.text(c, d.err_text, .{ .size = spec.mono_size, .mono = true, .color = text2, .wrap = true });
        } else if (d.result) |res| {
            var buf: [2048]u8 = undefined;
            var w: std.Io.Writer = .fixed(&buf);
            const data = if (res == .object) res.object.get("data") orelse .null else .null;
            std.json.Stringify.value(data, .{ .whitespace = .indent_2 }, &w) catch {};
            ui.text(c, c.print("{s}", .{w.buffered()}), .{ .size = spec.mono_size, .mono = true, .color = text2, .wrap = true });
        }
        c.end();
    }

    // ---- the footer ----

    fn footer(p: *Panel, c: *ui.Context, g: motion.Geom, t: f64) void {
        const d = p.d;
        ui.row(c, .{ .absolute = true, .offset = .{ .y = g.h - spec.footer_h - spec.thread_h }, .width = .{ .px = spec.width }, .height = .{ .px = spec.footer_h }, .padding = .xy(20, 0), .gap = 14, .align_items = .center });
        const hint: ui.TextStyle = .{ .size = 11, .color = faint };
        const write = d.route != null and d.route.?.write;
        switch (d.state) {
            .s2_idle => ui.text(c, c.print("↵ run   {s}1–6 recent   esc close", .{mod}), hint),
            .s3_typing, .s4_searching => ui.text(c, c.print("↑↓ move   ↵ choose   {s}L ask the node   esc back", .{mod}), hint),
            .s5_no_match => ui.text(c, "↑↓ move   ↵ choose   esc back", hint),
            .s6_inputs => ui.text(c, if (write) c.print("{s}↵ run   tab next   esc back", .{mod}) else "↵ run   tab next   esc back", hint),
            .s8_running => ui.text(c, c.print("esc keeps it going   {s}. cancel", .{mod}), hint),
            .s9_result => {
                const r = d.result.?;
                const ms = if (r == .object) (if (r.object.get("ms")) |v| (if (v == .integer) v.integer else 0) else 0) else 0;
                ui.text(c, c.print("{d} ms", .{ms}), .{ .size = 11, .mono = true, .color = text3 });
                ui.text(c, c.print("{s}C Copy   {s}O Open in window   {s}⇧V {s}", .{ mod, mod, mod, d.view.name() }), hint);
            },
            .s10_empty => ui.text(c, c.print("{s}R run again   esc close", .{mod}), hint),
            .s12_still_working => ui.text(c, "esc close: the call goes on", hint),
            .s13_needs_owner => ui.text(c, "↵ Open in window   esc back", hint),
            .s14_paid => ui.text(c, c.print("{s}↵ pay and run   esc back", .{mod}), hint),
            .s15_error => ui.text(c, c.print("↵ choose   {s}I Details   esc close", .{mod}), hint),
        }
        ui.spacer(c);
        if (d.noteShown(t)) |n| ui.text(c, n, .{ .size = 11, .color = Color.hex(0xe8b45a) });
        if (d.elapsed(t)) |s| ui.text(c, c.print("{d} s", .{s}), .{ .size = 11, .mono = true, .color = text2 });
        ui.end(c);
    }
};

/// "Now" for the frame being drawn (seconds since the epoch): dates show against it.
var now_unix: i64 = mock.now_unix;

fn chip(c: *ui.Context, s: []const u8) void {
    ui.row(c, .{ .padding = .xy(7, 2), .radius = 5, .background = cream.alpha(0.07) });
    ui.text(c, s, .{ .size = spec.mono_size - 0.5, .mono = true, .color = text3 });
    ui.end(c);
}

/// A field's value as its kind shows it, copied into the frame's memory (ui.text keeps the slice, not a copy).
fn fv(c: *ui.Context, o: std.json.ObjectMap, f: views.Field) []const u8 {
    var buf: [512]u8 = undefined;
    const v = views.get(o, f.path) orelse return "";
    return c.print("{s}", .{views.format(v, f.kind, now_unix, &buf) orelse ""});
}

/// A field's label, copied into the frame's memory.
fn lbl(c: *ui.Context, path: []const u8) []const u8 {
    var buf: [64]u8 = undefined;
    return c.print("{s}", .{views.label(path, &buf)});
}

const Sort = struct {
    recs: []const std.json.Value,
    path: []const u8,
    fn at(s: Sort, i: usize) i64 {
        const r = s.recs[i];
        if (r != .object) return 0;
        const v = views.get(r.object, s.path) orelse return 0;
        return if (v == .string) views.parseDate(v.string) orelse 0 else 0;
    }
    fn newer(s: Sort, a: usize, b: usize) bool {
        return s.at(a) > s.at(b);
    }
};

const days_ = [_][]const u8{ "Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday" };

fn dayName(t: i64, buf: []u8) []const u8 {
    const day = @divFloor(t, 86400);
    const today = @divFloor(now_unix, 86400);
    if (day == today) return "Today";
    if (day == today + 1) return "Tomorrow";
    if (day == today - 1) return "Yesterday";
    return std.fmt.bufPrint(buf, "{s}", .{days_[@intCast(@mod(day, 7))]}) catch "";
}

fn hhmm(t: i64, buf: []u8) []const u8 {
    const s: u64 = @intCast(@mod(t, 86400));
    return std.fmt.bufPrint(buf, "{d:0>2}:{d:0>2}", .{ s / 3600, (s % 3600) / 60 }) catch "";
}
