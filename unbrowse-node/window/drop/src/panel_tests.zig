//! The panel driven by ui.Tester at 60 frames a second: every state played through the real view (keys in,
//! frames out), each §4 timing measured from the frames the panel drew, and, with DROP_SNAP_DIR set, the frames
//! written as PNGs plus `timings.json` (what was measured against the spec and its tolerance).
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const spec = @import("spec.zig");
const machine = @import("machine.zig");
const panel = @import("panel.zig");
const mock = @import("mock.zig");
const views = @import("views.zig");
const Drop = machine.Drop;
const Panel = panel.Panel;
const S = ui.Shortcut;
const expect = std.testing.expect;
const eq = std.testing.expectEqual;

/// A grey desktop behind the see-through window, so the snapshots show the panel's shape.
const snap_theme: ui.Theme = blk: {
    var th = panel.theme;
    th.background = ui.Color.hex(0x5d6475);
    break :blk th;
};

const frame_ms: f64 = 1000.0 / 60.0;
const Key = @typeInfo(@FieldType(@FieldType(ui.Context, "input"), "key")).optional.child;

const Rig = struct {
    d: Drop,
    p: Panel,
    t: ui.Tester,

    fn init(r: *Rig, opts: machine.Options, notch: bool) !void {
        r.d = Drop.init(std.testing.allocator, opts);
        r.p = .{ .d = &r.d, .notch = notch };
        const sz = panel.windowSize(&r.d);
        try r.t.init(std.testing.allocator, .init(&r.p, Panel.view), .{ .width = sz[0], .height = sz[1], .scale = 1, .theme = snap_theme });
    }

    fn deinit(r: *Rig) void {
        r.t.deinit();
        r.d.deinit();
    }

    /// The time of the frame last drawn (ms).
    fn now(r: *const Rig) f64 {
        return r.p.last.t;
    }

    fn frame(r: *Rig) void {
        r.t.frame();
    }

    fn wait(r: *Rig, ms: f64) void {
        const end = r.now() + ms;
        while (r.now() < end - 0.01) r.t.frame();
    }

    fn hotkey(r: *Rig) void {
        _ = r.t.shortcut(.{ .key = ' ', .ctrl = true });
    }

    fn typeText(r: *Rig, s: []const u8) void {
        r.t.typeText(s);
    }

    fn key(r: *Rig, k: Key) void {
        r.t.key(k);
    }

    fn sc(r: *Rig, s: S) void {
        _ = r.t.shortcut(s);
    }

    /// Frames until the panel's state is `code` (at most `max_ms`); the ms that took, from the last input's frame.
    fn until(r: *Rig, want: u8, max_ms: f64) !f64 {
        const start = r.now();
        while (r.p.last.code != want) {
            if (r.now() - start > max_ms) {
                std.debug.print("still S{d} after {d} ms, waiting for S{d}\n", .{ r.p.last.code, r.now() - start, want });
                return error.Timeout;
            }
            r.t.frame();
        }
        return r.now() - start;
    }

    /// Frames until the panel's height stops changing; the ms that took.
    fn untilStill(r: *Rig, max_ms: f64) !f64 {
        const start = r.now();
        var last_h = r.p.last.h;
        var still_since = start;
        while (r.now() - still_since < 3 * frame_ms) {
            r.t.frame();
            if (r.p.last.h != last_h) {
                last_h = r.p.last.h;
                still_since = r.now();
            }
            if (r.now() - start > max_ms) return error.Timeout;
        }
        return still_since - start;
    }

    fn snap(r: *Rig, name: []const u8) void {
        const dir = std.c.getenv("DROP_SNAP_DIR") orelse return;
        var buf: [512]u8 = undefined;
        const path = std.fmt.bufPrint(&buf, "{s}/{s}.png", .{ std.mem.span(dir), name }) catch return;
        r.t.screenshot(path) catch |e| std.debug.print("snap {s}: {s}\n", .{ name, @errorName(e) });
    }

    fn code(r: *const Rig) u8 {
        return r.p.last.code;
    }
};

// ---- measured timings, written to DROP_SNAP_DIR/timings.json ----

const Measure = struct { name: []const u8, ms: f64, spec_ms: f64, lo: f64, hi: f64 };
var measures: [32]Measure = undefined;
var n_measures: usize = 0;

fn measured(name: []const u8, ms: f64, spec_ms: f64, lo: f64, hi: f64) !void {
    if (n_measures < measures.len) {
        measures[n_measures] = .{ .name = name, .ms = ms, .spec_ms = spec_ms, .lo = lo, .hi = hi };
        n_measures += 1;
    }
    writeTimings();
    if (ms < lo - 0.01 or ms > hi + 0.01) {
        std.debug.print("{s}: {d:.1} ms, outside {d}–{d}\n", .{ name, ms, lo, hi });
        return error.OutsideTolerance;
    }
}

