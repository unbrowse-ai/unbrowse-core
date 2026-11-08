//! Agent access (Access.tsx): the agents that can reach this node, and how
//! an agent connects. No call waits on the owner: the node pays a route's fee
//! itself, up to the owner's per-fetch maximum (Settings).
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const fmt = @import("../fmt.zig");
const App = @import("../app.zig").App;

pub fn view(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    {
        const max = if (a.store.get(.settings)) |s| s.max_fetch_usdc else 0.05;
        const pays = if (max > 0) c.print("up to ${d} a fetch", .{max}) else "nothing (free routes only)";
        const h = look.header(c, "Agent access", c.print("Agents reach this node on this machine with their own key, and never wait for you: the node pays another contributor's route fee from your balance itself, {s} (Settings), and each agent stays within its daily limit.", .{pays}));
        h.end();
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
        if (live.items.len == 0) look.emptyOr(c, a.store.failedToLoad(.agents_list), "No agents yet. Add one on Money; it comes with the setup an agent needs.");
        for (live.items, 0..) |ag, i| {
            if (i > 0) look.rule(c);
            const it = look.item(c, c.print("agent-{d}", .{ag.index}), ag.name, c.print("Daily limit ${s}, key expires {s}", .{ fmt.usdcd(fa, ag.cap_usdc, 2), fmt.date(fa, ag.expires) }));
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
