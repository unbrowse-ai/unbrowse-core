//! Drive the hidden window over its private stdio pipes so each QA step uses the same view and node state.
const std = @import("std");
const nanoui = @import("nanoui");

pub fn run(io: std.Io, gpa: std.mem.Allocator, window: *nanoui.Window) !void {
    const surface = window.nativeView() orelse return error.NoNativeWindow;
    var tester: nanoui.ui.Tester = undefined;
    try tester.init(gpa, surface.view, .{
        .width = surface.width,
        .height = surface.height,
        .scale = surface.scale,
        .theme = surface.theme,
    });
    defer tester.deinit();
    tester.settle(2);

    var input_buffer: [8192]u8 = undefined;
    var input = std.Io.File.stdin().reader(io, &input_buffer);
    var output_buffer: [256]u8 = undefined;
    var output = std.Io.File.stdout().writer(io, &output_buffer);
    while (try input.interface.takeDelimiter('\n')) |line| {
        if (draw(&tester, line)) |_| {
            try output.interface.writeAll("ok\n");
        } else |err| {
            try output.interface.print("error: {s}\n", .{@errorName(err)});
        }
        try output.interface.flush();
    }
}

fn draw(tester: *nanoui.ui.Tester, line: []const u8) !void {
    const split = std.mem.indexOfScalar(u8, line, '\t') orelse return error.InvalidRequest;
    try tester.runScript(line[split + 1 ..]);
    try tester.screenshot(line[0..split]);
}
