//! The pure core against the spec: §3/§4 timings from the motion functions, every §2 state reached through the
//! machine with the mocked node, and the §6 view rule on every mocked result.
const std = @import("std");
const spec = @import("spec.zig");
const motion = @import("motion.zig");
const machine = @import("machine.zig");
const views = @import("views.zig");
const mock = @import("mock.zig");
const Drop = machine.Drop;
const expect = std.testing.expect;
const eq = std.testing.expectEqual;

fn approx(a: f32, b: f32) !void {
    if (@abs(a - b) > 0.01) {
        std.debug.print("expected {d}, got {d}\n", .{ b, a });
        return error.TestExpectedApproxEq;
    }
}

/// Runs the machine at 60 fps from `from` to `to` ms; returns the last frame's time.
fn run(d: *Drop, from: f64, to: f64) f64 {
    var t = from;
    while (t < to) : (t += 1000.0 / 60.0) d.tick(t);
    d.tick(to);
    return to;
}

test "the curve is the window's: bezier(.16, 1, .3, 1), quick out, soft landing" {
    try eq(@as(f64, 0), motion.ease(0));
    try eq(@as(f64, 1), motion.ease(1));
    try expect(motion.ease(0.25) > 0.7);
    var last: f64 = 0;
    var i: usize = 1;
    while (i <= 100) : (i += 1) {
        const v = motion.ease(@as(f64, @floatFromInt(i)) / 100);
        try expect(v >= last - 1e-9);
        last = v;
    }
    try expect(motion.easeIn(0.25) < 0.3);
}

test "drop-in (§3): 200×32 black at 0, caret at 120, 640 wide at 200, settled at 260" {
    const h: f32 = 302;
    const g0 = motion.dropIn(0, h, false);
    try approx(g0.w, spec.notch_w);
    try approx(g0.h, spec.notch_h);
    try approx(g0.ink, 0);
    try expect(!g0.caret);
    try expect(!motion.dropIn(119, h, false).caret);
    try expect(motion.dropIn(120, h, false).caret);
    const g200 = motion.dropIn(200, h, false);
    try approx(g200.w, spec.width);
    try approx(g200.h, h);
    try approx(g200.ink, 1);
    // Width and height grow together, on the curve: most of the way by 100 ms.
    const g100 = motion.dropIn(100, h, false);
    try expect(g100.w > 560 and g100.w < 640);
}

test "idle rows rise in between 160 and 260 ms, 8 pt up and faded, staggered" {
    var n: usize = 1;
    while (n <= spec.max_rows) : (n += 1) {
        for (0..n) |i| {
            const w = motion.rowWindow(i, n);
            try expect(w.start >= spec.rows_from);
            try expect(w.start + w.ms <= spec.rows_to + 1e-9);
            const r0 = motion.rowRise(w.start, i, n, false);
            try approx(r0.dy, spec.row_rise);
            try approx(r0.alpha, 0);
            const r1 = motion.rowRise(spec.rows_to, i, n, false);
            try approx(r1.dy, 0);
            try approx(r1.alpha, 1);
        }
    }
    // Two rows keep the spec's 30 ms stagger.
    try eq(@as(f64, 190), motion.rowWindow(1, 2).start);
    // One row gets the whole window, with the spec's 100 ms.
    try eq(@as(f64, 100), motion.rowWindow(0, 1).ms);
}

test "dismiss (§3): content gone by 80 ms, shape back to 200×32 at 180, then hidden" {
    const g0 = motion.dismiss(0, 640, 302, false);
    try approx(g0.content, 1);
    try approx(g0.w, 640);
    try approx(motion.dismiss(80, 640, 302, false).content, 0);
    // The shape holds until 40 ms, then accelerates in.
    try approx(motion.dismiss(40, 640, 302, false).w, 640);
    const g110 = motion.dismiss(110, 640, 302, false);
    try expect(g110.w > 420);
    const g180 = motion.dismiss(180, 640, 302, false);
    try approx(g180.w, spec.notch_w);
    try approx(g180.h, spec.notch_h);
    try expect(!g180.visible);
    try expect(motion.dismiss(179, 640, 302, false).visible);
}

