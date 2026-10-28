//! Settings (Settings.tsx): two columns per section, what it is on the left
//! and its controls on the right. Every control saves itself.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const kit = nanoui.kit;
const look = @import("../look.zig");
const App = @import("../app.zig").App;

pub fn view(a: *App, c: *ui.Context) void {
    const s = a.store.get(.settings) orelse {
        look.body(c, a.store.err(.settings) orelse "Loading settings…");
        return;
    };
    {
        const h = look.header(c, "Settings", "Changes save as you make them, to ~/.unbrowse/settings.json on this machine.");
        h.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    const version = if (a.store.get(.node_info)) |i| i.version else "";
    {
        const sec = section(c, "This node", c.print("{s}, version {s}. Pausing stops agents' calls through the local API until you resume.", .{ a.nodeName(), version }));
        defer sec.end();
        toggle(a, c, "Paused", "Agents get a clear refusal while paused", s.paused, "paused");
        toggle(a, c, "Map while browsing", "Walks the node's browser makes can be kept as routes", s.map_while_browsing, "map_while_browsing");
        toggle(a, c, "Reach private networks", "Let calls follow a public name to an address inside this network, for an intranet. Off: such a name is refused.", s.private_network, "private_network");
        if (!a.port_seeded) {
            a.port_field.set(c.print("{d}", .{s.api_port}));
            a.port_seeded = true;
        }
        const f = kit.field(c, "Agent API port", .{ .hint = "Takes effect the next time the node starts." });
        const r = ui.div(c).row().gap(8).itemsCenter();
        const res = ui.textField(c, &a.port_field, .{ .width = .{ .px = 120 } });
        const p = std.fmt.parseInt(u16, std.mem.trim(u8, a.port_field.text(), " "), 10) catch 0;
        const ok = p > 1023 and p != s.api_port;
        if ((look.secondary(c, "Save port", .{ .disabled = !ok }) or (res.submitted and ok))) a.saveSetting("api_port", .{ .integer = p });
        r.end();
        f.end();
    }
    look.rule(c);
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
    const res = ui.textField(c, &a.exclude, .{ .width = .fill, .placeholder = "www.ocbc.com" });
    const host = hostOf(c, a.exclude.text());
    if ((look.secondary(c, "Exclude", .{ .disabled = host.len == 0, .size = .md }) or res.submitted) and host.len > 0) {
        setExcluded(a, s.excluded, host, null);
        a.exclude.clear();
    }
}

/// "https://www.ocbc.com/x" → "www.ocbc.com".
fn hostOf(c: *ui.Context, v: []const u8) []const u8 {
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
    a.saveSetting("excluded", .{ .array = arr });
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
    if (ui.toggle(c, "", &v)) a.saveSetting(key, .{ .bool = v });
}
