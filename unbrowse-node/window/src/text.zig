//! A short string kept in place: no allocation per event or per frame. What is longer than its room is cut at it.
const std = @import("std");

pub fn Fixed(comptime cap: usize) type {
    return struct {
        const Self = @This();
        buf: [cap]u8 = undefined,
        len: usize = 0,

        pub fn of(s: []const u8) Self {
            var t: Self = .{};
            t.set(s);
            return t;
        }

        pub fn set(t: *Self, s: []const u8) void {
            t.len = @min(s.len, cap);
            @memcpy(t.buf[0..t.len], s[0..t.len]);
        }

        pub fn get(t: *const Self) []const u8 {
            return t.buf[0..t.len];
        }
    };
}

/// The longest unbrowse:// link the window takes (link_scheme.zig) and holds whole.
pub const max_link = 512;

/// Room for a host, a route's name, an agent's, an error line.
pub const Text = Fixed(256);

test "a fixed string keeps what fits and cuts the rest" {
    var t: Fixed(4) = .{};
    t.set("ab");
    try std.testing.expectEqualStrings("ab", t.get());
    t.set("abcdef");
    try std.testing.expectEqualStrings("abcd", t.get());
    try std.testing.expectEqualStrings("xy", Fixed(4).of("xy").get());
}