test "reduced motion: sizes jump, content fades 100 ms" {
    const g = motion.dropIn(0, 300, true);
    try approx(g.w, spec.width);
    try approx(g.h, 300);
    try approx(g.content, 0);
    try approx(motion.dropIn(100, 300, true).content, 1);
    try expect(!motion.dismiss(100, 640, 300, true).visible);
    try approx(motion.height(0, 0, 100, 300, true), 300);
}

test "the thread travels from the first frame, holds green 600 ms then fades 300, warn and danger stay" {
    const t0 = motion.thread(.travel, 0, 640);
    try expect(t0.x1 > t0.x0);
    const t1 = motion.thread(.travel, 500, 640);
    try expect(t1.x0 > t0.x0);
    try approx(motion.thread(.success, 599, 640).alpha, 1);
    try approx(motion.thread(.success, 750, 640).alpha, 0.5);
    try approx(motion.thread(.success, 900, 640).alpha, 0);
    try approx(motion.thread(.danger, 60_000, 640).alpha, 1);
}

fn opened(d: *Drop) f64 {
    d.event(.hotkey, 0);
    return run(d, 0, 300);
}

test "S0 → S1 → S2: the hotkey drops the panel in, open and settled at 260 ms" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    try eq(@as(u8, 0), d.code());
    d.event(.hotkey, 0);
    try eq(@as(u8, 1), d.code());
    var out: [8]machine.Effect = undefined;
    try expect(d.takeEffects(&out)[0] == .show);
    d.tick(250);
    try eq(@as(u8, 1), d.code());
    d.tick(260);
    try eq(@as(u8, 2), d.code());
    // Six idle rows: recent first (Hacker News ran 2 min ago).
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    try eq(@as(usize, 6), rs.len);
    try expect(std.mem.eql(u8, rs[0].route.?.id, "r-hn"));
    try approx(d.geom(260).h, d.targetHeight());
}

test "keys typed during the drop-in are kept (no lost keystrokes)" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    d.event(.hotkey, 0);
    d.event(.{ .chars = "fl" }, 30);
    d.event(.{ .chars = "ight" }, 70);
    try expect(std.mem.eql(u8, d.q(), "flight"));
    try expect(!d.geom(100).caret);
    try expect(d.geom(120).caret);
}

test "S3 → S4 after a 250 ms pause; network rows join below, over-maximum fees left out" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    d.event(.{ .chars = "flight" }, t);
    try eq(@as(u8, 3), d.code());
    d.tick(t + 249);
    try eq(@as(u8, 3), d.code());
    d.tick(t + 250);
    try eq(@as(u8, 4), d.code());
    try eq(motion.ThreadMode.travel, d.thread_mode);
    t += 250;
    d.tick(t + mock.network_ms - 1);
    try eq(@as(u8, 4), d.code());
    d.tick(t + mock.network_ms);
    try eq(@as(u8, 3), d.code());
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    var net: usize = 0;
    for (rs) |r| if (r.network) {
        net += 1;
        try expect(r.route.?.fee <= mock.per_call_max);
    };
    try eq(@as(usize, 1), net); // flight prices by month; the 0.40 seat map isn't offered
    try eq(machine.RowKind.ask, rs[rs.len - 1].kind);
}

test "S5: nothing matches → Ask the node and Teach it from a page" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    const t = opened(&d);
    d.event(.{ .chars = "zzqx" }, t);
    _ = run(&d, t, t + 1300);
    try eq(@as(u8, 5), d.code());
    d.event(.down, t + 1400);
    d.event(.enter, t + 1400);
    try expect(d.teach);
    try eq(@as(usize, 0), d.qlen);
    d.event(.{ .chars = "https://lobste.rs" }, t + 1500);
    d.event(.enter, t + 1600);
    try eq(@as(u8, 8), d.code());
}

