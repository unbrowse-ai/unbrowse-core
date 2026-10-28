//! Agent access (Access.tsx): payments waiting on the owner, the agents
//! that can reach this node, and how an agent connects.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const fmt = @import("../fmt.zig");
const App = @import("../app.zig").App;

pub fn view(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    {
        const h = look.header(c, "Agent access", "Agents reach this node on this machine with their own key. A payment over a key's threshold stops here for you first.");
        h.end();
    }
    const waiting = a.store.list(.approvals);
    {
        const p = look.panel(c, "Waiting on you", c.print("{d}", .{waiting.len}));
        defer p.end();
        look.panelBody(c);
        if (waiting.len == 0) look.empty(c, "Nothing waiting. When an agent's call pays more than its key's threshold, or can't say how much, it waits here for up to five minutes.");
        for (waiting, 0..) |w, i| {
            if (i > 0) look.rule(c);
            const it = look.item(c, w.id, c.print("{s} wants to pay {s} on {s}", .{ w.agent, if (w.amount_usd) |amt| fmt.usd(fa, amt) else "an unknown amount", w.site }), w.what);
            defer it.end();
            it.right();
            if (look.primary(c, "Review", .{ .size = .xs })) a.ask();
        }
    }
    const port = a.port();
    const example = c.print(
        \\# Claude Code, with the token from the agent's key:
        \\claude mcp add --transport http unbrowse http://127.0.0.1:{d}/mcp --header "Authorization: Bearer $UNBROWSE_AGENT_TOKEN"
        \\
        \\# Any agent, or a script:
        \\unb do search Hacker News stories --url "https://hn.algolia.com/?q=rust"
        \\unb do search Hacker News stories q=tauri
        \\unb search hn stories
    , .{port});
    const r = ui.div(c).row().wFull().gap(16).itemsStart();
    defer r.end();
    {
        const col = ui.div(c).column().w(340);
        defer col.end();
        var live: std.ArrayList(@import("../types.zig").Agent) = .empty;
        for (a.store.list(.agents_list)) |ag| if (!ag.revoked and ag.expires > a.now) live.append(fa, ag) catch {};
        const p = look.panel(c, "Agents that can reach this node", c.print("{d}", .{live.items.len}));
        defer p.end();
        look.panelBody(c);
        if (live.items.len == 0) look.empty(c, "No agent keys yet. Create one on Wallet; it comes with the setup an agent needs.");
        for (live.items, 0..) |ag, i| {
            if (i > 0) look.rule(c);
            const it = look.item(c, c.print("agent-{d}", .{ag.index}), ag.name, c.print("Asks above {s}, key expires {s}", .{ if (ag.approval_usd > 0) fmt.usd(fa, ag.approval_usd) else "every payment", fmt.date(fa, ag.expires) }));
            it.right();
            it.end();
        }
    }
    {
        const col = ui.div(c).column().grow().minW(0);
        defer col.end();
        const p = look.panel(c, "How an agent connects", c.print("127.0.0.1:{d}", .{port}));
        defer p.end();
        look.panelBody(c);
        const b = look.pad(c);
        defer b.end();
        look.body(c, "The node listens on this machine only. An agent searches for a route, has the node learn one when none fits, and calls it; a listed route's fee goes on the agent's voucher only if the call passes.");
        look.well(c, example);
        if (look.secondary(c, "Copy example requests", .{})) {
            c.clipboard.write(c.clipboard.ctx, example);
            a.toaster.push(.{ .status = .success, .title = "Copied", .duration = 2 });
        }
    }
}
