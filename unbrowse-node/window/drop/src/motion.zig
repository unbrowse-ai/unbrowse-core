//! Drop's motion as pure functions of time: the curve, the drop-in, the dismiss, the row cascade, height changes
//! and the thread. No nanoui here: the panel draws what these return, and the tests check them against the spec.
const std = @import("std");
const spec = @import("spec.zig");

pub fn clamp01(v: f64) f64 {
    return std.math.clamp(v, 0, 1);
}

pub fn lerp(a: f32, b: f32, t: f64) f32 {
    return a + (b - a) * @as(f32, @floatCast(t));
}

/// cubic-bezier(x1, y1, x2, y2) at progress `t` (CSS's): solve x(u) = t, return y(u).
pub fn bezier(x1: f64, y1: f64, x2: f64, y2: f64, t: f64) f64 {
    if (t <= 0) return 0;
    if (t >= 1) return 1;
    const cx = 3 * x1;
    const bx = 3 * (x2 - x1) - cx;
    const ax = 1 - cx - bx;
    const cy = 3 * y1;
    const by = 3 * (y2 - y1) - cy;
    const ay = 1 - cy - by;
    var u = t;
    // Newton first, bisection where the slope is flat.
    var i: usize = 0;
    while (i < 8) : (i += 1) {
        const x = ((ax * u + bx) * u + cx) * u - t;
        if (@abs(x) < 1e-7) break;
        const dx = (3 * ax * u + 2 * bx) * u + cx;
        if (@abs(dx) < 1e-6) break;
        u -= x / dx;
    }
    if (u < 0 or u > 1 or @abs(((ax * u + bx) * u + cx) * u - t) > 1e-5) {
        var lo: f64 = 0;
        var hi: f64 = 1;
        u = t;
        var j: usize = 0;
        while (j < 40) : (j += 1) {
            const x = ((ax * u + bx) * u + cx) * u;
            if (@abs(x - t) < 1e-7) break;
            if (x < t) lo = u else hi = u;
            u = (lo + hi) / 2;
        }
    }
    return ((ay * u + by) * u + cy) * u;
}

/// The window's one curve, `look.ease`: bezier(.16, 1, .3, 1), fast out, soft landing.
pub fn ease(p: f64) f64 {
    return bezier(0.16, 1, 0.3, 1, clamp01(p));
}

/// The curve reversed, accelerating in: the dismiss's.
pub fn easeIn(p: f64) f64 {
    return 1 - ease(1 - clamp01(p));
}

/// The panel's shape and what shows in it at one moment.
pub const Geom = struct {
    w: f32,
    h: f32,
    /// How far up the ink has filled the black notch shape, 0..1 (drop-in only; 1 after).
    ink: f32 = 1,
    /// The content's opacity (input row, list, footer).
    content: f32 = 1,
    /// The input's text and caret are drawn (from 120 ms into the drop-in).
    caret: bool = true,
    visible: bool = true,
};

/// The drop-in at `t` ms after the hotkey, growing to `h_target` (the opening state's height).
pub fn dropIn(t: f64, h_target: f32, reduced: bool) Geom {
    if (reduced) {
        return .{ .w = spec.width, .h = h_target, .content = @floatCast(clamp01(t / spec.reduced_fade)), .caret = true };
    }
    const p = ease(t / spec.drop_grow);
    return .{
        .w = lerp(spec.notch_w, spec.width, p),
        .h = lerp(spec.notch_h, h_target, p),
        .ink = @floatCast(clamp01(t / spec.drop_grow)),
        // The input row's text arrives with the caret; the shape itself carries the first 120 ms.
        .content = @floatCast(clamp01((t - spec.drop_caret) / 60)),
        .caret = t >= spec.drop_caret,
    };
}