fn find(d: *Drop, now: f64, query: []const u8) f64 {
    d.event(.{ .chars = query }, now);
    return run(d, now, now + 300);
}

test "S6 → S8 → S9: a route needing an input asks for it, runs on ↵, the result is a figure" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "cheapest");
    d.event(.enter, t);
    try eq(@as(u8, 6), d.code());
    try eq(@as(usize, 1), d.field); // "to": "from" has a default
    try expect(std.mem.eql(u8, d.value(0), "SIN"));
    try expect(std.mem.eql(u8, d.value(2), "economy"));
    d.event(.right, t);
    d.event(.tab, t);
    d.event(.right, t);
    try expect(std.mem.eql(u8, d.value(2), "premium"));
    d.event(.shift_tab, t);
    d.event(.{ .chars = "HND" }, t);
    d.event(.enter, t + 10);
    try eq(@as(u8, 8), d.code());
    try eq(motion.ThreadMode.travel, d.thread_mode);
    try eq(@as(f64, t + 10), d.thread_at); // the thread starts on the run's own frame
    try expect(d.elapsed(t + 10 + 999) == null);
    d.tick(t + 1100);
    try eq(@as(u8, 8), d.code());
    d.tick(t + 10 + 1180);
    try eq(@as(u8, 9), d.code());
    try eq(views.View.figure, d.view);
    try eq(motion.ThreadMode.success, d.thread_mode);
}

test "a write route shows its warning and runs only on ⌘↵" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "comment");
    d.event(.enter, t);
    try eq(@as(u8, 6), d.code());
    d.event(.{ .chars = "281" }, t);
    d.event(.tab, t);
    d.event(.{ .chars = "Looks good" }, t);
    d.event(.tab, t);
    d.event(.enter, t);
    try eq(@as(u8, 6), d.code());
    try expect(d.noteShown(t) != null);
    d.event(.cmd_enter, t);
    try eq(@as(u8, 8), d.code());
    // A write can't be cancelled once sent.
    d.event(.cancel, t + 5);
    try eq(@as(u8, 8), d.code());
    _ = run(&d, t, t + 1000);
    try eq(@as(u8, 9), d.code());
    try eq(views.View.fact_sheet, d.view);
}

test "⌘. cancels a read call; elapsed seconds show after 3 s" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "orders");
    d.event(.enter, t);
    try eq(@as(u8, 8), d.code());
    try expect(d.elapsed(t + 2999) == null);
    try eq(@as(?u32, 3), d.elapsed(t + 3000));
    d.event(.cancel, t + 3100);
    try expect(d.call == null);
    try eq(@as(u8, 3), d.code());
}

test "S8 → S12 → S9: still working at 6 s, the result at 14 s" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "orders");
    d.event(.enter, t);
    _ = run(&d, t, t + 6000);
    try eq(@as(u8, 12), d.code());
    try eq(motion.ThreadMode.travel, d.thread_mode);
    _ = run(&d, t + 6000, t + 14000);
    try eq(@as(u8, 9), d.code());
    try eq(views.View.table, d.view);
}

test "S10: the route answered empty; inputs editable, ⌘R runs again" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "rain");
    d.event(.enter, t);
    _ = run(&d, t, t + 700);
    try eq(@as(u8, 10), d.code());
    try eq(motion.ThreadMode.warn, d.thread_mode);
    d.event(.backspace, t + 800);
    try expect(std.mem.eql(u8, d.value(0), "Pulau Ubi"));
    d.event(.run_again, t + 900);
    try eq(@as(u8, 8), d.code());
}

test "S13: needs the owner → Open in window hands off and dismisses; the window's done reruns it, notified when hidden" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "balance");
    d.event(.enter, t);
    t = run(&d, t, t + 1000);
    try eq(@as(u8, 13), d.code());
    var out: [8]machine.Effect = undefined;
    _ = d.takeEffects(&out);
    d.event(.enter, t);
    const effs = d.takeEffects(&out);
    try expect(effs[0] == .open_window);
    try eq(@as(u8, 11), d.code());
    t = run(&d, t, t + 200);
    try eq(@as(u8, 0), d.code());
    _ = run(&d, t, t + mock.window_done_ms + 1000);
    var notified = false;
    for (d.takeEffects(&out)) |e| notified = notified or e == .notify;
    try expect(notified);
    try eq(machine.State.s9_result, d.state);
}