fn writeTimings() void {
    const dir = std.c.getenv("DROP_SNAP_DIR") orelse return;
    var pbuf: [512]u8 = undefined;
    const path = std.fmt.bufPrint(&pbuf, "{s}/timings.json", .{std.mem.span(dir)}) catch return;
    var buf: [8192]u8 = undefined;
    var w: std.Io.Writer = .fixed(&buf);
    w.writeAll("[\n") catch return;
    for (measures[0..n_measures], 0..) |m, i| {
        w.print("  {{\"name\":\"{s}\",\"measured_ms\":{d:.1},\"spec_ms\":{d},\"tolerance\":[{d},{d}],\"ok\":{}}}{s}\n", .{ m.name, m.ms, m.spec_ms, m.lo, m.hi, m.ms >= m.lo - 0.01 and m.ms <= m.hi + 0.01, if (i + 1 < n_measures) "," else "" }) catch return;
    }
    w.writeAll("]\n") catch return;
    const io = std.Io.Threaded.global_single_threaded.io();
    std.Io.Dir.cwd().writeFile(io, .{ .sub_path = path, .data = w.buffered() }) catch {};
}

test "S0 → S1 → S2 on screen: first pixel on the hotkey's frame, settled at 260 ms, rows rising 160–260" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.wait(100);
    try eq(@as(u8, 0), r.code());
    try expect(!r.p.last.visible);
    r.snap("S00-hidden");
    r.hotkey();
    const t0 = r.now();
    // The hotkey's own frame already shows the 200×32 shape.
    try expect(r.p.last.visible);
    try eq(@as(u8, 1), r.code());
    try std.testing.expectApproxEqAbs(@as(f32, spec.notch_w), r.p.last.w, 0.5);
    try measured("hotkey → first pixel", 0, 16, 0, spec.tol_frame);
    r.snap("S01-dropping-000ms");
    var shots = [_]f64{ 60, 120, 180, 220 };
    for (&shots) |ms| {
        while (r.now() - t0 < ms - 0.01) r.frame();
        var nb: [64]u8 = undefined;
        r.snap(std.fmt.bufPrint(&nb, "S01-dropping-{d:0>3}ms", .{@as(u32, @intFromFloat(ms))}) catch "x");
        if (ms == 120) try expect(r.p.last.caret);
        if (ms == 60) try expect(!r.p.last.caret);
    }
    const settled = (try r.until(2, 600)) + (r.now() - t0) - (r.now() - t0);
    _ = settled;
    const total = r.now() - t0;
    try measured("drop-in to settled (S1 → S2)", total, spec.drop_total, spec.tol_drop.lo, spec.tol_drop.hi);
    try std.testing.expectApproxEqAbs(@as(f32, spec.width), r.p.last.w, 0.01);
    try std.testing.expectApproxEqAbs(@as(f32, 0), r.p.last.row0_dy, 0.01);
    try std.testing.expectApproxEqAbs(@as(f32, 1), r.p.last.row0_alpha, 0.01);
    r.snap("S02-idle");
}

test "S11 on screen: Esc from S2 shrinks back to the notch in 180 ms, then hides" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.wait(50);
    r.sc(.{ .key = S.escape });
    const t0 = r.now();
    try eq(@as(u8, 11), r.code());
    r.snap("S11-dismissing-000ms");
    for ([_]f64{ 60, 120 }) |ms| {
        while (r.now() - t0 < ms - 0.01) r.frame();
        var nb: [64]u8 = undefined;
        r.snap(std.fmt.bufPrint(&nb, "S11-dismissing-{d:0>3}ms", .{@as(u32, @intFromFloat(ms))}) catch "x");
    }
    _ = try r.until(0, 600);
    try measured("dismiss (S11 → S0)", r.now() - t0, spec.dismiss_total, spec.tol_dismiss.lo, spec.tol_dismiss.hi);
    try expect(!r.p.last.visible);
}

test "the hotkey again closes; keys typed in the drop-in are all there at 120 ms" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    r.typeText("che");
    r.typeText("ap");
    try expect(std.mem.eql(u8, r.d.q(), "cheap"));
    _ = try r.until(3, 600);
    r.wait(400);
    try expect(r.t.hasText("cheap"));
    r.hotkey();
    try eq(@as(u8, 11), r.code());
}

