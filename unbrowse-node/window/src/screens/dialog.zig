//! The foot every dialog ends with: the last action's error, if it failed, then the row of buttons with the way out
//! first. The caller adds the dialog's own action and ends it.
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const look = @import("../look.zig");
const App = @import("../app.zig").App;

pub fn foot(a: *App, c: *ui.Context, cancel: []const u8) ui.Div {
    if (a.err.len > 0) look.failText(c, a.err.get());
    const f = look.footer(c);
    if (look.secondary(c, cancel, .{ .size = .md })) a.close();
    return f;
}