test "S14: a paid network route asks first and runs on ⌘↵" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "by month");
    t = run(&d, t, t + 1000);
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    try expect(rs[0].network);
    d.event(.enter, t);
    try eq(@as(u8, 14), d.code());
    d.event(.enter, t);
    try eq(@as(u8, 14), d.code());
    d.event(.cmd_enter, t);
    try eq(@as(u8, 8), d.code());
    _ = run(&d, t, t + 1400);
    try eq(@as(u8, 9), d.code());
}

test "S15: 402 over the maximum, as_is → Try again, check_first, never, 409 → pick the site" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    // 402
    t = find(&d, t, "stock");
    t = run(&d, t, t + 1000);
    d.event(.enter, t);
    try eq(@as(u8, 14), d.code());
    d.event(.cmd_enter, t);
    t = run(&d, t, t + 600);
    try eq(@as(u8, 15), d.code());
    try eq(machine.ErrKind.over_max, d.err);
    try eq(@as(usize, 0), d.rowCount());
    // as_is: Try again works the second time. (Re-opened after 30 s, so it opens fresh at S2.)
    d.event(.escape, t);
    t = run(&d, t, t + 200) + 31_000;
    d.event(.hotkey, t);
    t = run(&d, t, t + 300);
    t = find(&d, t, "parcel");
    d.event(.enter, t);
    t = run(&d, t, t + 800);
    try eq(machine.ErrKind.as_is, d.err);
    try eq(@as(usize, 1), d.rowCount());
    try eq(motion.ThreadMode.danger, d.thread_mode);
    d.event(.details, t);
    try expect(d.details);
    d.event(.escape, t);
    try expect(!d.details);
    d.event(.enter, t);
    t = run(&d, t, t + 800);
    try eq(@as(u8, 9), d.code());
    try eq(views.View.answer, d.view);
    // never: no retry.
    d.event(.escape, t);
    t = run(&d, t, t + 200) + 31_000;
    d.event(.hotkey, t);
    t = run(&d, t, t + 300);
    t = find(&d, t, "draft");
    d.event(.enter, t);
    d.event(.cmd_enter, t);
    t = run(&d, t, t + 600);
    try eq(machine.ErrKind.never, d.err);
    try eq(@as(usize, 0), d.rowCount());
    d.event(.run_again, t);
    try eq(@as(u8, 15), d.code());
}

test "goal mode: Ask the node learns a route and shows it as Used … with Keep; 409 asks for the site" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    d.event(.{ .chars = "posts about notches" }, t);
    d.event(.goal_now, t + 20);
    try eq(@as(u8, 8), d.code());
    t = run(&d, t, t + 2500);
    try eq(@as(u8, 9), d.code());
    try expect(d.route.?.learned);
    try eq(views.View.link_list, d.view);
    d.event(.escape, t);
    t = run(&d, t, t + 200);
    t += 31_000;
    d.event(.hotkey, t);
    t = run(&d, t, t + 300);
    d.event(.{ .chars = "news today" }, t);
    d.event(.goal_now, t);
    try eq(@as(u8, 15), d.code());
    try eq(machine.ErrKind.several_sites, d.err);
    try eq(@as(usize, 3), d.rowCount());
    d.event(.down, t);
    d.event(.enter, t);
    try eq(@as(u8, 8), d.code());
    try expect(std.mem.eql(u8, d.goal_site, "lobste.rs"));
}

test "node not running: the hotkey still opens, at S15 with Start; started, it goes to S2" {
    var d = Drop.init(std.testing.allocator, .{ .node_down = true });
    defer d.deinit();
    const t = opened(&d);
    try eq(@as(u8, 15), d.code());
    try eq(machine.ErrKind.node_down, d.err);
    d.event(.enter, t);
    try eq(motion.ThreadMode.travel, d.thread_mode);
    _ = run(&d, t, t + mock.node_start_ms + 20);
    try eq(@as(u8, 2), d.code());
}

