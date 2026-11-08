//! What the web window's page may ask of the owner's door over the app's
//! bridge (web.zig). The bridge signs with the owner's token, which can do
//! anything on the node, so it answers only the page the app loaded (by
//! origin) and only the commands that page sends. It asks the owner nothing
//! itself: the node opens its own dialog before a command that hands out a
//! secret, replaces its key or lets an agent spend more, whoever sent it, so
//! the owner answers once, where a page can't press the button.
const std = @import("std");

/// What the bridge does with one request from the page.
pub const Verdict = enum { refuse, send };

/// The owner commands the web window (app/ui) sends: written from each
/// command's `web` in the node's registry, so the bridge can't drift from the
/// node.
const commands = @import("door_commands.zig");
const sent = commands.sent;

/// The one thing the page reads by GET: a walk's picture.
const picture = "/owner/frame";

/// The verdict on `method` to `path` from a page the app loaded.
pub fn judge(method: []const u8, path: []const u8) Verdict {
    if (std.mem.eql(u8, method, "GET")) {
        if (!std.mem.startsWith(u8, path, picture)) return .refuse;
        const rest = path[picture.len..];
        return if (rest.len == 0 or rest[0] == '?') .send else .refuse;
    }
    if (!std.mem.eql(u8, method, "POST")) return .refuse;
    if (!std.mem.startsWith(u8, path, "/owner/")) return .refuse;
    const cmd = path["/owner/".len..];
    for (sent) |c| if (std.mem.eql(u8, cmd, c)) return .send;
    return .refuse;
}

/// `scheme://host[:port]` of `url`, or null when it has no scheme.
pub fn origin(url: []const u8) ?[]const u8 {
    const start = (std.mem.indexOf(u8, url, "://") orelse return null) + "://".len;
    const end = std.mem.indexOfAnyPos(u8, url, start, "/?#") orelse url.len;
    if (end == start) return null;
    return url[0..end];
}

/// Whether the page at `url` is the one the app loaded, from `expected` (an origin).
pub fn isOurs(expected: []const u8, url: []const u8) bool {
    const got = origin(url) orelse return false;
    return std.ascii.eqlIgnoreCase(got, expected);
}

test "the bridge sends only the commands the window uses" {
    try std.testing.expect(judge("POST", "/owner/routes") == .send);
    try std.testing.expect(judge("POST", "/owner/save_settings") == .send);
    try std.testing.expect(judge("POST", "/owner/import_session") == .refuse);
    try std.testing.expect(judge("POST", "/owner/routes?x=1") == .refuse);
    try std.testing.expect(judge("POST", "/owner/") == .refuse);
    try std.testing.expect(judge("POST", "/v1/whoami") == .refuse);
    try std.testing.expect(judge("DELETE", "/owner/routes") == .refuse);
}

test "the bridge sends stake, earnings, pricing and the owner's hands as the node names them, and never the old pledges or bond" {
    for ([_][]const u8{ "stake_route", "withdraw_unb", "withdraw_earned", "set_pricing", "hands_input", "update_status" }) |c| {
        var buf: [64]u8 = undefined;
        try std.testing.expect(judge("POST", try std.fmt.bufPrint(&buf, "/owner/{s}", .{c})) == .send);
    }
    for ([_][]const u8{ "pledge", "request_unpledge", "unpledge", "set_route_fee", "post_bond", "request_unbond", "unbond", "withdraw_vested", "leave", "fraud_commit", "vote_commit" }) |c| {
        var buf: [64]u8 = undefined;
        try std.testing.expect(judge("POST", try std.fmt.bufPrint(&buf, "/owner/{s}", .{c})) == .refuse);
    }
}

test "a command that hands out a secret goes on to the node, which asks the owner itself" {
    for ([_][]const u8{ "wallet_phrase", "vault_reveal", "wallet_export", "wallet_import", "wallet_restore", "agent_set_cap" }) |c| {
        var buf: [64]u8 = undefined;
        try std.testing.expect(judge("POST", try std.fmt.bufPrint(&buf, "/owner/{s}", .{c})) == .send);
    }
}

test "a GET reads a walk's picture and nothing else" {
    try std.testing.expect(judge("GET", "/owner/frame?walk=abc") == .send);
    try std.testing.expect(judge("GET", "/owner/frame") == .send);
    try std.testing.expect(judge("GET", "/owner/events") == .refuse);
    try std.testing.expect(judge("GET", "/owner/frames") == .refuse);
    try std.testing.expect(judge("GET", "/owner/wallet_phrase") == .refuse);
}

test "only the page the app loaded is answered" {
    const ours = origin("nanoui://localhost/").?;
    try std.testing.expect(isOurs(ours, "nanoui://localhost/index.html#/wallet"));
    try std.testing.expect(isOurs(origin("http://localhost:1420").?, "http://localhost:1420/?x=1"));
    try std.testing.expect(!isOurs(ours, "https://example.com/"));
    try std.testing.expect(!isOurs(origin("http://localhost:1420").?, "http://localhost:1421/"));
    try std.testing.expect(!isOurs(origin("http://localhost:1420").?, "http://localhost:1420@example.com/"));
    try std.testing.expect(!isOurs(ours, "file:///tmp/x.html"));
    try std.testing.expect(!isOurs(ours, "about:blank"));
    try std.testing.expect(origin("/index.html") == null);
}
