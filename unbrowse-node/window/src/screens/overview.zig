//! The node at a glance (Overview.tsx): its name and pause, its city, what
//! it earned, the agent's eye, what it does, what it learned while you
//! browsed, and what needs a look.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const fmt = @import("../fmt.zig");
const App = @import("../app.zig").App;
const wallet = @import("wallet.zig");
const eye = @import("eye.zig");
const city = @import("city.zig");
const art = @import("../art.zig");

pub fn view(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const s = a.store.get(.settings);
    const rs = a.store.list(.routes);
    const acts = a.store.list(.activity);
    const start = fmt.dayStart(a.now);
    var today: f64 = 0;
    var passed: f64 = 0;
    for (acts) |x| if (std.mem.eql(u8, x.kind, "call") and x.at >= start) {
        today += 1;
        if (std.mem.eql(u8, x.result, "passed")) passed += 1;
    };
    {
        const desc = if (a.paused())
            "Paused: agents' calls are refused until you resume."
        else
            c.print("{s} routes learned. {s} calls today, {s} passed. Agents reach this node at 127.0.0.1:{d}.", .{ fmt.count(fa, @floatFromInt(rs.len)), fmt.count(fa, today), fmt.count(fa, passed), a.port() });
        const h = look.header(c, a.nodeName(), desc);
        defer h.end();
        if (look.secondary(c, if (a.paused()) "Resume node" else "Pause node", .{ .disabled = s == null, .size = .md })) a.setPaused(!a.paused());
    }
    notice(a, c);
    startFunds(a, c);
    // The web window's grid of three: the city and what it earned across two, the agent's eye beside them; then
    // what the node does, and what it learned across two; then what needs a look.
    {
        const row = ui.div(c).row().wFull().gap(16).itemsStretch();
        defer row.end();
        {
            const left = ui.div(c).column().grow().minW(0).gap(16);
            defer left.end();
            city.view(a, c);
            earned(a, c);
        }
        const right = ui.div(c).column().w(340).gap(16);
        defer right.end();
        eye.view(a, c);
    }
    const row = ui.div(c).row().wFull().gap(16).itemsStart();
    defer row.end();
    {
        const left = ui.div(c).column().w(340).gap(16);
        defer left.end();
        does(a, c);
        needs(a, c);
    }
    const right = ui.div(c).column().grow().minW(0).gap(16);
    defer right.end();
    learned(a, c);
}

fn earned(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const w = a.store.get(.wallet);
    const p = look.panel(c, "Earned", if (a.chainUp()) "From the chain's claims" else "Waiting for the chain");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c).gap(16);
    defer b.end();
    const e = if (w) |x| x.earned else @import("../types.zig").Earned{};
    {
        const r = ui.div(c).row().wFull().gap(16).itemsEnd();
        defer r.end();
        look.stat(c, "", fmt.usdcd(fa, e.entries + e.holding, 3), "USDC", c.print("{s} paid fetches claimed, all time", .{fmt.count(fa, e.lines)}), true);
        look.stat(c, "As contributor", fmt.usdcd(fa, e.entries, 3), "USDC", "", false);
        look.stat(c, "As the serving node", fmt.usdcd(fa, e.holding, 3), "USDC", "", false);
    }
    if (a.store.err(.wallet)) |msg| if (w == null and !a.store.keychain) look.small(c, msg);
    if (e.by_day.len > 0) {
        const n = @min(e.by_day.len, 14);
        const days = e.by_day[e.by_day.len - n ..];
        const vals = fa.alloc(f64, n) catch return;
        const labels = fa.alloc([]const u8, n) catch return;
        for (days, 0..) |d, i| {
            vals[i] = d[1];
            labels[i] = fmt.day(fa, d[0] * 86400);
        }
        look.bars(c, vals, labels, 110);
    } else look.body(c, c.print("Nothing earned yet. Routes your agents learn can be listed on My routes; each passed fetch another agent pays for earns you {d}% of the fee.", .{(if (w) |x| x.split else @import("../types.zig").Split{}).contributor}));
}