test "losing focus while running dismisses; the call goes on, notifies, and re-opening within 30 s shows the result" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "meetups");
    d.event(.enter, t);
    try eq(@as(u8, 8), d.code());
    d.event(.focus_lost, t + 100);
    try eq(@as(u8, 11), d.code());
    try eq(machine.State.s12_still_working, d.state);
    _ = run(&d, t + 100, t + 290);
    try eq(@as(u8, 0), d.code());
    _ = run(&d, t + 290, t + 1100);
    var out: [8]machine.Effect = undefined;
    var notified = false;
    for (d.takeEffects(&out)) |e| notified = notified or e == .notify;
    try expect(notified);
    d.event(.hotkey, t + 5000);
    _ = run(&d, t + 5000, t + 5300);
    try eq(@as(u8, 9), d.code());
    try eq(views.View.timeline, d.view);
}

test "re-opening within 30 s restores the query and state; after 30 s it opens empty at S2" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "cheapest");
    d.event(.enter, t);
    d.event(.{ .chars = "HN" }, t);
    d.event(.hotkey, t);
    t = run(&d, t, t + 200);
    d.event(.hotkey, t + 29_000);
    t = run(&d, t + 29_000, t + 29_300);
    try eq(@as(u8, 6), d.code());
    try expect(std.mem.eql(u8, d.value(1), "HN"));
    d.event(.hotkey, t);
    t = run(&d, t, t + 200);
    d.event(.hotkey, t + 30_100);
    _ = run(&d, t + 30_100, t + 30_400);
    try eq(@as(u8, 2), d.code());
    try eq(@as(usize, 0), d.qlen);
}

test "Esc steps back one state, and dismisses from S2, S9, S10, S15" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "cheapest");
    d.event(.enter, t);
    try eq(@as(u8, 6), d.code());
    d.event(.escape, t);
    try eq(@as(u8, 3), d.code());
    d.event(.escape, t);
    try eq(@as(u8, 2), d.code());
    d.event(.escape, t);
    try eq(@as(u8, 11), d.code());
}

test "⌘1–⌘6 run the nth recent route, skipping write routes" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    const t = opened(&d);
    var buf: [24]machine.Row = undefined;
    const rs = d.rows(&buf);
    var wi: ?u8 = null;
    for (rs, 0..) |r, i| if (r.route.?.write) {
        wi = @intCast(i);
    };
    d.event(.{ .recent = wi.? }, t);
    try eq(@as(u8, 2), d.code());
    d.event(.{ .recent = 0 }, t);
    try eq(@as(u8, 8), d.code());
}

test "a height change takes 160 ms with the top pinned, from wherever the panel is" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "cheapest");
    const before = d.heightAt(t);
    d.event(.enter, t);
    const target = d.targetHeight();
    try expect(target != before);
    try approx(d.heightAt(t), before);
    try expect(d.heightAt(t + 80) != target);
    try approx(d.heightAt(t + spec.height_ms), target);
    try eq(@as(f32, spec.width), d.geom(t + 80).w);
}

test "the panel never grows past the lesser of 560 pt and 62% of the screen" {
    var d = Drop.init(std.testing.allocator, .{ .screen_h = 800 });
    defer d.deinit();
    try approx(d.maxHeight(), 496);
    var d2 = Drop.init(std.testing.allocator, .{ .screen_h = 1440 });
    defer d2.deinit();
    try approx(d2.maxHeight(), 560);
}

