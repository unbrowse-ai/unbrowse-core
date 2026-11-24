//! Drop's states (§2) and what moves it between them (§5, §7). Pure: time comes in as `now` (ms) with every event and
//! tick, so the tests drive it frame by frame and the panel draws it. The node is either mocked (mock.zig: the demo,
//! `--mock`, the tests) or live (`Options.live`): then every request is an effect the host carries out (`load_routes`,
//! `search`, `call`) and every answer an event (`routes`, `searched`, `answered`) read through node.zig.
//!
//! Two things make a state: the `phase` (hidden S0, dropping S1, open, dismissing S11) and, while open, the
//! content `state` (S2–S15; S7 only ever passes through). `code()` names the spec's state.
const std = @import("std");
const spec = @import("spec.zig");
const motion = @import("motion.zig");
const mock = @import("mock.zig");
const views = @import("views.zig");
const node = @import("node.zig");
const json = std.json;

pub const Route = mock.Route;

pub const Phase = enum { hidden, dropping, open, dismissing };

pub const State = enum {
    s2_idle,
    s3_typing,
    s4_searching,
    s5_no_match,
    s6_inputs,
    s8_running,
    s9_result,
    s10_empty,
    s12_still_working,
    s13_needs_owner,
    s14_paid,
    s15_error,
};

pub const ErrKind = enum { node_down, as_is, check_first, never, several_sites, over_max };

pub const RowKind = enum { route, ask, teach, site, start, try_again, open_window };

pub const Row = struct {
    kind: RowKind,
    route: ?*const Route = null,
    site: []const u8 = "",
    /// From the network search (below the hairline).
    network: bool = false,
};

pub const Effect = union(enum) {
    /// A system notification: a call finished while Drop was hidden.
    notify: []const u8,
    open_url: []const u8,
    /// Hand the route to the node window (S13, ⌘O).
    open_window: []const u8,
    /// Text to put on the clipboard (lives in `Drop.copy_buf` until the next copy).
    copy: []const u8,
    /// The panel's window should show / hide (start and end of S1 / S11).
    show,
    hide,
    /// Live: read the owner's routes (owner command `routes`); the answer comes back as `.routes`.
    load_routes,
    /// Live: the network's rows for `Drop.q()`; the answer comes back as `.searched` with this number.
    search: u32,
    /// Live: run what `Drop.ask()` says; the answer comes back as `.answered` with this number.
    call: u32,
    /// Live: start the node (S15's Start); the host then reads the routes again, and sends them as `.routes`.
    start_node,
};

/// One answer from the node: status 0 when nothing answered. The machine copies what it keeps; the host frees `body`.
pub const Reply = struct { status: u16, body: []const u8 };

pub const Event = union(enum) {
    hotkey,
    chars: []const u8,
    backspace,
    enter,
    /// ⌘↵ / Ctrl↵.
    cmd_enter,
    escape,
    up,
    down,
    left,
    right,
    tab,
    shift_tab,
    /// ⌘L: goal mode now.
    goal_now,
    /// ⌘.
    cancel,
    /// ⌘C, ⌘⇧C.
    copy,
    copy_json,
    /// ⌘R.
    run_again,
    /// ⌘O.
    open_window,
    /// ⌘I.
    details,
    /// ⌘1–⌘6 (0-based).
    recent: u8,
    /// ⌘⇧V.
    cycle_view,
    /// The panel lost key focus, or a click landed outside it.
    focus_lost,
    click_outside,
    /// A click on list row `i`.
    click_row: usize,
    /// The notification for a finished call was clicked: open at its result.
    open_result,
    /// Live: the node's answers to `load_routes`, `search` and `call`.
    routes: Reply,
    searched: struct { seq: u32, reply: Reply },
    answered: struct { seq: u32, reply: Reply },
};

/// Heights of the panel's parts, in points: the panel draws to these, and `targetHeight` adds them up.
pub const lay = struct {
    pub const row: f32 = 36;
    pub const hair: f32 = 9;
    pub const message: f32 = 44;
    pub const header: f32 = 40;
    pub const dim_line: f32 = 26;
    pub const field: f32 = 44;
    pub const warn: f32 = 28;
    pub const pad: f32 = 8;
    pub const details: f32 = 150;
    pub const link_row: f32 = 40;
    pub const table_head: f32 = 28;
    pub const table_row: f32 = 28;
    pub const day_head: f32 = 24;
    pub const place_row: f32 = 48;
    pub const card: f32 = 84;
    pub const figure: f32 = 120;
    pub const chips: f32 = 32;
    pub const reading_line: f32 = 20;
    pub const answer: f32 = 56;
    pub const fact_row: f32 = 28;
    pub const reading_chars: usize = 64;
};

pub const Options = struct {
    reduced_motion: bool = false,
    /// A node with no routes yet (S2's one line).
    empty_node: bool = false,
    /// Nothing answers on 127.0.0.1:7788 (S15 at open).
    node_down: bool = false,
    screen_h: f32 = 800,
    /// Calls the node's own routes (node.zig) instead of the mocked ones.
    live: bool = false,
};

const max_fields = 8;
const field_len = 128;

pub const Call = struct {
    route: *const Route,
    started: f64,
    due: f64,
    final: bool = false,
    goal: bool = false,
};

