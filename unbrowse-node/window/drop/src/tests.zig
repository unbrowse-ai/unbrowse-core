//! Drop's tests: the timeline against the spec's numbers, the state machine through every state, the §6 rule,
//! and the panel drawn offscreen by ui.Tester (panel_tests.zig). With DROP_SNAP_DIR set, the panel tests write
//! each state's frames there as PNGs.
const std = @import("std");
const spec = @import("spec.zig");
const motion = @import("motion.zig");
const machine = @import("machine.zig");
const views = @import("views.zig");
const mock = @import("mock.zig");

test {
    _ = @import("core_tests.zig");
    _ = @import("panel_tests.zig");
    _ = @import("focus.zig");
    _ = @import("linux.zig");
    _ = @import("node_tests.zig");
}
