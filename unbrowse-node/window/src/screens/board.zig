//! Leaderboard (Leaderboard.tsx): contributors ranked by the paid fetches
//! their routes served, read from the chain's own logs. Stake never appears.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const fmt = @import("../fmt.zig");
const App = @import("../app.zig").App;

const cols = [_]look.Col{
    .{ .name = "Rank", .w = 44, .end = true },
    .{ .name = "Contributor" },
    .{ .name = "Entries listed", .w = 96, .end = true },
    .{ .name = "Paid fetches", .w = 96, .end = true },
    .{ .name = "Sites", .w = 56, .end = true },
    .{ .name = "Earned", .w = 120, .end = true },
};

pub fn view(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    {
        const h = look.header(c, "Leaderboard", "Contributors ranked by the paid fetches their routes served, computed from the chain's listing and claim logs, so anyone can recompute it. Test USDC on the local chain.");
        h.end();
    }
    const rows = a.store.list(.board);
    const me = if (a.store.get(.wallet)) |w| w.address else "";
    {
        const t = look.tableHead(c, "All time", fmt.count(fa, @floatFromInt(rows.len)), &cols);
        defer t.end();
        if (a.store.err(.board)) |e| if (!a.store.loaded(.board)) {
            look.rule(c);
            const d = ui.div(c).wFull().p(16);
            defer d.end();
            look.failText(c, e);
        };
        if (rows.len == 0 and a.store.loaded(.board)) {
            look.rule(c);
            look.empty(c, "No entries listed on this chain yet. List a route and it appears here once an agent pays for it.");
        }
        for (rows, 0..) |r, i| {
            const you = me.len > 0 and std.ascii.eqlIgnoreCase(me, r.contributor);
            var tr = look.tableRow(c, r.contributor, false);
            if (you) tr = tr.bg(look.x(c).selected);
            defer tr.end();
            {
                const cell = look.cellBox(c, cols[0]);
                defer cell.end();
                look.figure(c, c.print("{d}", .{i + 1}), false);
            }
            {
                const cell = look.cellBox(c, cols[1]);
                defer cell.end();
                const rr = ui.div(c).row().gap(8).itemsCenter();
                defer rr.end();
                look.mono(c, fmt.short(fa, r.contributor), c.theme.text);
                if (you) {
                    look.chip(c, "You", false);
                    if (look.ghost(c, "Your routes", .{})) a.go(.routes);
                }
            }
            inline for (.{ .{ 2, "entries" }, .{ 3, "lines" }, .{ 4, "sites" } }) |p| {
                const cell = look.cellBox(c, cols[p[0]]);
                defer cell.end();
                look.figure(c, fmt.count(fa, @field(r, p[1])), false);
            }
            const cell = look.cellBox(c, cols[5]);
            defer cell.end();
            look.figure(c, c.print("{s} USDC", .{fmt.usdcd(fa, r.earned, 3)}), false);
        }
    }
    look.small(c, "Past amounts only, never a projection. Ranking counts paid fetches that passed; bonds and holdings never enter it.");
}

pub fn dialogs(a: *App, c: *ui.Context) void {
    _ = a;
    _ = c;
}
