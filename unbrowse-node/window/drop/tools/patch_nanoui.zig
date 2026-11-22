//! Build step: copies nanoui's `src` and patches it so a see-through background clears see-through.
//!
//!   patch_nanoui <nanoui src dir> <out dir>
//!
//! Drop's window is a fixed see-through rectangle at the top of the screen with the panel's shape drawn inside it.
//! nanoui 0.6.4 always clears opaque. Opaque themes (the node window, every other app) draw as before: alpha is 1.
//! Only Drop builds against the patched copy; the window keeps nanoui as fetched. A nanoui update that moves either
//! line fails the build here, naming the file, instead of quietly drawing Drop opaque.
const std = @import("std");

const Patch = struct { file: []const u8, old: []const u8, new: []const u8 };

const patches = [_]Patch{
    .{
        .file = "ui/opengl.zig",
        .old = "g.glClearColor(clear.r, clear.g, clear.b, 1);",
        .new = "g.glClearColor(clear.r * clear.a, clear.g * clear.a, clear.b * clear.a, clear.a);",
    },
    .{
        .file = "ui/raster.zig",
        .old = "const px: [4]u8 = .{ unit(clear.b), unit(clear.g), unit(clear.r), 255 };",
        .new = "const px: [4]u8 = .{ unit(clear.b * clear.a), unit(clear.g * clear.a), unit(clear.r * clear.a), unit(clear.a) };",
    },
};

pub fn main(init: std.process.Init) !void {
    const io = init.io;
    const gpa = init.arena.allocator();
    const args = try init.minimal.args.toSlice(gpa);
    if (args.len != 3) return error.Usage;
    const cwd = std.Io.Dir.cwd();
    var src = try cwd.openDir(io, args[1], .{ .iterate = true });
    defer src.close(io);
    try cwd.createDirPath(io, args[2]);
    var out = try cwd.openDir(io, args[2], .{});
    defer out.close(io);

    var applied: [patches.len]bool = @splat(false);
    var walker = try src.walk(gpa);
    defer walker.deinit();
    while (try walker.next(io)) |entry| {
        switch (entry.kind) {
            .directory => try out.createDirPath(io, entry.path),
            .file => {
                var data = try src.readFileAlloc(io, entry.path, gpa, .limited(16 << 20));
                for (patches, 0..) |p, i| {
                    if (!std.mem.eql(u8, entry.path, p.file)) continue;
                    if (std.mem.count(u8, data, p.old) != 1) {
                        std.log.err("patch_nanoui: {s} no longer has `{s}` once: update drop/tools/patch_nanoui.zig", .{ p.file, p.old });
                        return error.PatchMissed;
                    }
                    data = try std.mem.replaceOwned(u8, gpa, data, p.old, p.new);
                    applied[i] = true;
                }
                try out.writeFile(io, .{ .sub_path = entry.path, .data = data });
            },
            else => {},
        }
    }
    for (patches, applied) |p, ok| if (!ok) {
        std.log.err("patch_nanoui: {s} not found in nanoui's src", .{p.file});
        return error.PatchMissed;
    };
}