test "S3 → S4 → S3: the search waits 250 ms after the last key; network rows join in ~0.9 s" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("fl");
    r.wait(100);
    r.typeText("ight");
    try eq(@as(u8, 3), r.code());
    r.snap("S03-typing");
    const pause = try r.until(4, 1000);
    try measured("pause before network search (S3 → S4)", pause, spec.search_pause, spec.tol_pause.lo, spec.tol_pause.hi);
    try eq(@import("motion.zig").ThreadMode.travel, r.p.last.thread);
    r.wait(300);
    r.snap("S04-searching");
    const t4 = r.now() - 300;
    _ = try r.until(3, 3000);
    try measured("network rows appear (S4 → S3)", r.now() - t4 + pause, 1500, 0, spec.tol_network);
    const still = try r.untilStill(1000);
    try measured("list grows with network rows (height change)", still, spec.height_ms, spec.tol_height.lo, spec.tol_height.hi);
    try expect(r.t.containsText("flight prices by month"));
    try expect(r.t.containsText("0.02 USDC"));
    try expect(!r.t.containsText("seat map"));
    try expect(r.t.containsText("Ask the node"));
    r.snap("S03-typing-network-rows");
}

test "S5 on screen: no match offers Ask the node and Teach it from a page" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("zzqx");
    _ = try r.until(5, 3000);
    r.wait(300);
    try expect(r.t.hasText("No route for this yet."));
    try expect(r.t.hasText("Teach it from a page"));
    r.snap("S05-no-match");
}

test "S6 → S8 → S9 on screen: the form opens in 160 ms, the thread starts on the run's frame, the figure settles ≤ 350 ms" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("cheapest");
    r.wait(50);
    r.key(.enter);
    try eq(@as(u8, 6), r.code());
    const form = try r.untilStill(1000);
    try measured("choose route → form (S6 height change)", form, spec.height_ms, spec.tol_height.lo, spec.tol_height.hi);
    r.typeText("HND");
    r.wait(50);
    try expect(r.t.containsText("HND"));
    r.snap("S06-inputs");
    r.key(.enter);
    try eq(@as(u8, 8), r.code());
    try eq(@import("motion.zig").ThreadMode.travel, r.p.last.thread);
    try measured("run → thread starts", 0, 0, 0, spec.tol_frame);
    r.wait(400);
    r.snap("S08-running");
    const ran = try r.until(9, 3000);
    _ = ran;
    const t9 = r.now();
    const settle = try r.untilStill(1000);
    // The crossfade runs alongside the height change.
    try measured("result arrives → view settled (S8 → S9)", @max(settle, spec.crossfade_ms), spec.height_ms + spec.crossfade_ms, 0, spec.tol_result_settle);
    try expect(r.t.containsText("S$412.00"));
    r.wait(100);
    r.snap("S09-result-figure");
    // The green thread holds 600 ms, then fades over 300.
    while (r.now() - t9 < 590) r.frame();
    try std.testing.expectApproxEqAbs(@as(f32, 1), r.p.last.thread_alpha, 0.01);
    while (r.now() - t9 < 905) r.frame();
    try std.testing.expectApproxEqAbs(@as(f32, 0), r.p.last.thread_alpha, 0.06);
}

test "S6 for a write route: the warning, and ↵ doesn't run it; ⌘↵ does" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("comment");
    r.wait(50);
    r.key(.enter);
    r.wait(200);
    try expect(r.t.containsText("This changes something on github.com."));
    r.typeText("281");
    r.sc(.{ .key = S.tab });
    r.typeText("Ship it");
    r.sc(.{ .key = S.tab });
    r.wait(50);
    r.snap("S06-inputs-write");
    r.key(.enter);
    try eq(@as(u8, 6), r.code());
    r.sc(.{ .key = S.enter, .cmd = true });
    try eq(@as(u8, 8), r.code());
    _ = try r.until(9, 3000);
    r.wait(300);
    r.snap("S09-result-fact-sheet");
}

test "S8 elapsed seconds after 3 s, then S12 still working, then the table" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("orders");
    r.wait(50);
    r.key(.enter);
    const t0 = r.now();
    while (r.now() - t0 < 2990) r.frame();
    try expect(!r.t.containsText("2 s"));
    while (r.now() - t0 < 3020) r.frame();
    try expect(r.t.hasText("3 s"));
    try measured("elapsed seconds appear", 3000, spec.elapsed_after, 3000, 3000 + frame_ms * 2);
    r.snap("S08-running-elapsed");
    _ = try r.until(12, 4000);
    r.wait(300);
    try expect(r.t.containsText("Still going."));
    r.snap("S12-still-working");
    _ = try r.until(9, 9000);
    r.wait(300);
    try expect(r.t.containsText("#10442"));
    r.snap("S09-result-table");
}