pub const Drop = struct {
    gpa: std.mem.Allocator,
    opts: Options,
    phase: Phase = .hidden,
    state: State = .s2_idle,
    prev_state: State = .s2_idle,
    changed_at: f64 = -1e9,

    opened_at: f64 = 0,
    dismiss_at: f64 = 0,
    dismiss_from: [2]f32 = .{ spec.width, spec.input_h },
    last_hidden_at: ?f64 = null,
    /// Rows rise in only on a drop-in that opens at S2.
    rise_rows: bool = false,

    h_from: f32 = spec.input_h,
    h_to: f32 = spec.input_h,
    h_at: f64 = -1e9,

    query: [256]u8 = undefined,
    qlen: usize = 0,
    teach: bool = false,
    sel: usize = 0,
    last_key_at: f64 = -1e9,
    search_due: ?f64 = null,
    net_due: ?f64 = null,
    net_done: bool = false,
    /// When S4's network rows arrived (for the trace).
    net_at: f64 = -1e9,

    route: ?*const Route = null,
    values: [max_fields][field_len]u8 = undefined,
    vlens: [max_fields]usize = @splat(0),
    choice: [max_fields]usize = @splat(0),
    field: usize = 0,
    paid_ok: bool = false,

    call: ?Call = null,
    tries: std.StringHashMapUnmanaged(u32) = .empty,
    window_done_at: ?f64 = null,
    node_start_at: ?f64 = null,
    node_started: bool = false,
    err: ErrKind = .node_down,
    err_text: []const u8 = "",
    goal_site: []const u8 = "",

    arena: std.heap.ArenaAllocator,
    result: ?json.Value = null,
    fields_buf: [views.max_fields]views.Field = undefined,
    picked: ?views.Picked = null,
    view: views.View = .empty,
    remembered: [16]struct { id: [80]u8, len: usize, view: views.View } = undefined,
    n_remembered: usize = 0,
    result_at: f64 = -1e9,
    rec_sel: ?usize = null,
    details: bool = false,

    thread_mode: motion.ThreadMode = .off,
    thread_at: f64 = 0,

    note: []const u8 = "",
    note_at: f64 = -1e9,

    effects: [8]Effect = undefined,
    n_effects: usize = 0,
    copy_buf: [4096]u8 = undefined,
    notify_buf: [160]u8 = undefined,

    // ---- the routes: mocked, or the node's (live) ----

    /// The owner's routes, and the network's for the query (S4).
    own: []const Route = &mock.own,
    network: []const Route = &mock.network,
    /// The sites a 409 named (S15).
    sites: []const []const u8 = &mock.several_sites,
    /// Seconds since the epoch, for "2 h ago": the host sets it before each event (live), mocked otherwise.
    now_unix: i64 = mock.now_unix,
    /// Live: the owner's routes have come at least once (until then S2 shows no "No routes yet").
    routes_known: bool = true,
    routes_arena: std.heap.ArenaAllocator,
    net_arena: std.heap.ArenaAllocator,
    /// Live: the chosen route, copied out of the lists (they're replaced as the node answers).
    route_arena: std.heap.ArenaAllocator,
    route_copy: Route = .{ .id = "", .site = "", .what = "", .path = "" },
    /// The run in goal mode: Run again asks the goal again.
    goal_run: bool = false,
    /// Numbers of the latest call and search: an answer to an older one is dropped.
    seq: u32 = 0,
    net_seq: u32 = 0,
    goal_buf: [256]u8 = undefined,
    goal_len: usize = 0,
    url_buf: [512]u8 = undefined,
    url_len: usize = 0,
    ask_buf: [128]u8 = undefined,
    ask_len: usize = 0,
    names_buf: [4096]u8 = undefined,

    pub fn init(gpa: std.mem.Allocator, opts: Options) Drop {
        var d: Drop = .{ .gpa = gpa, .opts = opts, .arena = .init(gpa), .routes_arena = .init(gpa), .net_arena = .init(gpa), .route_arena = .init(gpa) };
        if (opts.live) {
            d.own = &.{};
            d.network = &.{};
            d.sites = &.{};
            d.routes_known = false;
        }
        return d;
    }

    pub fn deinit(d: *Drop) void {
        d.arena.deinit();
        d.routes_arena.deinit();
        d.net_arena.deinit();
        d.route_arena.deinit();
        d.tries.deinit(d.gpa);
    }

    /// What the host sends for call `seq` (live): the route, the form's values, the goal.
    pub fn ask(d: *const Drop, values: *[max_fields][]const u8) node.Ask {
        const r = d.route orelse &d.route_copy;
        for (r.inputs, 0..) |_, i| if (i < max_fields) {
            values[i] = d.value(i);
        };
        var a: node.Ask = .{ .route = r, .values = values[0..@min(r.inputs.len, max_fields)] };
        if (d.goal_run) {
            a.goal = d.goal_buf[0..d.goal_len];
            a.url = d.url_buf[0..d.url_len];
        }
        a.ask = d.ask_buf[0..d.ask_len];
        return a;
    }

    /// Live: `r` copied into Drop's own memory, so it outlives the list it came from.
    fn hold(d: *Drop, r: *const Route) *const Route {
        if (!d.opts.live or r == &d.route_copy) return r;
        var next: std.heap.ArenaAllocator = .init(d.gpa);
        d.route_copy = copyRoute(next.allocator(), r.*) catch r.*;
        d.route_arena.deinit();
        d.route_arena = next;
        return &d.route_copy;
    }

    fn copyRoute(a: std.mem.Allocator, r: Route) !Route {
        var c = r;
        c.id = try a.dupe(u8, r.id);
        c.site = try a.dupe(u8, r.site);
        c.what = try a.dupe(u8, r.what);
        c.path = try a.dupe(u8, r.path);
        c.contributor = try a.dupe(u8, r.contributor);
        c.link = try a.dupe(u8, r.link);
        c.result = try a.dupe(u8, r.result);
        const ins = try a.alloc(mock.Input, r.inputs.len);
        for (r.inputs, ins) |in, *o| {
            o.* = in;
            o.name = try a.dupe(u8, in.name);
            if (in.default) |df| o.default = try a.dupe(u8, df);
            const opts = try a.alloc([]const u8, in.options.len);
            for (in.options, opts) |x, *y| y.* = try a.dupe(u8, x);
            o.options = opts;
        }
        c.inputs = ins;
        return c;
    }

    // ---- naming ----

    /// The spec's state number, S0–S15.
    pub fn code(d: *const Drop) u8 {
        return switch (d.phase) {
            .hidden => 0,
            .dropping => 1,
            .dismissing => 11,
            .open => stateCode(d.state),
        };
    }

    pub fn stateCode(s: State) u8 {
        return switch (s) {
            .s2_idle => 2,
            .s3_typing => 3,
            .s4_searching => 4,
            .s5_no_match => 5,
            .s6_inputs => 6,
            .s8_running => 8,
            .s9_result => 9,
            .s10_empty => 10,
            .s12_still_working => 12,
            .s13_needs_owner => 13,
            .s14_paid => 14,
            .s15_error => 15,
        };
    }

    pub fn q(d: *const Drop) []const u8 {
        return d.query[0..d.qlen];
    }

    pub fn value(d: *const Drop, i: usize) []const u8 {
        const r = d.route orelse return "";
        if (i < r.inputs.len and r.inputs[i].options.len > 0) return r.inputs[i].options[d.choice[i]];
        return d.values[i][0..d.vlens[i]];
    }

    fn push(d: *Drop, e: Effect) void {
        if (d.n_effects < d.effects.len) {
            d.effects[d.n_effects] = e;
            d.n_effects += 1;
        }
    }

    /// The effects since the last call, for the host to carry out (show, hide, notify, open, copy).
    pub fn takeEffects(d: *Drop, out: []Effect) []Effect {
        const n = @min(out.len, d.n_effects);
        @memcpy(out[0..n], d.effects[0..n]);
        d.n_effects = 0;
        return out[0..n];
    }

    fn flash(d: *Drop, s: []const u8, now: f64) void {
        d.note = s;
        d.note_at = now;
    }

    pub fn noteShown(d: *const Drop, now: f64) ?[]const u8 {
        if (d.note.len == 0 or now - d.note_at > 1800) return null;
        return d.note;
    }

    // ---- state changes ----

    fn set(d: *Drop, s: State, now: f64) void {
        if (s == d.state) return;
        d.prev_state = d.state;
        d.state = s;
        d.changed_at = now;
        d.details = false;
        switch (s) {
            .s2_idle, .s3_typing, .s5_no_match => d.setThread(.off, now),
            .s4_searching => d.setThread(.travel, now),
            .s6_inputs, .s14_paid => d.setThread(.off, now),
            .s8_running, .s12_still_working => if (d.thread_mode != .travel) d.setThread(.travel, now),
            .s9_result => d.setThread(.success, now),
            .s10_empty, .s13_needs_owner => d.setThread(.warn, now),
            .s15_error => d.setThread(if (d.node_start_at != null) .travel else .danger, now),
        }
        if (s != .s9_result) d.rec_sel = null;
        d.sel = 0;
    }

    fn setThread(d: *Drop, m: motion.ThreadMode, now: f64) void {
        d.thread_mode = m;
        d.thread_at = now;
    }

    pub fn visible(d: *const Drop) bool {
        return d.phase != .hidden;
    }

    fn open(d: *Drop, now: f64, at_result: bool) void {
        const restore = at_result or (d.last_hidden_at != null and now - d.last_hidden_at.? <= spec.restore_ms);
        if (!restore) d.reset(now);
        if (d.opts.node_down and !d.node_started and d.node_start_at == null) {
            d.err = .node_down;
            d.set(.s15_error, now);
        }
        // The call went on while hidden: it shows as S12 until it answers.
        if (d.call != null and d.state == .s8_running) d.set(.s12_still_working, now);
        d.phase = .dropping;
        d.opened_at = now;
        d.rise_rows = d.state == .s2_idle;
        d.changed_at = -1e9;
        // The drop-in grows to the opening state's height from the notch shape.
        d.h_from = spec.notch_h;
        d.h_to = d.targetHeight();
        d.h_at = now;
        d.push(.show);
        // Live: the routes as the node has them now (they change as the owner learns and runs them).
        if (d.opts.live) d.push(.load_routes);
    }

    fn reset(d: *Drop, now: f64) void {
        d.qlen = 0;
        d.teach = false;
        d.route = null;
        d.search_due = null;
        d.net_due = null;
        d.net_done = false;
        d.clearResult();
        if (d.call == null and d.window_done_at == null) {
            d.state = .s2_idle;
            d.prev_state = .s2_idle;
            d.setThread(.off, now);
        }
        d.sel = 0;
        d.details = false;
    }

    fn clearResult(d: *Drop) void {
        d.result = null;
        d.picked = null;
        d.view = .empty;
        _ = d.arena.reset(.retain_capacity);
    }

    fn dismiss(d: *Drop, now: f64) void {
        if (d.phase == .hidden or d.phase == .dismissing) return;
        const g = d.geom(now);
        d.dismiss_from = .{ g.w, g.h };
        d.phase = .dismissing;
        d.dismiss_at = now;
        // A running call carries on in the node (§3, S12).
        if (d.state == .s8_running) d.set(.s12_still_working, now);
    }

    pub fn event(d: *Drop, ev: Event, now: f64) void {
        d.handle(ev, now);
        d.retarget(now);
    }

    fn handle(d: *Drop, ev: Event, now: f64) void {
        switch (ev) {
            .hotkey => switch (d.phase) {
                .hidden, .dismissing => d.open(now, false),
                else => d.dismiss(now),
            },
            .open_result => if (d.phase == .hidden or d.phase == .dismissing) d.open(now, true),
            .focus_lost, .click_outside => d.dismiss(now),
            .routes => |r| d.gotRoutes(r, now),
            .searched => |r| d.gotSearch(r.seq, r.reply, now),
            .answered => |r| d.gotAnswer(r.seq, r.reply, now),
            else => if (d.phase == .open or d.phase == .dropping) d.key(ev, now),
        }
    }

    fn listState(d: *const Drop) bool {
        return switch (d.state) {
            .s2_idle, .s3_typing, .s4_searching, .s5_no_match => true,
            else => false,
        };
    }

    fn formState(d: *const Drop) bool {
        return d.state == .s6_inputs or d.state == .s10_empty;
    }

    fn key(d: *Drop, ev: Event, now: f64) void {
        switch (ev) {
            .chars => |s| d.typed(s, now),
            .backspace => d.erase(now),
            .enter => d.enter(now, false),
            .cmd_enter => d.enter(now, true),
            .escape => d.escape(now),
            .up, .down => {
                const n = d.rowCount();
                const dn = ev == .down;
                if (d.state == .s9_result) {
                    const recs = if (d.picked) |p| p.records.len else 0;
                    if (recs > 0) {
                        const cur = d.rec_sel orelse (if (dn) recs - 1 else 0);
                        d.rec_sel = if (dn) (cur + 1) % recs else (cur + recs - 1) % recs;
                    }
                } else if (d.formState()) {
                    d.moveField(dn);
                } else if (n > 0) {
                    d.sel = if (dn) (d.sel + 1) % n else (d.sel + n - 1) % n;
                }
            },
            .left, .right => if (d.formState()) {
                const r = d.route orelse return;
                if (d.field < r.inputs.len and r.inputs[d.field].options.len > 0) {
                    const n = r.inputs[d.field].options.len;
                    d.choice[d.field] = if (ev == .right) (d.choice[d.field] + 1) % n else (d.choice[d.field] + n - 1) % n;
                }
            },
            .tab => if (d.formState()) d.moveField(true),
            .shift_tab => if (d.formState()) d.moveField(false),
            .goal_now => if (d.state == .s3_typing or d.state == .s4_searching) d.goal(now, ""),
            .cancel => if (d.state == .s8_running) {
                const r = d.call.?.route;
                if (r.write) {
                    d.flash("A write can't be cancelled once sent.", now);
                } else {
                    d.call = null;
                    d.backFromRun(now);
                }
            },
            .copy, .copy_json => if (d.state == .s9_result) d.copyResult(ev == .copy_json),
            .run_again => switch (d.state) {
                .s9_result, .s10_empty => d.run(now),
                .s15_error => switch (d.err) {
                    .as_is, .check_first => d.run(now),
                    else => {},
                },
                else => {},
            },
            .open_window => if (d.route != null) {
                d.push(.{ .open_window = d.route.?.id });
                d.dismiss(now);
            },
            .details => if (d.state == .s9_result or d.state == .s15_error) {
                d.details = !d.details;
            },
            .recent => |i| if (d.state == .s2_idle) {
                var buf: [24]Row = undefined;
                const rs = d.rows(&buf);
                if (i < rs.len and rs[i].route != null) {
                    if (rs[i].route.?.write) d.flash("Write routes don't run from recents.", now) else d.choose(rs[i].route.?, now);
                }
            },
            .cycle_view => if (d.state == .s9_result) {
                if (d.picked) |*p| {
                    var out: [6]views.View = undefined;
                    const fit = views.fitting(p, &out);
                    var at: usize = 0;
                    for (fit, 0..) |v, i| if (v == d.view) {
                        at = i;
                    };
                    d.view = fit[(at + 1) % fit.len];
                    d.remember(d.call_route_id(), d.view);
                    d.changed_at = now;
                }
            },
            .click_row => |i| {
                d.sel = i;
                d.enter(now, false);
            },
            else => {},
        }
    }

    fn call_route_id(d: *const Drop) []const u8 {
        return if (d.route) |r| r.id else "";
    }

    fn remember(d: *Drop, id: []const u8, v: views.View) void {
        for (d.remembered[0..d.n_remembered]) |*m| if (std.mem.eql(u8, m.id[0..m.len], id)) {
            m.view = v;
            return;
        };
        if (d.n_remembered < d.remembered.len and id.len <= 80) {
            const m = &d.remembered[d.n_remembered];
            @memcpy(m.id[0..id.len], id);
            m.len = id.len;
            m.view = v;
            d.n_remembered += 1;
        }
    }

    fn rememberedView(d: *const Drop, id: []const u8) ?views.View {
        for (d.remembered[0..d.n_remembered]) |*m| if (std.mem.eql(u8, m.id[0..m.len], id)) return m.view;
        return null;
    }

    fn moveField(d: *Drop, forward: bool) void {
        const r = d.route orelse return;
        const n = r.inputs.len;
        if (n == 0) return;
        d.field = if (forward) (d.field + 1) % n else (d.field + n - 1) % n;
    }

    fn typed(d: *Drop, s: []const u8, now: f64) void {
        if (d.formState()) {
            const r = d.route orelse return;
            if (d.field >= r.inputs.len or r.inputs[d.field].options.len > 0) return;
            const room = field_len - d.vlens[d.field];
            const n = @min(room, s.len);
            @memcpy(d.values[d.field][d.vlens[d.field]..][0..n], s[0..n]);
            d.vlens[d.field] += n;
            return;
        }
        switch (d.state) {
            .s2_idle, .s3_typing, .s4_searching, .s5_no_match, .s9_result => {
                // Typing over a result starts a new query (S9 → S3).
                if (d.state == .s9_result) d.qlen = 0;
                const n = @min(d.query.len - d.qlen, s.len);
                @memcpy(d.query[d.qlen..][0..n], s[0..n]);
                d.qlen += n;
                if (d.teach) return;
                d.queryChanged(now);
            },
            else => {},
        }
    }

    fn erase(d: *Drop, now: f64) void {
        if (d.formState()) {
            if (d.vlens[d.field] > 0) d.vlens[d.field] = prevChar(d.values[d.field][0..d.vlens[d.field]]);
            return;
        }
        if (!d.listState() or d.qlen == 0) return;
        d.qlen = prevChar(d.q());
        if (d.teach) return;
        if (d.qlen == 0) {
            d.search_due = null;
            d.net_due = null;
            d.set(.s2_idle, now);
        } else d.queryChanged(now);
    }

    fn prevChar(s: []const u8) usize {
        var i = s.len;
        while (i > 0) {
            i -= 1;
            if (s[i] & 0xC0 != 0x80) break;
        }
        return i;
    }

    fn queryChanged(d: *Drop, now: f64) void {
        d.last_key_at = now;
        d.search_due = now + spec.search_pause;
        d.net_due = null;
        d.net_done = false;
        d.set(.s3_typing, now);
        d.sel = 0;
    }

    fn escape(d: *Drop, now: f64) void {
        if (d.details) {
            d.details = false;
            return;
        }
        switch (d.state) {
            .s2_idle, .s9_result, .s10_empty, .s15_error, .s12_still_working => d.dismiss(now),
            .s3_typing, .s4_searching, .s5_no_match => {
                d.qlen = 0;
                d.teach = false;
                d.search_due = null;
                d.net_due = null;
                d.set(.s2_idle, now);
            },
            .s6_inputs => d.backToList(now),
            // Esc doesn't cancel: the call goes on, as S12.
            .s8_running => d.set(.s12_still_working, now),
            .s13_needs_owner => if (d.route != null and d.route.?.inputs.len > 0) d.set(.s6_inputs, now) else d.backToList(now),
            .s14_paid => d.backToList(now),
        }
    }

    fn backToList(d: *Drop, now: f64) void {
        d.set(if (d.qlen > 0) .s3_typing else .s2_idle, now);
        if (d.qlen > 0) d.net_done = true;
    }

    fn backFromRun(d: *Drop, now: f64) void {
        if (d.route != null and d.route.?.inputs.len > 0) d.set(.s6_inputs, now) else d.backToList(now);
    }

    fn enter(d: *Drop, now: f64, cmd: bool) void {
        switch (d.state) {
            .s2_idle, .s3_typing, .s4_searching, .s5_no_match => {
                if (d.teach) {
                    if (d.qlen > 0) d.goal(now, d.q());
                    return;
                }
                var buf: [24]Row = undefined;
                const rs = d.rows(&buf);
                if (rs.len == 0) return;
                const row = rs[@min(d.sel, rs.len - 1)];
                switch (row.kind) {
                    .route => d.choose(row.route.?, now),
                    .ask => d.goal(now, ""),
                    .teach => {
                        d.keepGoal(d.q());
                        d.teach = true;
                        d.qlen = 0;
                    },
                    else => {},
                }
            },
            .s6_inputs, .s10_empty => {
                const r = d.route orelse return;
                const last = d.field + 1 >= r.inputs.len;
                if (r.write and !cmd) {
                    if (last) d.flash("This changes something: ⌘↵ runs it.", now) else d.moveField(true);
                    return;
                }
                d.run(now);
            },
            .s9_result => if (d.rec_sel) |i| {
                const p = d.picked orelse return;
                const fl = p.fieldList();
                const li = views.firstOf(fl, &.{ .link, .address }, 0) orelse return;
                if (i < p.records.len and p.records[i] == .object) {
                    if (views.get(p.records[i].object, fl[li].path)) |v| if (v == .string) d.push(.{ .open_url = v.string });
                }
            },
            .s13_needs_owner => d.handOff(now),
            .s14_paid => if (cmd) {
                d.paid_ok = true;
                d.run(now);
            } else d.flash("A paid call runs on ⌘↵.", now),
            .s15_error => {
                var buf: [24]Row = undefined;
                const rs = d.rows(&buf);
                if (rs.len == 0) return;
                const row = rs[@min(d.sel, rs.len - 1)];
                switch (row.kind) {
                    .start => {
                        if (d.node_start_at != null) return;
                        if (d.opts.live) {
                            // Done when the routes come back (`gotRoutes`).
                            d.node_start_at = std.math.inf(f64);
                            d.push(.start_node);
                        } else d.node_start_at = now + mock.node_start_ms;
                        d.setThread(.travel, now);
                    },
                    .try_again => d.run(now),
                    .site => {
                        if (d.opts.live) {
                            var ub: [512]u8 = undefined;
                            const url = std.fmt.bufPrint(&ub, "https://{s}/", .{row.site}) catch return;
                            d.keepUrl(url);
                            d.goal_site = d.url_buf["https://".len .. d.url_len - 1];
                            d.goal_run = true;
                            d.startCall(d.route orelse &d.route_copy, now, true);
                            return;
                        }
                        d.goal_site = row.site;
                        d.startCall(&mock.goal, now, true);
                    },
                    else => {},
                }
            },
            else => {},
        }
    }

    fn needsInputs(r: *const Route) bool {
        for (r.inputs) |in| if (!in.optional and in.default == null and in.options.len == 0) return true;
        return false;
    }

    /// S7: a route chosen → S6 if it needs inputs (always for a write, which runs only on ⌘↵), else S14 for a
    /// paid network route, else S8.
    fn choose(d: *Drop, chosen: *const Route, now: f64) void {
        const r = d.hold(chosen);
        d.route = r;
        d.goal_run = false;
        d.paid_ok = false;
        d.field = 0;
        for (r.inputs, 0..) |in, i| {
            const def = in.default orelse "";
            d.vlens[i] = @min(def.len, field_len);
            @memcpy(d.values[i][0..d.vlens[i]], def[0..d.vlens[i]]);
            d.choice[i] = 0;
            for (in.options, 0..) |o, j| if (in.default != null and std.mem.eql(u8, o, in.default.?)) {
                d.choice[i] = j;
            };
        }
        // The first field the owner has to fill.
        for (r.inputs, 0..) |in, i| if (!in.optional and in.default == null and in.options.len == 0) {
            d.field = i;
            break;
        };
        if (needsInputs(r) or r.write) d.set(.s6_inputs, now) else d.run(now);
    }

    fn run(d: *Drop, now: f64) void {
        const r = d.route orelse return;
        if (r.network and r.fee > 0 and !d.paid_ok) return d.set(.s14_paid, now);
        d.startCall(r, now, d.goal_run);
    }

    fn keepGoal(d: *Drop, s: []const u8) void {
        d.goal_len = @min(s.len, d.goal_buf.len);
        @memcpy(d.goal_buf[0..d.goal_len], s[0..d.goal_len]);
    }

    fn keepUrl(d: *Drop, s: []const u8) void {
        d.url_len = @min(s.len, d.url_buf.len);
        @memcpy(d.url_buf[0..d.url_len], s[0..d.url_len]);
    }

    fn goal(d: *Drop, now: f64, url: []const u8) void {
        if (d.opts.live) {
            // "Teach it from a page" kept the goal's words when it asked for the address.
            if (!d.teach) d.keepGoal(d.q());
            d.keepUrl(url);
            d.goal_site = "";
            d.goal_run = true;
            d.route_copy = .{ .id = "", .site = views.host(d.url_buf[0..d.url_len]), .what = "Ask the node", .path = "" };
            d.route = &d.route_copy;
            d.startCall(&d.route_copy, now, true);
            return;
        }
        d.goal_site = "";
        d.route = &mock.goal;
        // A goal several sites answer: `do` answers 409 with the sites (S15).
        if (std.ascii.findIgnoreCase(d.q(), "news") != null) {
            d.err = .several_sites;
            d.err_text = "409 several_sites: news.ycombinator.com, lobste.rs, www.reddit.com";
            return d.set(.s15_error, now);
        }
        d.startCall(&mock.goal, now, true);
    }

    fn startCall(d: *Drop, r: *const Route, now: f64, is_goal: bool) void {
        d.route = r;
        d.clearResult();
        d.setThread(.travel, now);
        d.set(.s8_running, now);
        if (d.opts.live) {
            // The node answers when it's done: no timer here (`gotAnswer`).
            d.ask_len = 0;
            d.seq +%= 1;
            d.call = .{ .route = r, .started = now, .due = std.math.inf(f64), .goal = is_goal };
            d.push(.{ .call = d.seq });
            return;
        }
        d.call = .{ .route = r, .started = now, .due = now + @as(f64, @floatFromInt(r.ms)), .goal = is_goal };
    }

    fn handOff(d: *Drop, now: f64) void {
        const r = d.route orelse return;
        d.push(.{ .open_window = r.id });
        // Live: the window doesn't report back; the owner runs it again from Drop once signed in there.
        if (!d.opts.live) d.window_done_at = now + mock.window_done_ms;
        d.dismiss(now);
    }

    fn copyResult(d: *Drop, as_json: bool) void {
        const res = d.result orelse return;
        const data = if (res == .object) res.object.get("data") orelse .null else .null;
        var w: std.Io.Writer = .fixed(&d.copy_buf);
        if (as_json) {
            std.json.Stringify.value(data, .{}, &w) catch {};
        } else if (d.picked) |p| {
            const fl = p.fieldList();
            var tmp: [256]u8 = undefined;
            if (p.shape == .list) {
                for (p.records, 0..) |rec, i| {
                    if (d.rec_sel != null and d.rec_sel.? != i) continue;
                    if (rec != .object) continue;
                    for (fl, 0..) |f, j| if (views.get(rec.object, f.path)) |v| if (views.format(v, f.kind, d.now_unix, &tmp)) |s| {
                        w.print("{s}{s}", .{ if (j > 0) "\t" else "", s }) catch {};
                    };
                    w.writeAll("\n") catch {};
                }
            } else if (p.single) |o| {
                for (fl) |f| if (views.get(o, f.path)) |v| if (views.format(v, f.kind, d.now_unix, &tmp)) |s| {
                    var lb: [64]u8 = undefined;
                    w.print("{s}: {s}\n", .{ views.label(f.path, &lb), s }) catch {};
                };
            } else w.writeAll(p.text) catch {};
        }
        d.push(.{ .copy = w.buffered() });
    }

    // ---- time ----

    pub fn tick(d: *Drop, now: f64) void {
        switch (d.phase) {
            .dropping => if (now - d.opened_at >= d.dropTotal()) {
                d.phase = .open;
                // A result the owner hasn't seen (it landed while Drop was leaving, hidden or dropping in) holds its
                // green from now, when it can be seen (§2 S9, S12).
                if (d.thread_mode == .success and d.thread_at >= d.dismiss_at) d.thread_at = now;
            },
            .dismissing => if (now - d.dismiss_at >= d.dismissTotal()) {
                d.phase = .hidden;
                d.last_hidden_at = now;
                d.push(.hide);
            },
            else => {},
        }
        if (d.state == .s3_typing) if (d.search_due) |t| if (now >= t) {
            d.search_due = null;
            if (d.opts.live) {
                // The network's rows come back as `.searched` (`gotSearch`).
                d.net_seq +%= 1;
                d.push(.{ .search = d.net_seq });
            } else d.net_due = now + mock.network_ms;
            d.set(.s4_searching, now);
        };
        if (d.state == .s4_searching) if (d.net_due) |t| if (now >= t) {
            d.net_due = null;
            d.net_done = true;
            d.net_at = now;
            var buf: [24]Row = undefined;
            const rs = d.rows(&buf);
            // Only "Ask the node" left: nothing matched.
            d.set(if (rs.len <= 1) .s5_no_match else .s3_typing, now);
        };
        if (d.call) |c| if (now >= c.due) d.answer(now);
        if (d.window_done_at) |t| if (now >= t) {
            d.window_done_at = null;
            // The window reports the sign-in done: the call runs again.
            if (d.route) |r| {
                d.tries.put(d.gpa, r.id, 1) catch {};
                d.startCall(r, now, false);
                if (d.phase == .hidden) d.set(.s12_still_working, now);
            }
        };
        if (d.node_start_at) |t| if (now >= t) {
            d.node_start_at = null;
            d.node_started = true;
            d.set(.s2_idle, now);
            d.rise_rows = false;
        };
        d.retarget(now);
    }

    pub fn dropTotal(d: *const Drop) f64 {
        return if (d.opts.reduced_motion) spec.reduced_fade else spec.drop_total;
    }

    pub fn dismissTotal(d: *const Drop) f64 {
        return if (d.opts.reduced_motion) spec.reduced_fade else spec.dismiss_total;
    }

    /// The next moment something is due without input (a mocked answer, the search pause): the host keeps a
    /// timer for it only while the mocked node has work (hidden Drop holds none of its own, §7).
    pub fn nextDue(d: *const Drop) ?f64 {
        var t: ?f64 = null;
        const cands = [_]?f64{ if (d.call) |c| c.due else null, d.window_done_at, d.node_start_at, d.search_due, d.net_due };
        for (cands) |c| if (c) |v| if (std.math.isFinite(v)) {
            t = if (t) |x| @min(x, v) else v;
        };
        return t;
    }

    fn answer(d: *Drop, now: f64) void {
        const c = d.call.?;
        const r = c.route;
        const hidden = d.phase == .hidden or d.phase == .dismissing;
        var outcome = r.outcome;
        const tried = d.tries.get(r.id) orelse 0;
        if ((outcome == .failed_as_is or outcome == .needs_owner) and tried > 0) outcome = .ok;
        switch (outcome) {
            .still_working => if (!c.final) {
                d.call.?.final = true;
                d.call.?.due = c.started + @as(f64, @floatFromInt(r.ms2));
                d.set(.s12_still_working, now);
                return;
            } else d.showResult(r, now),
            .ok => d.showResult(r, now),
            .empty => {
                d.call = null;
                d.set(.s10_empty, now);
            },
            .needs_owner => {
                d.call = null;
                d.set(.s13_needs_owner, now);
            },
            .failed_as_is, .failed_check_first, .failed_never, .over_max => {
                d.call = null;
                d.tries.put(d.gpa, r.id, tried + 1) catch {};
                d.err = switch (outcome) {
                    .failed_as_is => .as_is,
                    .failed_check_first => .check_first,
                    .failed_never => .never,
                    else => .over_max,
                };
                d.err_text = switch (outcome) {
                    .failed_as_is => "call_failed: upstream 503 from www.singpost.com (retry: as_is)",
                    .failed_check_first => "call_failed: connection reset after the request was sent (retry: check_first)",
                    .failed_never => "call_failed: 404 the draft no longer exists (retry: never)",
                    else => "402 fee_above_max: listed 0.03, asks 0.09 USDC; your maximum is 0.05",
                };
                d.set(.s15_error, now);
            },
        }
        d.notifyIf(hidden, r);
    }

    /// A call that ended while Drop was hidden gets a system notification (S12).
    fn notifyIf(d: *Drop, hidden: bool, r: *const Route) void {
        if (!hidden) return;
        const what = switch (d.state) {
            .s9_result => "is ready",
            .s13_needs_owner => "needs you",
            .s15_error => "didn't work",
            else => "finished",
        };
        const s = std.fmt.bufPrint(&d.notify_buf, "Drop: {s} {s}", .{ r.what, what }) catch "Drop: finished";
        d.push(.{ .notify = s });
    }

    // ---- the live node's answers ----

    fn gotRoutes(d: *Drop, rep: Reply, now: f64) void {
        if (!d.opts.live) return;
        if (rep.status != 200) {
            // Nothing answers: S15 "The node isn't running" (§7), unless Drop is busy with something else.
            if (rep.status == 0 and d.visible() and d.call == null and (d.listState() or d.state == .s15_error)) {
                d.err = .node_down;
                d.err_text = "nothing answers on the node's port";
                d.node_start_at = null;
                d.set(.s15_error, now);
                d.opening(now);
            }
            return;
        }
        var next: std.heap.ArenaAllocator = .init(d.gpa);
        const got = node.routes(next.allocator(), rep.body, d.now_unix) catch {
            next.deinit();
            return;
        };
        d.routes_arena.deinit();
        d.routes_arena = next;
        d.own = got;
        d.routes_known = true;
        if (d.state == .s15_error and d.err == .node_down) {
            d.node_start_at = null;
            d.node_started = true;
            d.rise_rows = false;
            d.set(.s2_idle, now);
            d.opening(now);
        }
    }

    /// An answer that comes before the drop-in shows its content (§3: the caret at 120 ms) decides the state Drop
    /// opens at: no crossfade from the one it started with, which nobody saw (and drawing both cost the first open
    /// a 52-67 ms frame on a loaded box, 2026-11-23).
    fn opening(d: *Drop, now: f64) void {
        if (d.phase != .dropping or now - d.opened_at >= spec.drop_caret) return;
        d.changed_at = -1e9;
        d.rise_rows = d.state == .s2_idle;
    }

    fn gotSearch(d: *Drop, seq: u32, rep: Reply, now: f64) void {
        if (!d.opts.live or seq != d.net_seq or d.state != .s4_searching) return;
        // A search that failed shows the owner's own rows alone.
        var next: std.heap.ArenaAllocator = .init(d.gpa);
        if (rep.status == 200) {
            if (node.network(next.allocator(), rep.body)) |got| {
                d.net_arena.deinit();
                d.net_arena = next;
                d.network = got;
            } else |_| {
                next.deinit();
                d.network = &.{};
            }
        } else {
            next.deinit();
            d.network = &.{};
        }
        d.net_done = true;
        d.net_at = now;
        var buf: [24]Row = undefined;
        const rs = d.rows(&buf);
        d.set(if (rs.len <= 1) .s5_no_match else .s3_typing, now);
    }

    fn gotAnswer(d: *Drop, seq: u32, rep: Reply, now: f64) void {
        if (!d.opts.live or d.call == null or seq != d.seq) return;
        const r = d.call.?.route;
        const hidden = d.phase == .hidden or d.phase == .dismissing;
        d.clearResult();
        const a = d.arena.allocator();
        const v = node.verdict(a, rep.status, rep.body, r.write);
        // Goal mode: the header names the route the node used.
        if (v.route) |ro| {
            const site = if (ro.get("site")) |x| (if (x == .string) x.string else "") else "";
            const what = if (ro.get("what")) |x| (if (x == .string) x.string else "") else "";
            if (what.len > 0) {
                const used: Route = .{ .id = if (ro.get("id")) |x| (if (x == .string) x.string else "") else "", .site = site, .what = what, .path = "", .learned = v.learned };
                d.route = d.hold(&used);
                d.call.?.route = d.route.?;
            }
        }
        const rr = d.route orelse r;
        switch (v.kind) {
            .still_working => {
                if (v.ask.len == 0 or v.ask.len > d.ask_buf.len) {
                    d.call = null;
                    d.err = .never;
                    d.err_text = "the node is still on it, and gave no way to collect the answer";
                    d.set(.s15_error, now);
                } else {
                    // Collect it: the node holds the call open until it's done or the wait is up.
                    @memcpy(d.ask_buf[0..v.ask.len], v.ask);
                    d.ask_len = v.ask.len;
                    d.seq +%= 1;
                    d.push(.{ .call = d.seq });
                    d.set(.s12_still_working, now);
                    return;
                }
            },
            .ok => {
                d.call = null;
                d.present(v.result, rr.id, now);
            },
            .empty => {
                d.call = null;
                d.result = v.result;
                d.set(.s10_empty, now);
            },
            .needs_owner => {
                d.call = null;
                d.err_text = v.text;
                d.set(.s13_needs_owner, now);
            },
            .as_is, .check_first, .never, .over_max, .node_down, .several_sites => {
                d.call = null;
                d.err = switch (v.kind) {
                    .as_is => .as_is,
                    .check_first => .check_first,
                    .over_max => .over_max,
                    .node_down => .node_down,
                    .several_sites => .several_sites,
                    else => .never,
                };
                d.err_text = v.text;
                if (v.kind == .several_sites) d.sites = v.sites;
                d.set(.s15_error, now);
            },
        }
        d.notifyIf(hidden, rr);
    }

    fn showResult(d: *Drop, r: *const Route, now: f64) void {
        d.call = null;
        d.clearResult();
        const parsed = json.parseFromSliceLeaky(json.Value, d.arena.allocator(), r.result, .{}) catch {
            d.err = .never;
            d.err_text = "the result wasn't JSON";
            return d.set(.s15_error, now);
        };
        d.present(parsed, r.id, now);
    }

    /// A CallResult on screen by the §6 rule: its fields as the node typed them, else as Drop types its data
    /// (`views.typeData`); a result no view fits shows as plain text. The owner's choice for the route beats the rule.
    fn present(d: *Drop, result: json.Value, id: []const u8, now: f64) void {
        d.result = result;
        const data = if (result == .object) result.object.get("data") orelse .null else .null;
        var fl: []const views.Field = views.fieldsOf(result, &d.fields_buf);
        if (fl.len == 0) fl = views.typeData(data, &d.fields_buf, &d.names_buf);
        const p = views.pick(data, fl);
        d.picked = p;
        d.view = d.rememberedView(id) orelse p.view;
        d.result_at = now;
        d.set(if (p.view == .empty) .s10_empty else .s9_result, now);
    }

    // ---- what shows ----

    fn matches(r: *const Route, query: []const u8) bool {
        var it = std.mem.tokenizeScalar(u8, query, ' ');
        while (it.next()) |w| {
            var hit = std.ascii.findIgnoreCase(r.what, w) != null or std.ascii.findIgnoreCase(r.site, w) != null or std.ascii.findIgnoreCase(r.path, w) != null;
            for (r.inputs) |in| hit = hit or std.ascii.findIgnoreCase(in.name, w) != null;
            if (!hit) return false;
        }
        return true;
    }

    /// The list a list state shows, top to bottom.
    pub fn rows(d: *const Drop, buf: *[24]Row) []Row {
        return d.rowsIn(d.state, buf);
    }

    /// The list state `s` shows (the crossfade draws the state before too).
    pub fn rowsIn(d: *const Drop, s: State, buf: *[24]Row) []Row {
        var n: usize = 0;
        switch (s) {
            .s2_idle => {
                if (d.opts.empty_node) return buf[0..0];
                const own = d.own;
                // Run in the last 7 days, most recent first; then the most called.
                var picked: [spec.max_rows]usize = undefined;
                while (n < spec.max_rows) {
                    var best: ?usize = null;
                    for (own, 0..) |r, i| if (std.mem.indexOfScalar(usize, picked[0..n], i) == null and r.ran_ago != null and r.ran_ago.? <= 7 * 86400) {
                        if (best == null or r.ran_ago.? < own[best.?].ran_ago.?) best = i;
                    };
                    if (best == null) for (own, 0..) |r, i| if (std.mem.indexOfScalar(usize, picked[0..n], i) == null) {
                        if (best == null or r.calls > own[best.?].calls) best = i;
                    };
                    const b = best orelse break;
                    picked[n] = b;
                    buf[n] = .{ .kind = .route, .route = &own[b] };
                    n += 1;
                }
            },
            .s3_typing, .s4_searching => {
                for (d.own) |*r| if (n < spec.max_rows and matches(r, d.q())) {
                    buf[n] = .{ .kind = .route, .route = r };
                    n += 1;
                };
                // The node matched and priced the network's rows itself (live); the mock's are matched here.
                if (d.net_done) for (d.network) |*r| if (n < 20 and (d.opts.live or (r.fee <= mock.per_call_max and matches(r, d.q())))) {
                    buf[n] = .{ .kind = .route, .route = r, .network = true };
                    n += 1;
                };
                buf[n] = .{ .kind = .ask };
                n += 1;
            },
            .s5_no_match => if (!d.teach) {
                buf[0] = .{ .kind = .ask };
                buf[1] = .{ .kind = .teach };
                n = 2;
            },
            .s13_needs_owner => {
                buf[0] = .{ .kind = .open_window };
                n = 1;
            },
            .s15_error => switch (d.err) {
                .node_down => {
                    buf[0] = .{ .kind = .start };
                    n = 1;
                },
                .as_is => {
                    buf[0] = .{ .kind = .try_again };
                    n = 1;
                },
                .several_sites => for (d.sites[0..@min(d.sites.len, 8)]) |site| {
                    buf[n] = .{ .kind = .site, .site = site };
                    n += 1;
                },
                else => {},
            },
            else => {},
        }
        return buf[0..n];
    }

    pub fn rowCount(d: *const Drop) usize {
        var buf: [24]Row = undefined;
        return d.rows(&buf).len;
    }

    pub fn maxHeight(d: *const Drop) f32 {
        return @min(spec.max_h, spec.max_screen_share * d.opts.screen_h);
    }

    /// The height of the result's view (§6).
    pub fn resultHeight(d: *const Drop) f32 {
        const p = d.picked orelse return 0;
        const n: f32 = @floatFromInt(@min(p.records.len, 50));
        const nf: f32 = @floatFromInt(p.n_fields);
        return switch (d.view) {
            .link_list => n * lay.link_row,
            .table => lay.table_head + n * lay.table_row,
            .timeline => lay.day_head * @as(f32, @floatFromInt(d.dayGroups())) + n * lay.table_row,
            .places => n * lay.place_row,
            .cards => n * lay.card,
            .figure => lay.figure,
            .reading => blk: {
                var len: usize = p.text.len;
                if (p.single) |o| for (p.fieldList()) |f| if (f.kind == .long_text) if (views.get(o, f.path)) |v| if (v == .string) {
                    len = v.string.len;
                };
                const lines: f32 = @floatFromInt((len + lay.reading_chars - 1) / lay.reading_chars);
                break :blk lay.chips + lines * lay.reading_line;
            },
            .answer => lay.answer,
            .fact_sheet => nf * lay.fact_row,
            .plain => lay.pad + @as(f32, @floatFromInt(@max(1, views.plainCount(p.data)))) * lay.reading_line,
            .empty => 0,
        };
    }

    /// Distinct days among a timeline's dates.
    pub fn dayGroups(d: *const Drop) usize {
        const p = d.picked orelse return 0;
        const fl = p.fieldList();
        const di = views.firstOf(fl, &.{.date}, 0) orelse return 0;
        var days: [64]i64 = undefined;
        var n: usize = 0;
        for (p.records) |rec| {
            if (rec != .object) continue;
            const v = views.get(rec.object, fl[di].path) orelse continue;
            if (v != .string) continue;
            const t = views.parseDate(v.string) orelse continue;
            const day = @divFloor(t, 86400);
            var seen = false;
            for (days[0..n]) |x| seen = seen or x == day;
            if (!seen and n < days.len) {
                days[n] = day;
                n += 1;
            }
        }
        return n;
    }

    /// The content height of a state, before the panel's cap (§1: 56 up to the lesser of 560 and 62%).
    pub fn contentHeight(d: *const Drop, s: State) f32 {
        const foot = lay.pad + spec.footer_h;
        const in = spec.input_h;
        const fields: f32 = if (d.route) |r| @floatFromInt(r.inputs.len) else 0;
        const n: f32 = @floatFromInt(d.rowCount());
        return switch (s) {
            .s2_idle => if (d.opts.empty_node) in + lay.message + spec.footer_h else in + n * lay.row + foot,
            .s3_typing, .s4_searching => blk: {
                var buf: [24]Row = undefined;
                var net: f32 = 0;
                for (d.rows(&buf)) |r| net += if (r.network) 1 else 0;
                break :blk in + n * lay.row + (if (net > 0) lay.hair else 0) + foot;
            },
            .s5_no_match => in + lay.message + n * lay.row + foot,
            .s6_inputs => in + lay.header + (if (d.route != null and d.route.?.write) lay.warn else 0) + fields * lay.field + foot,
            .s8_running => in + lay.header + lay.dim_line + foot,
            .s9_result => in + lay.header + d.resultHeight() + (if (d.details) lay.details else 0) + foot,
            .s10_empty => in + lay.header + lay.message + fields * lay.field + foot,
            .s12_still_working => in + lay.header + lay.message + foot,
            .s13_needs_owner => in + lay.header + lay.message + n * lay.row + foot,
            .s14_paid => in + lay.header + lay.message + foot,
            .s15_error => in + lay.message + n * lay.row + (if (d.details) lay.details else 0) + foot,
        };
    }

    pub fn targetHeight(d: *const Drop) f32 {
        return @min(d.maxHeight(), d.contentHeight(d.state));
    }

    /// The panel's height at `now`, inside a height change.
    pub fn heightAt(d: *const Drop, now: f64) f32 {
        return motion.height(now, d.h_at, d.h_from, d.h_to, d.opts.reduced_motion);
    }

    /// A height change starts whenever the target moves (§3: 160 ms, top pinned).
    fn retarget(d: *Drop, now: f64) void {
        if (d.phase == .hidden or d.phase == .dismissing) return;
        const t = d.targetHeight();
        if (t == d.h_to) return;
        if (d.phase == .dropping) {
            // Still growing out of the notch: the drop-in's own target moves.
            d.h_to = t;
            return;
        }
        d.h_from = d.heightAt(now);
        d.h_to = t;
        d.h_at = now;
    }

    /// The panel's shape at `now`.
    pub fn geom(d: *const Drop, now: f64) motion.Geom {
        return switch (d.phase) {
            .hidden => .{ .w = spec.notch_w, .h = spec.notch_h, .visible = false, .content = 0, .caret = false },
            .dropping => motion.dropIn(now - d.opened_at, d.h_to, d.opts.reduced_motion),
            .open => .{ .w = spec.width, .h = d.heightAt(now) },
            .dismissing => motion.dismiss(now - d.dismiss_at, d.dismiss_from[0], d.dismiss_from[1], d.opts.reduced_motion),
        };
    }

    /// The thread at `now`.
    pub fn threadAt(d: *const Drop, now: f64, w: f32) motion.Thread {
        // §2 S1: the thread is off while the panel drops in, whatever state it opens at.
        if (d.phase == .dropping) return motion.thread(.off, 0, w);
        return motion.thread(d.thread_mode, now - d.thread_at, w);
    }

    /// Seconds the call has run, once it's past 3 s (S8, S12).
    pub fn elapsed(d: *const Drop, now: f64) ?u32 {
        const c = d.call orelse return null;
        if (d.state != .s8_running and d.state != .s12_still_working) return null;
        const ms = now - c.started;
        if (ms < spec.elapsed_after) return null;
        return @intFromFloat(ms / 1000);
    }

    /// How far the state's content has faded in (the 120 ms crossfade), 0..1.
    pub fn crossfade(d: *const Drop, now: f64) f32 {
        return motion.fade(now, d.changed_at, if (d.opts.reduced_motion) spec.reduced_fade else spec.crossfade_ms);
    }
};