fn learned(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const sites = a.store.list(.sites);
    const rs = a.store.list(.routes);
    const p = look.panel(c, "Learned while you browsed", c.print("{s} sites", .{fmt.count(fa, @floatFromInt(sites.len))}));
    defer p.end();
    if (look.ghost(c, "All routes", .{ .size = .sm })) a.go(.routes);
    look.panelBody(c);
    if (sites.len == 0) return look.empty(c, "No sites walked yet. When your agents ask the node to learn a page, its browser walks it and the site shows here.");
    for (sites[0..@min(sites.len, 6)], 0..) |site, i| {
        if (i > 0) look.rule(c);
        var whats: std.ArrayList(u8) = .empty;
        var n: usize = 0;
        var listed = false;
        for (rs) |r| if (std.mem.eql(u8, r.site, site.host) or std.mem.indexOf(u8, r.root, site.host) != null) {
            if (n > 0) whats.appendSlice(fa, ", ") catch {};
            whats.appendSlice(fa, r.what) catch {};
            n += 1;
            if (r.listing) |l| listed = listed or l.live;
        };
        // A listed site wears the mark.
        const r = ui.div(c).row().wFull().itemsCenter().pl(12);
        defer r.end();
        {
            const media = ui.div(c).w(24).center();
            defer media.end();
            if (listed) art.mark(c, 20);
        }
        const it = look.item(c, site.host, site.host, if (n > 0) whats.items else "Pages only so far");
        defer it.end();
        it.right();
        ui.text(c, fmt.ago(fa, site.walked, a.now), .{ .size = 12.5, .color = look.x(c).text3 });
        ui.text(c, if (listed) "Listed" else if (n > 0) c.print("{d} route{s}", .{ n, if (n == 1) "" else "s" }) else "No route yet", .{ .size = 12.5, .color = look.x(c).text3 });
    }
}

fn needs(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const rs = a.store.list(.routes);
    var failing: usize = 0;
    for (rs) |r| failing += @intFromBool(r.broken());
    var near: usize = 0;
    for (a.store.list(.agents_spend)) |x| near += @intFromBool(x.cap > 0 and x.spent / x.cap >= 0.8);
    const chain_err = a.chainError();
    const total = failing + near + @intFromBool(chain_err != null);
    const p = look.panel(c, "Needs a look", c.print("{d}", .{total}));
    defer p.end();
    look.panelBody(c);
    var first = true;
    const sep = struct {
        fn f(cc: *ui.Context, flag: *bool) void {
            if (!flag.*) look.rule(cc);
            flag.* = false;
        }
    }.f;
    for (rs) |r| if (r.broken()) {
        sep(c, &first);
        const it = look.item(c, r.id, c.print("{s} failed its last call", .{r.what}), r.stats.last_error orelse "");
        defer it.end();
        it.right();
        if (look.secondary(c, "Open", .{ .size = .xs })) a.go(.routes);
    };
    for (a.store.list(.agents_spend)) |x| if (x.cap > 0 and x.spent / x.cap >= 0.8) {
        sep(c, &first);
        const it = look.item(c, c.print("cap-{d}", .{x.index}), "An agent key is near its cap", c.print("{s} of {s} USDC this epoch", .{ fmt.usdc(fa, x.spent), fmt.usdc(fa, x.cap) }));
        defer it.end();
        it.right();
        if (look.secondary(c, "Open", .{ .size = .xs })) a.go(.wallet);
    };
    if (chain_err) |e| {
        sep(c, &first);
        const it = look.item(c, "chain", "The local chain didn't start", e);
        it.right();
        it.end();
    }
    if (total == 0) look.empty(c, "Nothing needs you right now.");
}

/// Once, on the first run with sharing on: the node shares what it learns, and where to turn that off.
fn notice(a: *App, c: *ui.Context) void {
    const s = a.store.get(.settings) orelse return;
    if (s.share_notice_seen or std.mem.eql(u8, s.share_routes, "off")) return;
    const p = look.panel(c, "Sharing is on", "");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c);
    defer b.end();
    ui.text(c, if (std.mem.eql(u8, s.share_routes, "all"))
        "Each route your node learns is listed on the network once it has run, so other agents can fetch it and you earn its fee. Nothing of your session goes with it."
    else
        "Once your agents keep using a route, your node lists it on the network, so other agents can fetch it and you earn its fee. Nothing of your session goes with it.", .{ .size = 13.5, .wrap = true });
    look.small(c, "Turn it off, or keep one route off, in Settings and Routes.");
    const r = ui.div(c).row().gap(8);
    defer r.end();
    if (look.secondary(c, "Settings", .{})) {
        a.saveSetting("share_notice_seen", .{ .bool = true });
        a.go(.settings);
    }
    if (look.primary(c, "Got it", .{})) a.saveSetting("share_notice_seen", .{ .bool = true });
}

