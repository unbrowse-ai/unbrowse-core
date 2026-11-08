//! Settings (Settings.tsx): two columns per section, what it is on the left
//! and its controls on the right. Every control saves itself.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const kit = nanoui.kit;
const look = @import("../look.zig");
const Text = @import("../text.zig").Text;
const types = @import("../types.zig");
const App = @import("../app.zig").App;
const money = @import("money.zig");

/// What the Settings screen keeps between frames: its folds, and the fields the owner types in, each seeded from the
/// node's settings (`App.seed`) with the value it last showed.
pub const State = struct {
    /// The Security fold and the Advanced fold: closed until the owner opens them.
    security_open: bool = false,
    advanced: bool = false,
    exclude: ui.TextBuffer = .{},
    port_field: ui.TextBuffer = .{},
    port_seen: Text = .{},
    /// The per-fetch maximum.
    max_fetch_field: ui.TextBuffer = .{},
    max_fetch_seen: Text = .{},
    /// The earn-from-use stake budget.
    auto_stake_field: ui.TextBuffer = .{},
    auto_stake_seen: Text = .{},
};

pub fn view(a: *App, c: *ui.Context) void {
    const s = a.store.get(.settings) orelse {
        look.body(c, a.store.err(.settings) orelse "Loading settings…");
        return;
    };
    {
        const h = look.header(c, "Settings", "Changes save as you make them, to ~/.unbrowse/settings.json on this machine.");
        h.end();
    }
    const version = if (a.store.get(.node_info)) |i| i.version else "";
    {
        const sec = section(c, "This node", c.print("{s}, version {s}. Pausing stops agents' calls through the local API until you resume.", .{ a.nodeName(), version }));
        defer sec.end();
        toggle(a, c, "Paused", "Agents get a clear refusal while paused", s.paused, "paused");
        toggle(a, c, "Join the peer network", "Off, your routes stay on this computer from the node's next start. On, it joins as soon as it sees this.", s.peer_network, "peer_network");
        toggle(a, c, "Map while browsing", "Walks the node's browser makes can be kept as routes", s.map_while_browsing, "map_while_browsing");
        toggle(a, c, "Serve routes for others", c.print("Hold and serve other nodes' routes (up to {d} GB) so you earn the 5% serving share when a seeker routes through you. Holding locks nothing.", .{@as(u64, @intFromFloat(s.storage_gb))}), s.hold_routes, "hold_routes");
        toggle(a, c, "Reach private networks", "Let calls follow a public name to an address inside this network, for an intranet. Off: such a name is refused.", s.private_network, "private_network");
        toggle(a, c, "Keep up to date", updates(a, c, s.auto_update), s.auto_update, "auto_update");
        toggle(a, c, "Answer bounties for me", "Your agent judges each bounty; the node reports your routes for them, releases yours when your agent uses a reported route, says it works and you allow it, and declines unanswered reports before a stake can burn.", s.bounty_auto, "bounty_auto");
        App.seed(&a.settings.port_field, &a.settings.port_seen, c.print("{d}", .{s.api_port}));
        const f = kit.field(c, "Agent API port", .{ .hint = "Takes effect the next time the node starts." });
        const r = ui.div(c).row().gap(8).itemsCenter();
        const res = ui.textField(c, &a.settings.port_field, .{ .width = .{ .px = 120 } });
        const p = std.fmt.parseInt(u16, std.mem.trim(u8, a.settings.port_field.text(), " "), 10) catch 0;
        const ok = p > 1023 and p != s.api_port;
        if ((look.secondary(c, "Save port", .{ .disabled = !ok }) or (res.submitted and ok))) a.store.patchSettings("api_port", .{ .integer = p });
        r.end();
        f.end();
    }
    look.rule(c);
    sharing(a, c, s.share_routes, s.list_per_day);
    look.rule(c);
    paying(a, c, s.max_fetch_usdc);
    look.rule(c);
    account(a, c);
    look.rule(c);
    security(a, c);
    look.rule(c);
    browser(a, c);
    look.rule(c);
    mapping(a, c, s);
    // Advanced: staking on the routes the agents use.
    look.rule(c);
    {
        const r = ui.div(c).row().wFull().gap(8).itemsCenter();
        defer r.end();
        if (look.ghost(c, if (a.settings.advanced) "Advanced  ▾" else "Advanced  ›", .{})) a.settings.advanced = !a.settings.advanced;
        look.small(c, "Staking on the routes your agents use");
    }
    if (a.settings.advanced) earning(a, c, s.auto_stake_unb, s.check_budget_usdc);
}

