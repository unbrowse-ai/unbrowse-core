//! Where key focus goes around Drop: the host's rules, pure, so they are tested without a desktop (main.zig calls
//! them; linux.zig does the X11 work).
const std = @import("std");

/// What the host knew when it looked again, `settle` ms after a focus out (main.zig `onFocusSettled`).
pub const Settled = struct {
    /// Global hotkey presses so far, and their count at the focus out.
    hotkeys: u32,
    hotkeys_at_out: u32,
    visible: bool,
    dismissing: bool,
    /// Drop's window has key focus again.
    active: bool,
};

/// The owner left for another app: dismiss. Not when the focus out was the hotkey's own key grab (a press came
/// after it: the hotkey opens or closes Drop itself), nor when Drop has the keys back, nor when it is going anyway.
pub fn ownerLeft(s: Settled) bool {
    if (s.hotkeys != s.hotkeys_at_out) return false;
    if (!s.visible or s.dismissing) return false;
    return !s.active;
}

/// Which window gets the keys back when Drop hides (0: none, leave it to the desktop). The one that had them when
/// Drop opened, unless the dismiss was the owner clicking into another app: that one has them already.
pub fn giveBackTo(prev: c_ulong, lost_focus: bool) c_ulong {
    return if (lost_focus) 0 else prev;
}

const t = std.testing;

// Bug, 2026-11-23 (programme 3f81a9 step 4, drop/tools/spotlight.sh check 3): Ctrl+Space with Drop open dismissed it
// on the key grab's focus out and then opened it again on the key itself, so the hotkey never closed Drop.
test "Ctrl+Space with Drop open closes it: the hotkey's own grab is not the owner leaving" {
    try t.expect(!ownerLeft(.{ .hotkeys = 2, .hotkeys_at_out = 1, .visible = true, .dismissing = false, .active = false }));
    try t.expect(!ownerLeft(.{ .hotkeys = 2, .hotkeys_at_out = 1, .visible = true, .dismissing = true, .active = false }));
}

test "a click into another app dismisses Drop; focus back on Drop or a dismiss under way does not" {
    try t.expect(ownerLeft(.{ .hotkeys = 1, .hotkeys_at_out = 1, .visible = true, .dismissing = false, .active = false }));
    try t.expect(!ownerLeft(.{ .hotkeys = 1, .hotkeys_at_out = 1, .visible = true, .dismissing = false, .active = true }));
    try t.expect(!ownerLeft(.{ .hotkeys = 1, .hotkeys_at_out = 1, .visible = true, .dismissing = true, .active = false }));
    try t.expect(!ownerLeft(.{ .hotkeys = 1, .hotkeys_at_out = 1, .visible = false, .dismissing = false, .active = false }));
}

test "Esc or the hotkey gives the keys back to the app that had them; a click into another app leaves them there" {
    try t.expectEqual(@as(c_ulong, 0xc00003), giveBackTo(0xc00003, false));
    try t.expectEqual(@as(c_ulong, 0), giveBackTo(0xc00003, true));
    try t.expectEqual(@as(c_ulong, 0), giveBackTo(0, false));
}
