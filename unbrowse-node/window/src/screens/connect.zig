//! Connect your agents: the agent apps the node found on this computer, each ticked, and one button that writes the node's
//! `unbrowse` entry into every ticked one. It stands in front of the normal screens once, after the terms, while no
//! agent is connected, and its list is the Agent access screen's too (`list`, `buttons`).
//! The node does the writing (`agent_connect`) and keeps the originals aside (`agent_connect_undo`); this screen only
//! says what it found and what it did, in words an owner who has never opened a terminal can follow.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const art = @import("../art.zig");
const types = @import("../types.zig");
const App = @import("../app.zig").App;

pub fn view(a: *App, c: *ui.Context) void {
    const x = look.x(c);
    // It scrolls: "Use it from another computer" opened runs past a short window.
    const page = ui.div(c).column().sizeFull().bg(x.canvas).scrollY().px(32).pt(46).pb(28).itemsCenter();
    defer page.end();
    const col = ui.div(c).column().wFull().maxW(560).grow().gap(16);
    defer col.end();
    {
        const brand = ui.div(c).row().gap(8).itemsCenter();
        defer brand.end();
        art.mark(c, 24);
        ui.text(c, "Unbrowse", .{ .size = 17, .weight = .semibold });
    }
    {
        const words = ui.div(c).column().wFull().gap(6);
        defer words.end();
        look.title(c, "Connect your agents");
        look.body(c, "Your agents use Unbrowse through the node on this computer. Connecting adds it to each one you leave ticked, and Undo puts every file back as it was.");
    }
    {
        const sheet = ui.div(c).column().wFull().minW(0).bg(c.theme.surface).border(x.frame).rounded(16).shadowMd().clip();
        defer sheet.end();
        list(a, c);
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const r = ui.div(c).row().wFull().gap(12).itemsCenter();
        defer r.end();
        const done = anyConnected(a);
        if (found_n(a) == 0) {
            // Nothing to connect, and nothing to hold the owner here.
            if (look.secondary(c, "Skip", .{})) a.dismissConnect();
        } else if (done) {
            if (look.primary(c, "Done", .{ .size = .md })) a.dismissConnect();
        } else {
            if (connectButton(a, c)) a.sendConnect();
            // Leaving without connecting is allowed: it can be done later on the Agent access screen.
            if (look.secondary(c, "Skip", .{})) a.dismissConnect();
            look.small(c, "You can connect them later on the Agent access screen.");
        }
    }
    // Under the buttons, so opening it never pushes Connect off the screen.
    remoteRow(a, c);
}

/// "Use it from another computer": this node's remote MCP address at unbrowse.ai, for an app on another computer, a
/// phone or a hosted chat, in four steps an owner can follow top to bottom: turn the address on, copy it, add it to the
/// app, check it works. Closed until the owner opens it, under the agent list here and on the Agent access screen.
pub fn remoteRow(a: *App, c: *ui.Context) void {
    if (look.ghost(c, if (a.remote_open) "Use it from another computer  ▾" else "Use it from another computer  ›", .{})) a.toggleRemote();
    if (!a.remote_open) return;
    const x = look.x(c);
    const sheet = ui.div(c).column().wFull().minW(0).bg(c.theme.surface).border(x.frame).rounded(16).p(16).gap(14);
    defer sheet.end();
    const r = a.store.get(.remote_status) orelse return look.body(c, a.store.err(.remote_status) orelse "Reading…");
    if (r.public) return look.body(c, "This node is a public peer: it answers anyone at the gateway, so it has no address of its own to connect.");
    const host = hostOf(r.gateway);
    {
        const s = step(c, 1, "Turn on your address", c.print("Apps on another computer, your phone or a hosted chat reach this node through {s}. Only apps you say yes to can use it.", .{host}));
        defer s.end();
        var on = r.on;
        if (look.toggle(c, &on)) a.setRemote(on);
    }
    const url = (if (r.on) r.url else null) orelse return;
    {
        const s = step(c, 2, "Copy your address", null);
        defer s.end();
        look.well(c, url);
        if (look.secondary(c, "Copy address", .{})) copy(a, c, url);
    }
    {
        const s = step(c, 3, "Add it to your app", "In Claude, add a custom connector and paste the address. In Cursor, ChatGPT or another app, add it as an MCP server. When the app asks you to sign in, say yes on this computer.");
        defer s.end();
        const line = c.print("claude mcp add --transport http unbrowse-remote {s}", .{url});
        if (look.ghost(c, "Copy the line for Claude Code", .{})) copy(a, c, line);
    }
    {
        const s = step(c, 4, "Check it works", null);
        defer s.end();
        if (look.secondary(c, "Check", .{ .loading = a.store.isBusy("remote_check") })) a.checkRemote();
        if (a.remote_ok) |ok| {
            if (ok) look.status(c, .ok, a.remote_said.get()) else look.failText(c, a.remote_said.get());
        }
    }
}

/// One numbered step of the remote row: its number, its name and what to do, with room under them for its control
/// (draw it, then `end`).
fn step(c: *ui.Context, n: u8, name: []const u8, what: ?[]const u8) Step {
    const r = ui.div(c).row().wFull().gap(12).itemsStart();
    {
        const dot = ui.div(c).w(22).h(22).roundedFull().bg(look.x(c).selected).itemsCenter().justifyCenter();
        defer dot.end();
        ui.text(c, c.print("{d}", .{n}), .{ .size = 12, .weight = .semibold });
    }
    const col = ui.div(c).column().grow().minW(0).gap(6);
    look.label(c, name);
    if (what) |w| look.body(c, w);
    return .{ .inner = col, .outer = r };
}