/// A linked wallet, which is optional: signed in with email or Google in the browser, linked to this node by one
/// signature. The node needs none: it is on the network with its own wallet (spec §86).
fn account(a: *App, c: *ui.Context) void {
    const sec = section(c, "Linked wallet", "Your node has its own Arc wallet and needs no account. Link a wallet with email or Google in your browser and earnings cash out to it. This node keeps only the signature that links them.");
    defer sec.end();
    const l = a.store.get(.link_status) orelse return look.body(c, "Reading…");
    if (l.owner) |owner| {
        const r = ui.div(c).row().wFull().gap(8).itemsCenter();
        defer r.end();
        look.label(c, "Linked");
        look.mono(c, c.print("Wallet {s}", .{@import("../fmt.zig").short(c.alloc(), owner)}), null);
        ui.spacer(c);
        if (look.secondary(c, "Unlink", .{ .loading = a.store.isBusy("unlink") })) a.store.act(.generic, "unlink", "{}");
    } else money.signIn(a, c);
}

/// Security: the node's backup key, folded away until the owner opens it.
fn security(a: *App, c: *ui.Context) void {
    const sec = section(c, "Security", "Your node's backup key brings it back on a new computer with everything on it: its balance, earnings and agents. Keep it off this computer.");
    defer sec.end();
    if (look.ghost(c, if (a.settings.security_open) "Backup key  ▾" else "Backup key  ›", .{})) a.settings.security_open = !a.settings.security_open;
    if (a.settings.security_open) recovery(a, c);
}

/// The node's recovery phrase: 12 seed words for a node made from them, which open its wallet in any wallet app, or 24
/// words for an older node, which bring back this node only. The word count says which. Shown only while asked for,
/// never kept anywhere but on screen, wiped on hide.
fn recovery(a: *App, c: *ui.Context) void {
    const p = look.panel(c, "Recovery phrase", "Settings, Security");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c);
    defer b.end();
    look.body(c, "These words are your node's backup key. Everything comes from it: its balance, every agent, every derived password. Write them down and keep them off this computer: anyone with them has all of it.");
    var all: [24][]const u8 = undefined;
    var n: usize = 0;
    if (a.phrase) |words| {
        var it = std.mem.tokenizeScalar(u8, words, ' ');
        while (it.next()) |w| : (n += 1) {
            if (n == all.len) break;
            all[n] = w;
        }
        look.small(c, if (n == 12)
            "These 12 words are a standard wallet's seed words. They open this node's wallet, the same address, in MetaMask, Rabby or any other wallet app, and bring this node back here or on another computer."
        else
            "These 24 words are an older node's key. They bring back this node only: another wallet app reading them makes a different address. To open this node's wallet in a wallet app, export an encrypted backup of its key and import that.");
    } else look.small(c, "A node made with seed words shows 12, which open its wallet in any wallet app. An older node shows 24, which bring back this node only.");
    if (a.phrase != null) {
        const grid = ui.div(c).row().wFull().gap(12).p(12).rounded(10).border(look.x(c).frame);
        defer grid.end();
        c.node(grid.index).style.selectable = true;
        const rows = (n + 3) / 4;
        for (0..4) |col_i| {
            const col = ui.div(c).column().grow().gap(6);
            defer col.end();
            for (0..rows) |r| {
                const i = col_i * rows + r;
                if (i >= n) break;
                const line = ui.div(c).row().gap(8);
                defer line.end();
                ui.text(c, c.print("{d}", .{i + 1}), .{ .size = 12, .color = look.x(c).text3, .mono = true });
                ui.text(c, all[i], .{ .size = 13, .mono = true });
            }
        }
    }
    const r = ui.div(c).row().gap(8);
    defer r.end();
    if (a.phrase != null) {
        if (look.secondary(c, "Hide", .{})) a.hidePhrase();
    } else if (look.secondary(c, "Show the words", .{ .loading = a.store.isBusy("wallet_phrase") })) a.store.act(.wallet_phrase, "wallet_phrase", "{}");
    if (look.ghost(c, "Restore from the words", .{})) a.open(.restore_key);
}

