//! First run: the terms and the choice to stay off the network, before anything else the window shows. The node holds
//! off joining until it is answered (`terms::standing`), and it comes back whenever the node carries a newer version.
//! Only pressing Open my node answers it: seeing it sends nothing. The words are the node's (`terms_text`), since the
//! node updates by itself and can be newer than this window.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const art = @import("../art.zig");
const App = @import("../app.zig").App;

/// What the first-run screen keeps between frames: which document it shows, whether it has asked the node for them,
/// and the owner's choice on the network, none until they make one.
pub const State = struct {
    tab: usize = 0,
    asked: bool = false,
    keep_off: ?bool = null,
};

pub fn view(a: *App, c: *ui.Context) void {
    if (!a.first_run.asked) {
        a.first_run.asked = true;
        a.store.fetch(.terms_text);
    }
    const page = ui.div(c).column().sizeFull().bg(c.theme.surface).px(48).pt(46).pb(24).gap(14);
    defer page.end();
    {
        const brand = ui.div(c).row().gap(8).itemsCenter();
        defer brand.end();
        art.mark(c, 24);
        ui.text(c, "Unbrowse", .{ .size = 17, .weight = .semibold });
    }
    look.title(c, "Before your node joins the network");
    look.body(c, "Your node stays off the network until you answer here. Routes go straight between nodes run by other people, and what your node shares, serves and calls is your responsibility, not Unbrowse's.");
    const text = a.store.get(.terms_text);
    {
        const tabs = ui.div(c).row().gap(4).itemsCenter();
        defer tabs.end();
        for ([_][]const u8{ "Terms of Service", "Privacy Policy" }, 0..) |label, i| {
            ui.key(c, label);
            const pressed = if (a.first_run.tab == i) look.primary(c, label, .{}) else look.secondary(c, label, .{});
            if (pressed) a.first_run.tab = i;
        }
        if (text) |t| ui.text(c, c.print("Version {s}", .{t.version}), .{ .size = 12, .color = look.x(c).text3 });
    }
    {
        const box = ui.div(c).column().grow().wFull().minW(0).scrollY().p(16).gap(10).rounded(10).bg(look.x(c).well);
        defer box.end();
        if (text) |t| document(c, if (a.first_run.tab == 0) t.terms else t.privacy) else look.body(c, a.store.err(.terms_text) orelse "Reading the terms…");
    }
    var off = a.keepOff();
    if (ui.checkbox(c, "Keep my node off the network", &off)) a.first_run.keep_off = off;
    look.small(c, if (off) "Routes stay on this computer and your agents keep working. You can join later in Settings." else "Your node joins the network when you open it. You can leave later in Settings.");
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const r = ui.div(c).row().wFull().gap(12).itemsCenter();
        defer r.end();
        // No answer can be given to terms that weren't there to read.
        if (look.primary(c, "Open my node", .{ .size = .md, .disabled = text == null, .loading = a.store.isBusy("accept_terms") })) a.acceptTerms();
        look.small(c, "Opening your node records that you were shown these terms.");
    }
}

/// A document as written in Markdown, its lines wrapped by hand: each paragraph and list item runs together and wraps
/// to the window, and its headings stand out.
fn document(c: *ui.Context, text: []const u8) void {
    var blocks = std.mem.tokenizeSequence(u8, text, "\n\n");
    while (blocks.next()) |block| {
        const b = std.mem.trim(u8, block, " \n");
        if (std.mem.startsWith(u8, b, "#")) {
            ui.text(c, std.mem.trimStart(u8, b, "# "), .{ .size = 14, .weight = .semibold, .wrap = true });
            continue;
        }
        var start: usize = 0;
        while (start < b.len) {
            const end = if (std.mem.indexOfPos(u8, b, start + 1, "\n- ")) |i| i else b.len;
            const part = c.alloc().dupe(u8, b[start..end]) catch return;
            std.mem.replaceScalar(u8, part, '\n', ' ');
            look.body(c, std.mem.trim(u8, part, " "));
            start = end + 1;
        }
    }
}