/// The dismiss at `t` ms after it began, from the shape `from_w` × `from_h`.
pub fn dismiss(t: f64, from_w: f32, from_h: f32, reduced: bool) Geom {
    if (reduced) {
        const a: f32 = @floatCast(1 - clamp01(t / spec.reduced_fade));
        return .{ .w = from_w, .h = from_h, .content = a, .ink = 1, .visible = t < spec.reduced_fade };
    }
    const shrink = easeIn((t - spec.dismiss_shrink_from) / (spec.dismiss_total - spec.dismiss_shrink_from));
    return .{
        .w = lerp(from_w, spec.notch_w, shrink),
        .h = lerp(from_h, spec.notch_h, shrink),
        .content = @floatCast(1 - clamp01(t / spec.dismiss_fade)),
        .visible = t < spec.dismiss_total,
    };
}

/// When row `i` of `n` rises in the drop-in: start and duration in ms. The cascade always spans 160–260 (§3's
/// window): the spec's 30 ms stagger and 100 ms each where they fit, both shortened together where they don't.
pub fn rowWindow(i: usize, n: usize) struct { start: f64, ms: f64 } {
    const span = spec.rows_to - spec.rows_from;
    if (n <= 1) return .{ .start = spec.rows_from, .ms = span };
    const gaps: f64 = @floatFromInt(n - 1);
    // Half the window at most goes to the stagger, so each row still moves for at least half of it.
    const stagger = @min(spec.row_stagger, (span / 2) / gaps);
    const ms = @min(spec.row_ms, span - gaps * stagger);
    return .{ .start = spec.rows_from + @as(f64, @floatFromInt(i)) * stagger, .ms = ms };
}

pub const Rise = struct { dy: f32, alpha: f32 };

/// Row `i` of `n` at `t` ms into the drop-in: 8 pt below its place and faded, rising into it.
pub fn rowRise(t: f64, i: usize, n: usize, reduced: bool) Rise {
    if (reduced) return .{ .dy = 0, .alpha = 1 };
    const win = rowWindow(i, n);
    const p = ease((t - win.start) / win.ms);
    return .{ .dy = spec.row_rise * @as(f32, @floatCast(1 - p)), .alpha = @floatCast(clamp01((t - win.start) / win.ms)) };
}

/// A height change started at `at` from `from` to `to`, at `now`: 160 ms, `ease`, bottom edge moving.
pub fn height(now: f64, at: f64, from: f32, to: f32, reduced: bool) f32 {
    if (reduced) return to;
    return lerp(from, to, ease((now - at) / spec.height_ms));
}

/// How far a crossfade or fade started at `at` is at `now`, 0..1, over `ms`.
pub fn fade(now: f64, at: f64, ms: f64) f32 {
    return @floatCast(clamp01((now - at) / ms));
}

pub const ThreadMode = enum { off, travel, success, warn, danger };

/// What the thread shows: a segment from `x0` to `x1` (0..1 of the panel's width), in its mode's colour.
pub const Thread = struct { mode: ThreadMode, x0: f32 = 0, x1: f32 = 1, alpha: f32 = 1 };

/// The thread `t` ms after its mode began. Travelling: a segment sweeping left to right, again and again, from
/// the first frame (t = 0 already shows it). Success: held 600 ms, then faded over 300. Warn and danger stay.
pub fn thread(mode: ThreadMode, t: f64, panel_w: f32) Thread {
    switch (mode) {
        .off => return .{ .mode = .off, .alpha = 0 },
        .travel => {
            const seg = spec.thread_seg / panel_w;
            const phase: f32 = @floatCast(@mod(t, spec.thread_sweep) / spec.thread_sweep);
            // The segment enters from the left edge and leaves past the right.
            const head = phase * (1 + seg);
            return .{ .mode = .travel, .x0 = @max(0, head - seg), .x1 = @min(1, head + 0.0001) };
        },
        .success => {
            const a: f32 = @floatCast(1 - clamp01((t - spec.outcome_hold) / spec.outcome_fade));
            return .{ .mode = .success, .alpha = a };
        },
        .warn, .danger => return .{ .mode = mode },
    }
}
