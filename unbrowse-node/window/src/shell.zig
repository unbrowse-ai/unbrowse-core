//! The frame every screen sits in, as App.tsx draws it: the sidebar with
//! the areas and the node's card, the top bar with where you are and the
//! chain, the white sheet the work sits on, and the approval sheet that
//! comes up over everything when an agent's payment waits on the owner.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const kit = nanoui.kit;
const look = @import("look.zig");
const art = @import("art.zig");
const fmt = @import("fmt.zig");
const app_mod = @import("app.zig");
const App = app_mod.App;

const overview = @import("screens/overview.zig");
const routes = @import("screens/routes.zig");
const activity = @import("screens/activity.zig");
const access = @import("screens/access.zig");
const wallet = @import("screens/wallet.zig");
const vault = @import("screens/vault.zig");
const settings = @import("screens/settings.zig");
const board = @import("screens/board.zig");
const live_screen = @import("screens/live.zig");
const hands_screen = @import("screens/hands.zig");

pub fn view(a: *App, c: *ui.Context) void {
    look.apply(c);
    if (a.io) |io| {
        const t = std.Io.Clock.real.now(io);
        a.now = @floatFromInt(t.toSeconds());
        a.now_ms = @floatFromInt(t.toMilliseconds());
    }
    const x = look.x(c);
    const root = ui.div(c).row().sizeFull().bg(x.canvas);
    {
        defer root.end();
        sidebar(a, c);
        const main = ui.div(c).column().grow().hFull().minW(0);
        defer main.end();
        topbar(a, c);
        const sheet = ui.div(c).column().grow().wFull().minW(0).bg(c.theme.surface).border(x.frame).rounded(12).clip();
        defer sheet.end();
        // Activity scrolls its own list, and Browser's wheel goes to the page it shows; the rest scroll the page.
        if (a.screen == .activity or a.screen == .hands) {
            const page = ui.div(c).column().sizeFull().px(28).pt(24).gap(18);
            defer page.end();
            banners(a, c);
            if (a.screen == .activity) activity.view(a, c) else hands_screen.view(a, c);
        } else {
            const sc = ui.div(c).column().sizeFull().scrollY().px(28).py(24).gap(18);
            defer sc.end();
            banners(a, c);
            switch (a.screen) {
                .node => overview.view(a, c),
                .live => live_screen.view(a, c),
                .routes => routes.view(a, c),
                .wallet => wallet.view(a, c),
                .vault => vault.view(a, c),
                .access => access.view(a, c),
                .board => board.view(a, c),
                .settings => settings.view(a, c),
                .activity, .hands => {},
            }
        }
    }
    routes.dialogs(a, c);
    wallet.dialogs(a, c);
    vault.dialogs(a, c);
    approval(a, c);
    a.toaster.view(c);
}

fn sidebar(a: *App, c: *ui.Context) void {
    const x = look.x(c);
    const side = ui.div(c).column().w(216).hFull().pt(46).px(12).pb(16).gap(2);
    defer side.end();
    {
        const brand = ui.div(c).row().gap(8).itemsCenter().px(8).pb(18);
        defer brand.end();
        art.mark(c, 24);
        ui.text(c, "Unbrowse", .{ .size = 17, .weight = .semibold });
    }
    const waiting = a.store.list(.approvals).len;
    for (app_mod.screen_labels, 0..) |label, i| {
        const s: app_mod.Screen = @enumFromInt(i);
        const on = a.screen == s;
        ui.key(c, label);
        var item = ui.div(c).row().wFull().h(32).px(8).gap(8).itemsCenter().rounded(7).control();
        item = if (on) item.bg(x.selected) else item.hover(c.theme.surface_hover);
        defer item.end();
        if (item.clicked()) a.go(s);
        ui.text(c, label, .{ .size = 13.5, .weight = if (on) .semibold else .medium, .color = if (on) c.theme.text else x.text2 });
        ui.spacer(c);
        if (s == .access and waiting > 0) look.chip(c, c.print("{d}", .{waiting}), true);
        if (s == .hands and a.asks().len > 0) look.chip(c, c.print("{d}", .{a.asks().len}), true);
        // Something started while Live was closed: a quiet dot, no motion.
        if (s == .live and !on and a.live_news) {
            const dot = ui.div(c).w(7).h(7).roundedFull().bg(x.run);
            dot.end();
        }
    }
    ui.spacer(c);
    // The node's card: Uni showing what the node is doing, then the state in a word, its name, its version.
    const card = ui.div(c).row().wFull().px(8).gap(12).itemsEnd();
    defer card.end();
    const mood: art.Mood = if (a.paused()) .sleepy else if (waiting > 0) .surprised else if (a.store.conn == .down or a.chainError() != null) .nervous else .neutral;
    art.uni(c, mood, 56);
    const words = ui.div(c).column().grow().minW(0).gap(3).pb(4);
    defer words.end();
    const word = a.stateWord();
    if (waiting > 0) {
        const link = ui.div(c).control();
        defer link.end();
        if (link.clicked()) a.ask();
        ui.text(c, word, .{ .size = 13, .weight = .semibold });
    } else ui.text(c, word, .{ .size = 13, .weight = .medium });
    look.mono(c, a.nodeName(), null);
    const version = if (a.store.get(.node_info)) |i| i.version else "";
    if (version.len > 0) ui.text(c, c.print("Version {s}", .{version}), .{ .size = 11.5, .color = x.text3 });
}