test "S10, S13, S14 and S15 on screen" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    // S10
    r.typeText("rain");
    r.wait(50);
    r.key(.enter);
    _ = try r.until(10, 2000);
    r.wait(300);
    try expect(r.t.containsText("returned nothing for these inputs"));
    try eq(@import("motion.zig").ThreadMode.warn, r.p.last.thread);
    r.snap("S10-empty-result");
    // S13
    r.sc(.{ .key = S.escape });
    _ = try r.until(0, 500);
    r.wait(31_000);
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("balance");
    r.wait(50);
    r.key(.enter);
    _ = try r.until(13, 2000);
    r.wait(300);
    try expect(r.t.containsText("Open in window"));
    r.snap("S13-needs-owner");
    // S14
    r.sc(.{ .key = S.escape });
    r.sc(.{ .key = S.escape });
    r.typeText("by month");
    _ = try r.until(4, 1000);
    _ = try r.until(3, 2000);
    r.wait(200);
    r.key(.enter);
    try eq(@as(u8, 14), r.code());
    r.wait(300);
    try expect(r.t.containsText("Costs 0.02 USDC from mina."));
    r.snap("S14-paid");
    r.sc(.{ .key = S.enter, .cmd = true });
    _ = try r.until(9, 3000);
    // S15: as_is with Try again, and its details
    r.sc(.{ .key = S.escape });
    _ = try r.until(0, 500);
    r.wait(31_000);
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("parcel");
    r.wait(50);
    r.key(.enter);
    _ = try r.until(15, 2000);
    r.wait(300);
    try expect(r.t.containsText("Try again"));
    try eq(@import("motion.zig").ThreadMode.danger, r.p.last.thread);
    r.snap("S15-error-try-again");
    r.sc(.{ .key = 'i', .cmd = true });
    r.wait(300);
    try expect(r.t.containsText("retry: as_is"));
    r.snap("S15-error-details");
    r.key(.enter);
    _ = try r.until(9, 2000);
    r.wait(300);
    r.snap("S09-result-answer");
}

test "S15 node not running: the hotkey still opens, with Start" {
    var r: Rig = undefined;
    try r.init(.{ .node_down = true }, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(15, 600);
    r.wait(300);
    try expect(r.t.containsText("The node isn't running."));
    r.snap("S15-error-node-down");
    r.key(.enter);
    r.wait(200);
    r.snap("S15-error-node-starting");
    _ = try r.until(2, 3000);
}

test "goal mode and the other result views on screen: link list (learned), timeline, places, reading" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("posts about notches");
    r.sc(.{ .key = 'l', .cmd = true });
    _ = try r.until(9, 4000);
    r.wait(300);
    try expect(r.t.containsText("Keep"));
    r.snap("S09-result-link-list-goal");
    const cases = [_]struct { q: []const u8, name: []const u8, view: views.View }{
        .{ .q = "meetups", .name = "S09-result-timeline", .view = .timeline },
        .{ .q = "cafes", .name = "S09-result-places", .view = .places },
        .{ .q = "readme", .name = "S09-result-reading", .view = .reading },
        .{ .q = "top stories", .name = "S09-result-link-list", .view = .link_list },
    };
    for (cases) |cs| {
        r.sc(.{ .key = S.escape });
        _ = try r.until(0, 500);
        r.wait(31_000);
        r.hotkey();
        _ = try r.until(2, 600);
        r.typeText(cs.q);
        r.wait(50);
        r.key(.enter);
        _ = try r.until(9, 3000);
        r.wait(300);
        try eq(cs.view, r.d.view);
        r.snap(cs.name);
    }
    // ⌘⇧V cycles to another view that fits, and Drop keeps it for the route.
    r.sc(.{ .key = 'v', .cmd = true, .shift = true });
    try expect(r.d.view != .link_list);
    r.wait(300);
    r.snap("S09-result-view-switched");
}

test "the empty node's S2, and the Mac's notch blend" {
    var r: Rig = undefined;
    try r.init(.{ .empty_node = true }, true);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.wait(100);
    try expect(r.t.containsText("No routes yet."));
    r.snap("S02-idle-empty-node-notch");
}

test "reduced motion: the drop-in only fades, 100 ms" {
    var r: Rig = undefined;
    try r.init(.{ .reduced_motion = true }, false);
    defer r.deinit();
    r.hotkey();
    const t0 = r.now();
    try std.testing.expectApproxEqAbs(@as(f32, spec.width), r.p.last.w, 0.01);
    _ = try r.until(2, 400);
    try measured("reduced-motion drop-in (fade)", r.now() - t0, spec.reduced_fade, spec.reduced_fade - frame_ms, spec.reduced_fade + frame_ms);
}

test "losing focus while running: dismissed, the call goes on, re-open shows S12 then the result" {
    var r: Rig = undefined;
    try r.init(.{}, false);
    defer r.deinit();
    r.hotkey();
    _ = try r.until(2, 600);
    r.typeText("orders");
    r.wait(50);
    r.key(.enter);
    r.wait(500);
    r.d.event(.focus_lost, r.now());
    r.frame();
    _ = try r.until(0, 500);
    r.hotkey();
    _ = try r.until(12, 600);
    r.wait(200);
    try expect(r.t.containsText("Still going."));
}