test "§6: every mocked result picks its view by the rule" {
    const cases = .{
        .{ "r-hn", views.View.link_list },
        .{ "r-crates", views.View.table },
        .{ "r-orders", views.View.table },
        .{ "r-meetups", views.View.timeline },
        .{ "r-cafes", views.View.places },
        .{ "r-flight", views.View.figure },
        .{ "r-readme", views.View.reading },
        .{ "r-open", views.View.answer },
        .{ "r-comment", views.View.fact_sheet },
        .{ "r-rain", views.View.empty },
    };
    var arena = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer arena.deinit();
    inline for (cases) |c| {
        var r: ?mock.Route = null;
        for (mock.own) |o| if (std.mem.eql(u8, o.id, c[0])) {
            r = o;
        };
        const v = try std.json.parseFromSliceLeaky(std.json.Value, arena.allocator(), r.?.result, .{});
        var fb: [views.max_fields]views.Field = undefined;
        const p = views.pick(v.object.get("data").?, views.fieldsOf(v, &fb));
        if (p.view != c[1]) {
            std.debug.print("{s}: picked {s}, want {s}\n", .{ c[0], @tagName(p.view), @tagName(c[1]) });
            return error.WrongView;
        }
    }
}

test "§6 values by kind: money, number, date, link, true/false, list" {
    var buf: [64]u8 = undefined;
    try expect(std.mem.eql(u8, views.format(.{ .integer = 512340221 }, .number, 0, &buf).?, "512,340,221"));
    try expect(std.mem.eql(u8, views.format(.{ .string = "https://github.com/a/b" }, .link, 0, &buf).?, "github.com"));
    try expect(std.mem.eql(u8, views.format(.{ .bool = true }, .boolean, 0, &buf).?, "✓"));
    try expect(std.mem.eql(u8, views.format(.{ .string = "2026-11-23T06:00:00Z" }, .date, mock.now_unix, &buf).?, "3 h ago"));
    try expect(views.format(.null, .text, 0, &buf) == null);
    var lb: [32]u8 = undefined;
    try expect(std.mem.eql(u8, views.label("cheapest.price_usd", &lb), "Price usd"));
}

// Step 6 of the Drop programme (side-by-side of the running panel against ux-spec §2): the live trace drew the
// danger thread through the whole drop-in of a node-down open, and a result collected while hidden lit its green
// before the panel was there (spotlight.sh and live.sh traces, 2026-11-23, step6/RESULTS.md F1, F2).
test "S1: the thread stays off through the drop-in, also when Drop opens at S15 or at a result (§2 S1)" {
    var d = Drop.init(std.testing.allocator, .{ .node_down = true });
    defer d.deinit();
    d.event(.hotkey, 0);
    var t: f64 = 0;
    while (t < spec.drop_total - 1) : (t += 1000.0 / 60.0) {
        d.tick(t);
        try eq(@as(u8, 1), d.code());
        try eq(@as(f32, 0), d.threadAt(t, spec.width).alpha);
    }
    _ = run(&d, t, spec.drop_total + 20);
    try eq(@as(u8, 15), d.code());
    const th = d.threadAt(spec.drop_total + 20, spec.width);
    try eq(motion.ThreadMode.danger, th.mode);
    try eq(@as(f32, 1), th.alpha);
}

test "a result that lands while Drop is hidden holds its green 600 ms from when the re-open settles (§2 S9, S12)" {
    var d = Drop.init(std.testing.allocator, .{});
    defer d.deinit();
    var t = opened(&d);
    t = find(&d, t, "meetups");
    d.event(.enter, t);
    d.event(.focus_lost, t + 100);
    // Hidden by +290; the result lands while hidden, well before the owner re-opens.
    _ = run(&d, t + 100, t + 4000);
    try eq(@as(u8, 0), d.code());
    const at = t + 4000;
    d.event(.hotkey, at);
    _ = run(&d, at, at + spec.drop_total + 1);
    try eq(@as(u8, 9), d.code());
    const settled = at + spec.drop_total + 1;
    // Lit in full for the whole hold after the drop-in, then faded by hold + fade.
    try eq(@as(f32, 1), d.threadAt(settled + spec.outcome_hold - 20, spec.width).alpha);
    try eq(@as(f32, 0), d.threadAt(settled + spec.outcome_hold + spec.outcome_fade + 20, spec.width).alpha);
}