fn topbar(a: *App, c: *ui.Context) void {
    const x = look.x(c);
    const bar = ui.div(c).row().wFull().h(48).pt(4).pr(12).gap(8).itemsCenter();
    defer bar.end();
    ui.text(c, a.nodeName(), .{ .size = 13, .color = x.text3 });
    ui.text(c, "/", .{ .size = 13, .color = x.text3 });
    ui.text(c, app_mod.screen_labels[@intFromEnum(a.screen)], .{ .size = 13, .weight = .medium });
    ui.spacer(c);
    const ch = a.store.get(.chain_status);
    const word = if (ch) |s| (if (s.up) "Local devnet, test UNB" else if (s.@"error" != null) "Chain unavailable" else "Starting the chain") else "Starting the chain";
    look.chip(c, word, a.chainError() != null);
    const waiting = a.store.list(.approvals).len;
    if (waiting > 0) {
        if (look.primary(c, if (waiting == 1) "Review approval" else c.print("Review {d} approvals", .{waiting}), .{})) a.ask();
    }
    // An agent waits on the owner for a page, or the owner holds one: one click to it from anywhere.
    if (a.screen != .hands) {
        const asks = a.asks();
        if (asks.len > 0) {
            if (look.primary(c, c.print("{s} needs you on {s}", .{ asks[0].agent, asks[0].site }), .{})) a.show(asks[0].site);
        } else if (a.holding()) |site| {
            if (look.secondary(c, c.print("You have {s}'s page", .{site}), .{})) a.show(site);
        }
    }
}

fn banners(a: *App, c: *ui.Context) void {
    if (a.store.conn == .down) {
        _ = kit.alert(c, .{ .status = .warning, .title = "Can't reach the node", .description = c.print("Nothing answers on 127.0.0.1:{d}. The window started unbrowse-node and keeps trying; agents need it running.", .{a.port()}) });
    } else if (a.store.keychain) {
        _ = kit.alert(c, .{ .status = .info, .title = "Waiting for Keychain access: allow Unbrowse in the macOS dialog.", .description = "The node needs its key for the wallet, agent keys and passwords. Routes, activity and settings work meanwhile." });
    }
}

/// US-016: an agent's payment over its key's threshold waits here, up to
/// five minutes; no answer declines it.
fn approval(a: *App, c: *ui.Context) void {
    const waiting = a.store.list(.approvals);
    if (waiting.len == 0) a.approval_open = false;
    const p = if (waiting.len > 0) waiting[0] else return;
    const fa = c.alloc();
    const left: f64 = @max(0, @round(p.expires_at - a.now));
    const mmss = c.print("{d}:{d:0>2}", .{ @as(u64, @intFromFloat(@divFloor(left, 60))), @as(u64, @intFromFloat(@mod(left, 60))) });
    if (a.approval_open) c.frameIn(1);
    const t = if (p.amount_usd) |amt| c.print("{s} wants to pay {s}", .{ p.agent, fmt.usd(fa, amt) }) else c.print("{s} wants to make a payment", .{p.agent});
    const d = kit.dialog(c, "approval", &a.approval_open, .{
        .title = t,
        .description = c.print("On {s}. Declines by itself in {s}.", .{ p.site, mmss }),
        .ok = "",
        .cancel = "",
        .overlay_closable = false,
        .width = 460,
    }) orelse return;
    const x = look.x(c);
    {
        const grid = ui.div(c).column().wFull().gap(8).p(12).rounded(8).bg(x.well);
        defer grid.end();
        kv(c, "Route", p.what);
        kv(c, "Amount", if (p.amount_usd) |amt| c.print("{s}, over the key's {s} threshold", .{ fmt.usd(fa, amt), fmt.usd(fa, p.threshold_usd) }) else "The agent couldn't say; an unknown amount always asks");
        if (waiting.len > 1) kv(c, "Waiting", c.print("{d} more after this one", .{waiting.len - 1}));
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = ui.div(c).row().wFull().gap(8).justifyEnd().pt(4);
        defer f.end();
        const busy = a.store.busy();
        if (look.secondary(c, "Decline", .{ .loading = std.mem.eql(u8, busy, "decline"), .size = .md })) a.store.actWith(.decide, "decline", "decide", .{ .id = p.id, .approve = false });
        if (look.primary(c, "Approve", .{ .loading = std.mem.eql(u8, busy, "approve"), .size = .md })) a.store.actWith(.decide, "approve", "decide", .{ .id = p.id, .approve = true });
    }
    _ = d.end();
}

fn kv(c: *ui.Context, k: []const u8, v: []const u8) void {
    const r = ui.div(c).row().wFull().gap(16).itemsStart();
    defer r.end();
    const kd = ui.div(c).w(64);
    ui.text(c, k, .{ .size = 13, .color = look.x(c).text2 });
    kd.end();
    const vd = ui.div(c).grow().minW(0);
    defer vd.end();
    ui.text(c, v, .{ .size = 13, .weight = .medium, .wrap = true });
}
