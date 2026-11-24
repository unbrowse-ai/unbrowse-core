//! Drop, the node's spotlight (`drop/`, `unbrowse-drop`): the window starts it beside itself when it opens, on
//! Linux. Drop runs on, hidden and warm, after the window closes, so Ctrl+Space keeps working; a Drop already
//! running answers the start by exiting, so opening the window again starts no second one.
const std = @import("std");
const builtin = @import("builtin");

/// Where `unbrowse-drop` sits: beside the window (zig-out/bin, /opt/unbrowse). None elsewhere: on a Mac or Windows
/// there is no Drop yet, and `UNB_NO_DROP=1` keeps it off.
pub fn program(buf: []u8, os: std.Target.Os.Tag, exe_dir: []const u8, no_drop: ?[]const u8) ?[]const u8 {
    if (os != .linux) return null;
    if (no_drop) |v| if (v.len > 0 and !std.mem.eql(u8, v, "0")) return null;
    return std.fmt.bufPrint(buf, "{s}/unbrowse-drop", .{exe_dir}) catch null;
}

/// Starts Drop detached, its output in `<dir>/drop.log`: the system's child, not the window's.
pub fn start(io: std.Io, exe_dir: []const u8, dir: []const u8, no_drop: ?[]const u8) void {
    var buf: [1024]u8 = undefined;
    const exe = program(&buf, builtin.os.tag, exe_dir, no_drop) orelse return;
    std.Io.Dir.cwd().access(io, exe, .{}) catch return;
    var lbuf: [600]u8 = undefined;
    const log = std.fmt.bufPrint(&lbuf, "{s}/drop.log", .{dir}) catch return;
    std.Io.Dir.cwd().createDirPath(io, dir) catch {};
    var child = std.process.spawn(io, .{
        .argv = &.{ "/bin/sh", "-c", "nohup \"$0\" >>\"$1\" 2>&1 </dev/null &", exe, log },
        .stdin = .ignore,
        .stdout = .ignore,
        .stderr = .ignore,
        .pgid = if (builtin.os.tag == .windows) null else 0,
    }) catch return;
    _ = child.wait(io) catch {};
}

test "the window starts the Drop beside it, on Linux alone, unless UNB_NO_DROP is set" {
    const t = std.testing;
    var buf: [256]u8 = undefined;
    try t.expectEqualStrings("/opt/unbrowse/unbrowse-drop", program(&buf, .linux, "/opt/unbrowse", null).?);
    try t.expectEqualStrings("/opt/unbrowse/unbrowse-drop", program(&buf, .linux, "/opt/unbrowse", "0").?);
    try t.expectEqualStrings("/opt/unbrowse/unbrowse-drop", program(&buf, .linux, "/opt/unbrowse", "").?);
    try t.expect(program(&buf, .linux, "/opt/unbrowse", "1") == null);
    try t.expect(program(&buf, .macos, "/Applications/Unbrowse.app/Contents/MacOS", null) == null);
    try t.expect(program(&buf, .windows, "C:/Unbrowse", null) == null);
}