const Step = struct {
    inner: ui.Div,
    outer: ui.Div,
    fn end(s: Step) void {
        s.inner.end();
        s.outer.end();
    }
};

fn copy(a: *App, c: *ui.Context, s: []const u8) void {
    c.clipboard.write(c.clipboard.ctx, s);
    a.toaster.push(.{ .status = .success, .title = "Copied", .duration = 2 });
}

/// A gateway's host, as an owner reads it: `https://unbrowse.ai/` → `unbrowse.ai`.
pub fn hostOf(gateway: []const u8) []const u8 {
    var h = gateway;
    for ([_][]const u8{ "https://", "http://" }) |p| if (std.mem.startsWith(u8, h, p)) {
        h = h[p.len..];
    };
    if (std.mem.indexOfScalar(u8, h, '/')) |i| h = h[0..i];
    return if (h.len == 0) "unbrowse.ai" else h;
}

/// Whether the last answer connected something, or something already was.
fn anyConnected(a: *App) bool {
    if (a.clients()) |cs| for (cs) |cl| if (cl.found and cl.connected) return true;
    for (a.connect_results) |r| if (r.ok) return true;
    return false;
}

fn found_n(a: *App) usize {
    var n: usize = 0;
    if (a.clients()) |cs| for (cs) |cl| if (cl.found) {
        n += 1;
    };
    return n;
}

/// The Connect button, pressed or not: disabled while nothing ticked is left to connect, spinning while the node writes.
pub fn connectButton(a: *App, c: *ui.Context) bool {
    var any = false;
    if (a.clients()) |cs| for (cs, 0..) |cl, i| {
        if (a.connectable(cl) and a.connectTicked(i)) any = true;
    };
    return look.primary(c, "Connect", .{ .size = .md, .disabled = !any, .loading = a.store.isBusy("agent_connect") });
}

/// The Connect and Undo buttons of the Agent access screen.
pub fn buttons(a: *App, c: *ui.Context) void {
    const r = ui.div(c).row().wFull().gap(8).itemsCenter();
    defer r.end();
    if (connectButton(a, c)) a.sendConnect();
    if (look.secondary(c, "Undo", .{ .loading = a.store.isBusy("agent_connect_undo") })) a.undoConnect();
    if (a.connect_undone.len > 0) look.small(c, undoneWords(a, c));
}

/// What Undo put back, as a line: "Put back Cursor and Codex."
fn undoneWords(a: *App, c: *ui.Context) []const u8 {
    var line: std.ArrayList(u8) = .empty;
    line.appendSlice(c.alloc(), "Put back ") catch return "Put back.";
    for (a.connect_undone, 0..) |u, i| {
        if (i > 0) line.appendSlice(c.alloc(), if (i + 1 == a.connect_undone.len) " and " else ", ") catch {};
        line.appendSlice(c.alloc(), u.name) catch {};
    }
    line.append(c.alloc(), '.') catch {};
    return line.items;
}

/// One row for each client found on this computer, and a line saying so when there is none.
pub fn list(a: *App, c: *ui.Context) void {
    const cs = a.clients() orelse {
        look.empty(c, "Looking for agents on this computer…");
        return;
    };
    var shown: usize = 0;
    for (cs, 0..) |cl, i| {
        if (!cl.found) continue;
        if (shown > 0) look.rule(c);
        shown += 1;
        row(a, c, cl, i);
    }
    if (shown == 0) look.empty(c, "No agent found on this computer yet.");
}

fn row(a: *App, c: *ui.Context, cl: types.AgentClient, i: usize) void {
    ui.key(c, cl.id);
    const r = ui.div(c).row().wFull().px(16).py(12).gap(12).itemsCenter();
    defer r.end();
    const result = a.connectResult(cl.id);
    {
        const words = ui.div(c).column().grow().minW(0).gap(2);
        defer words.end();
        if (a.connectable(cl)) {
            var on = a.connectTicked(i);
            if (ui.checkbox(c, cl.name, &on) and i < a.connect_off.len) a.connect_off[i] = !on;
        } else ui.text(c, cl.name, .{ .size = 13.5, .weight = .medium });
        if (cl.note) |note| if (note.len > 0) look.small(c, note);
    }
    if (rowWords(c, cl, result)) |w| {
        const failed = if (result) |res| !res.ok else false;
        if (failed) look.failText(c, w) else ui.text(c, w, .{ .size = 13, .color = look.x(c).text2 });
    }
}

/// What a row says on its right, in plain words: what the last answer did for it, else that it is connected already.
fn rowWords(c: *ui.Context, cl: types.AgentClient, result: ?types.ConnectResult) ?[]const u8 {
    if (result) |r| {
        if (!r.ok) return r.@"error" orelse "It didn't work, and nothing was changed.";
        if (r.restart_needed) return c.print("Connected: quit and reopen {s}", .{cl.name});
        return "Connected";
    }
    return if (cl.connected) "Connected" else null;
}