/// On a live chain where the node's key can't pay its gas: the sign-in that starts its sponsored actions, and once
/// they are on, the sponsored writes left, and the deposit that earns the trial credit.
fn startFunds(a: *App, c: *ui.Context) void {
    const f = a.store.get(.funding) orelse return;
    const net = f.live orelse return;
    const link = a.store.get(.link_status);
    const funds = if (link) |l| l.funds else null;
    const on = (funds != null and std.mem.eql(u8, funds.?, "arrived")) or (f.sponsor != null and f.sponsor.?.delegated);
    if (f.short == null and !on) return;
    const p = look.panel(c, "Sponsored start", if (on) "On" else "Needed");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c);
    defer b.end();
    if (on) {
        look.status(c, .ok, "The network pays the gas of your node's first three writes: its identity, its metadata and its first deposit. After those it pays its own gas.");
        if (f.sponsor) |s| {
            ui.text(c, c.print("{d} of {d} sponsored writes left", .{ s.writes_left, s.writes }), .{ .size = 12.5, .wrap = true, .color = look.x(c).text2 });
            if (s.eligible orelse false) {
                ui.text(c, c.print("Trial credit {d:.4} USDC; your deposit stays yours", .{s.credit_usdc orelse 0}), .{ .size = 12.5, .wrap = true, .color = look.x(c).text2 });
            } else {
                ui.text(c, c.print("Send {d:.2} USDC of your own to this node for its deposit, kept as your call deposit; then it gets {d:.2} USDC of trial credit", .{ s.deposit_usdc orelse 5, s.credit_offer_usdc orelse 0.1 }), .{ .size = 12.5, .wrap = true, .color = look.x(c).text2 });
            }
        }
        nodeAddress(a, c);
        return;
    }
    ui.text(c, c.print("Your node runs on {s} and needs gas to register its identity and list its routes. Sign up with Privy in your browser and the network pays the gas of your node's first three writes; deposit 5 USDC of your own, kept as your call deposit, and it gets 0.10 USDC of trial credit. No USDC is sent to you.", .{net}), .{ .size = 13.5, .wrap = true });
    if (funds) |w| {
        if (std.mem.eql(u8, w, "waiting")) look.status(c, .running, "Linked; setting up sponsored actions") //
        else if (std.mem.eql(u8, w, "timed_out")) look.status(c, .fail, (if (link) |l| l.@"error" else null) orelse "Sponsored actions weren't set up in 10 minutes. The sign-in page said why.");
    } else if (link != null and link.?.waiting) look.status(c, .running, "Finish signing up in your browser");
    nodeAddress(a, c);
    if (look.primary(c, "Get started: sign up for sponsored actions", .{ .loading = a.store.isBusy("funds") })) a.store.act(.generic, "funds", "link_start", "{}");
}

/// The node's own address, the one that signs and pays gas, with its Copy button: what to send gas to.
fn nodeAddress(a: *App, c: *ui.Context) void {
    const me = if (a.store.get(.identity)) |i| i.address else "";
    if (me.len == 0) return;
    ui.key(c, "funds-address");
    const r = ui.div(c).row().gap(8).itemsCenter();
    defer r.end();
    ui.text(c, "This node's address", .{ .size = 12.5, .weight = .medium });
    look.mono(c, me, null);
    wallet.copyButton(a, c, "Copy", me, "Copied the node's address");
}

fn does(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const s = a.store.get(.settings);
    const p = look.panel(c, "What this node does", "");
    defer p.end();
    look.panelBody(c);
    toggleRow(c, "Serve agents", c.print("Local API on port {d}", .{a.port()}), !(a.paused()), s != null, a, "paused", true);
    look.rule(c);
    toggleRow(c, "Map while browsing", c.print("{s} sites walked so far", .{fmt.count(fa, @floatFromInt(a.store.list(.sites).len))}), if (s) |x| x.map_while_browsing else true, s != null, a, "map_while_browsing", false);
    look.rule(c);
    {
        const it = look.item(c, "claim", "Claim earnings", "Every minute, from agents' signed receipts");
        defer it.end();
        it.right();
        ui.text(c, if (a.chainUp()) "On" else "Waiting", .{ .size = 12.5, .color = look.x(c).text2 });
    }
}

/// An item with a switch; `inverted` saves the opposite (Serve agents is "not paused").
pub fn toggleRow(c: *ui.Context, t: []const u8, hint: []const u8, on: bool, enabled: bool, a: *App, setting: []const u8, inverted: bool) void {
    const it = look.item(c, t, t, hint);
    defer it.end();
    it.right();
    var v = on;
    const sw = ui.div(c).opacity(if (enabled) 1 else 0.45);
    defer sw.end();
    if (look.toggle(c, &v) and enabled and setting.len > 0) a.saveSetting(setting, .{ .bool = if (inverted) !v else v });
}