fn restoreKey(a: *App, c: *ui.Context) void {
    const d = kit.dialog(c, "restorekey", &a.dialog_open, .{
        .title = "Restore from your words",
        .description = "Restoring replaces this node's key. The current one is kept in this computer's keychain, not deleted.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    {
        const f = look.field(c, "Your 12 or 24 words", .{});
        _ = ui.textField(c, &a.fields[0], .{ .width = .fill, .multiline = true, .max_lines = 4, .placeholder = "word word word …" });
        f.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const words = a.field(0);
        if (look.danger(c, "Replace this node's key", .{ .disabled = words.len == 0, .loading = a.store.isBusy("wallet_restore") }))
            a.store.actWith(.wallet_restore, "wallet_restore", .{ .words = words });
    }
    _ = d.end();
}

/// Settings' dialog: restoring the node's key from its words.
pub fn dialogs(a: *App, c: *ui.Context) void {
    if (a.dialog == .restore_key) restoreKey(a, c);
}

/// Sites the node never learns from.
fn mapping(a: *App, c: *ui.Context, s: types.Settings) void {
    const sec = section(c, "Mapping", "Sites your node never learns from: a walk there is refused before the browser opens.");
    defer sec.end();
    {
        const box = ui.div(c).column().wFull().bg(c.theme.surface).rounded(10).border(look.x(c).frame).clip();
        defer box.end();
        if (s.excluded.len == 0) {
            const d = ui.div(c).p(12);
            defer d.end();
            look.body(c, "No sites excluded.");
        }
        for (s.excluded, 0..) |h, i| {
            if (i > 0) look.rule(c);
            ui.key(c, h);
            const r = ui.div(c).row().wFull().px(12).py(8).itemsCenter();
            defer r.end();
            look.label(c, h);
            ui.spacer(c);
            if (look.ghost(c, c.print("Remove {s}", .{h}), .{})) setExcluded(a, s.excluded, null, h);
        }
    }
    const f = kit.field(c, "Exclude a site", .{});
    defer f.end();
    const r = ui.div(c).row().wFull().gap(8).itemsCenter();
    defer r.end();
    const res = ui.textField(c, &a.settings.exclude, .{ .width = .fill, .placeholder = "www.ocbc.com" });
    const host = excludedHost(c, a.settings.exclude.text());
    if ((look.secondary(c, "Exclude", .{ .disabled = host.len == 0, .size = .md }) or res.submitted) and host.len > 0) {
        setExcluded(a, s.excluded, host, null);
        a.settings.exclude.clear();
    }
}

/// What each sharing mode does, in a line (the web window's SHARE_HINTS).
pub fn shareHint(mode: []const u8) []const u8 {
    if (std.mem.eql(u8, mode, "all")) return "Lists every route you learn, once it has run successfully.";
    if (std.mem.eql(u8, mode, "off")) return "Lists nothing by itself. What is listed stays listed until you delist it.";
    return "Lists the routes your agents keep using, so listing costs stay small.";
}

/// Share routes I learn: which routes the node lists by itself, and delisting them all.
fn sharing(a: *App, c: *ui.Context, mode: []const u8, per_day: ?f64) void {
    const sec = section(c, "Share routes I learn", "Other nodes fetch a route you list and pay its fee; your agents' sessions never go with it. Listing costs you nothing: the node signs each listing, and the first payment for it puts it on the chain. It shares a bounded number a day.");
    defer sec.end();
    {
        const r = ui.div(c).row().gap(4).itemsCenter();
        defer r.end();
        for ([_][2][]const u8{ .{ "used", "Used" }, .{ "all", "All" }, .{ "off", "Off" } }) |m| {
            ui.key(c, m[0]);
            const on = std.mem.eql(u8, mode, m[0]);
            const pressed = if (on) look.primary(c, m[1], .{}) else look.secondary(c, m[1], .{});
            if (pressed and !on) {
                a.store.patchSettings("share_routes", .{ .string = m[0] });
            }
        }
    }
    const day: f64 = per_day orelse if (std.mem.eql(u8, mode, "all")) 20 else if (std.mem.eql(u8, mode, "off")) 0 else 5;
    look.small(c, if (std.mem.eql(u8, mode, "off")) shareHint(mode) else c.print("{s} At most {d} a day.", .{ shareHint(mode), @as(u64, @intFromFloat(day)) }));
    const r = ui.div(c).row().gap(8).itemsCenter();
    defer r.end();
    if (look.secondary(c, "Delist every route", .{ .loading = a.store.isBusy("delist_all") })) a.store.act(.generic, "delist_all", "{}");
    look.small(c, "Turning sharing off delists nothing; this does, and keeps each off until you share it again.");
}

/// The most the node pays to fetch one route another contributor lists. Agents spend up to it on their own: nothing
/// waits on the owner, and a route that costs more is passed over.
fn paying(a: *App, c: *ui.Context, max: f64) void {
    const sec = section(c, "Paying for routes", "Agents never wait for you. When another contributor's route does what an agent asks, the node fetches it and pays its fee itself, once; a route that costs more than this is passed over as if it weren't offered.");
    defer sec.end();
    App.seed(&a.settings.max_fetch_field, &a.settings.max_fetch_seen, c.print("{d}", .{max}));
    const f = kit.field(c, "Most the node pays to fetch one route, $", .{ .hint = "The most your node pays to fetch one route; 0 uses only free and your own routes" });
    defer f.end();
    const r = ui.div(c).row().gap(8).itemsCenter();
    defer r.end();
    const res = ui.textField(c, &a.settings.max_fetch_field, .{ .width = .{ .px = 120 } });
    const n = amount(a.settings.max_fetch_field.text());
    const ok = if (n) |v| v != max else false;
    if ((look.secondary(c, "Save maximum", .{ .disabled = !ok }) or (res.submitted and ok))) a.store.patchSettings("max_fetch_usdc", .{ .float = n.? });
}

/// Earn from routes I use (spec §74, §76.1 item 3): the most UNB the node stakes on the routes its agents pay for,
/// rebalanced by use at each epoch close. The budget starts at 0 (off) and the node never picks one: it goes on
/// only with a budget above 0 the owner types (`earn_from_use`), and 0 turns it off. The risk is said before it is on.
fn earning(a: *App, c: *ui.Context, budget: f64, check_budget: f64) void {
    const sec = section(c, "Earn from routes I use", "Stake on the routes your agents use and earn a share of their fees. Routes you list pay you nothing by themselves: their fees go to the stake on them.");
    defer sec.end();
    App.seed(&a.settings.auto_stake_field, &a.settings.auto_stake_seen, c.print("{d}", .{budget}));
    {
        const col = ui.div(c).column().wFull().gap(4);
        defer col.end();
        for (staking_said) |l| look.small(c, c.print("•  {s}", .{l}));
        look.small(c, c.print("•  Your agent may also check routes it doesn't use, spending at most ${d:.2} a day on checks.", .{check_budget}));
    }
    look.status(c, .idle, auto_stake_risk);
    const f = kit.field(c, "Your budget: most UNB points to stake", .{ .hint = if (budget > 0) "On. 0 turns it off." else "Off until you give a budget above 0. It starts at 0, and the node never picks one." });
    defer f.end();
    const r = ui.div(c).row().gap(8).itemsCenter();
    defer r.end();
    const res = ui.textField(c, &a.settings.auto_stake_field, .{ .width = .{ .px = 120 } });
    const n = amount(a.settings.auto_stake_field.text());
    const ok = if (n) |v| v != budget else false;
    const label = if (budget > 0 and n != null and n.? == 0) "Turn off" else if (budget > 0) "Save budget" else "Turn on";
    if ((look.secondary(c, label, .{ .disabled = !ok }) or (res.submitted and ok))) {
        const v = n.?;
        a.store.actWith(.generic, "earn_from_use", .{ .on = v > 0, .budget_unb = if (v > 0) @as(?f64, v) else null });
    }
}

/// What earning from use does, said plainly (Settings.tsx's EarnSection; docs/STAKE-ROUTES.md rule 1).
pub const staking_said = [_][]const u8{
    "Your node stakes UNB points on the routes your agents pay for, more on the ones they use most, up to your budget.",
    "Every paid use is a check of that exact recipe. A route's stakers share its contributor fees, by stake, from the epoch after they first check it.",
    "A route your agents stop using drops out; its stake cools for one epoch before it is free again.",
};

/// What the stake risks, said before it is turned on (the node's `autostake::RISK`, word for word).
pub const auto_stake_risk = "Stake the node puts on routes your agents use earns a share of those routes' fees. Nothing can take it: its only risk is a route losing its demand, so it earns less. Taking it off cools it one epoch.";

/// An amount the owner typed (the per-fetch maximum in USDC, the stake budget in UNB): finite and zero or more;
/// anything else is none.
pub fn amount(text: []const u8) ?f64 {
    const v = std.fmt.parseFloat(f64, std.mem.trim(u8, text, " \t")) catch return null;
    return if (std.math.isFinite(v) and v >= 0) v else null;
}

/// The browser the node walks and browses in: the Chromium browsers on this Mac, and Chrome for Testing to download.
fn browser(a: *App, c: *ui.Context) void {
    const sec = section(c, "Browser", "The browser the node walks and browses in. Any Chromium browser works: Chrome, Brave, Edge, Arc, Vivaldi. Safari and Firefox can't be driven the way the node records. A new choice applies to the next browser the node starts.");
    defer sec.end();
    const v = a.store.get(.browsers) orelse return look.body(c, a.store.err(.browsers) orelse "Looking for browsers…");
    const busy = a.store.anyBusy();
    if (v.using == null and !v.downloading) look.status(c, .fail, "No browser: agents can't browse until you install Chrome or download Chrome for Testing");
    var has_download = false;
    if (v.found.len > 0) {
        const box = ui.div(c).column().wFull().bg(c.theme.surface).rounded(10).border(look.x(c).frame).clip();
        defer box.end();
        for (v.found, 0..) |f, i| {
            has_download = has_download or f.downloaded;
            if (i > 0) look.rule(c);
            ui.key(c, f.path);
            const r = ui.div(c).row().wFull().px(12).py(8).gap(12).itemsCenter();
            defer r.end();
            {
                const w = ui.div(c).column().grow().minW(0).gap(2);
                defer w.end();
                look.label(c, f.name);
                ui.text(c, f.path, .{ .size = 12, .mono = true, .color = look.x(c).text2, .wrap = true });
            }
            if (same(v.using, f.path)) {
                look.status(c, .ok, if (same(v.chosen, f.path)) "In use, your choice" else "In use");
            } else if (look.secondary(c, c.print("Use {s}", .{f.name}), .{ .size = .xs, .disabled = busy })) {
                a.store.actWith(.generic, "choose_browser", .{ .path = f.path });
            }
        }
    }
    {
        const r = ui.div(c).row().gap(8).itemsCenter();
        defer r.end();
        if (v.chosen != null and look.ghost(c, "Let the node pick", .{ .size = .sm, .disabled = busy }))
            a.store.actWith(.generic, "choose_browser", .{ .path = @as(?[]const u8, null) });
        if (v.downloading) {
            look.status(c, .running, "Downloading Chrome for Testing");
        } else if (!has_download and look.secondary(c, "Download Chrome for Testing", .{ .disabled = busy })) {
            a.store.act(.generic, "download_browser", "{}");
        }
    }
    if (v.download_error) |e| look.status(c, .fail, c.print("The download failed: {s}", .{e}));
}

/// Where updates stand, in a line: what the node runs, what it's waiting to run, and what the network takes.
fn updates(a: *App, c: *ui.Context, on: bool) []const u8 {
    const u = a.store.get(.update_status) orelse return "New releases are fetched, checked against Unbrowse's signature and run once no call is under way.";
    if (u.outdated) return c.print("Version {s} is older than the network takes ({s}): the node stays off it until it updates.", .{ u.running, u.min_version orelse "" });
    if (!on) return c.print("Off: the node stays at version {s}.", .{u.running});
    if (!u.enabled) return c.print("Version {s} was built from source, so it doesn't update itself.", .{u.running});
    if (u.ready) |v| return c.print("Version {s} is ready: the node restarts into it once no call is running.", .{v});
    if (u.checking) return "Checking for a newer release…";
    if (u.@"error") |e| return c.print("The last check failed: {s}", .{e});
    if (u.latest) |v| if (!same(u.latest, u.running)) return c.print("Running {s}; {s} is the latest.", .{ u.running, v });
    return c.print("Up to date: version {s}. New releases are checked against Unbrowse's signature before they run.", .{u.running});
}

fn same(a: ?[]const u8, b: []const u8) bool {
    return if (a) |s| std.mem.eql(u8, s, b) else false;
}

/// "https://www.ocbc.com/x" → "www.ocbc.com".
/// A host the owner typed to keep the node off: any http(s):// and path dropped, in lower case, its port kept.
fn excludedHost(c: *ui.Context, v: []const u8) []const u8 {
    var s = std.mem.trim(u8, v, " \t");
    for ([_][]const u8{ "https://", "http://" }) |p| if (std.ascii.startsWithIgnoreCase(s, p)) {
        s = s[p.len..];
    };
    const end = std.mem.indexOfScalar(u8, s, '/') orelse s.len;
    return std.ascii.allocLowerString(c.alloc(), s[0..end]) catch "";
}

fn setExcluded(a: *App, now: []const []const u8, add: ?[]const u8, remove: ?[]const u8) void {
    var arena: std.heap.ArenaAllocator = .init(a.gpa);
    defer arena.deinit();
    var arr: std.json.Array = .init(arena.allocator());
    for (now) |h| if (remove == null or !std.mem.eql(u8, h, remove.?)) arr.append(.{ .string = h }) catch {};
    if (add) |h| arr.append(.{ .string = h }) catch {};
    a.store.patchSettings("excluded", .{ .array = arr });
}

fn section(c: *ui.Context, t: []const u8, description: []const u8) Section {
    const r = ui.div(c).row().wFull().gap(32).py(12).itemsStart();
    {
        const l = ui.div(c).column().w(300).gap(4);
        defer l.end();
        ui.text(c, t, .{ .size = 15, .weight = .semibold });
        look.body(c, description);
    }
    _ = ui.div(c).column().grow().minW(0).gap(16).p(16).rounded(12).bg(look.x(c).well);
    return .{ .c = c, .row = r };
}

/// A section's open boxes: `end` closes its controls' box, then the row.
const Section = struct {
    c: *ui.Context,
    row: ui.Div,
    fn end(s: Section) void {
        s.c.end();
        s.row.end();
    }
};

fn toggle(a: *App, c: *ui.Context, t: []const u8, hint: []const u8, on: bool, key: []const u8) void {
    ui.key(c, key);
    const r = ui.div(c).row().wFull().gap(16).itemsStart();
    defer r.end();
    const w = ui.div(c).column().grow().gap(2);
    look.label(c, t);
    look.small(c, hint);
    w.end();
    var v = on;
    if (look.toggle(c, &v)) a.store.patchSettings(key, .{ .bool = v });
}
