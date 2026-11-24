//! `unbrowse-drop --demo`: plays every state of the spec on a script, as keys and the hotkey would, in the real
//! window, so a recording (and `--trace`) shows S0–S15 with their timings. About 80 seconds; quits at the end.
const std = @import("std");
const machine = @import("machine.zig");
const linux = @import("linux.zig");
const Host = @import("main.zig").Host;

const Action = union(enum) {
    ev: machine.Event,
    /// Typed one character every 70 ms.
    typed: []const u8,
    /// The next open starts fresh at S2 (as after 30 s), without waiting 30 s.
    fresh,
    say: []const u8,
    quit,
};

const Step = struct { wait: u32, a: Action };

fn ev(wait: u32, e: machine.Event) Step {
    return .{ .wait = wait, .a = .{ .ev = e } };
}
fn ty(wait: u32, s: []const u8) Step {
    return .{ .wait = wait, .a = .{ .typed = s } };
}
fn say(s: []const u8) Step {
    return .{ .wait = 0, .a = .{ .say = s } };
}

const script = [_]Step{
    say("S0 → S1 → S2: the hotkey drops the panel from the top"),
    ev(800, .hotkey),
    say("S3 → S4 → S3: typing filters, the network search joins after 250 ms"),
    ty(1200, "flight"),
    say("S7 → S6: a route that needs an input"),
    ev(2000, .enter),
    ty(900, "HND"),
    say("S8 → S9: run, the thread travels, the figure arrives"),
    ev(700, .enter),
    say("S11 → S0: Esc dismisses in 180 ms"),
    ev(2600, .escape),
    say("restore: re-open within 30 s shows the last state"),
    ev(900, .hotkey),
    ev(1600, .escape),
    .{ .wait = 600, .a = .fresh },
    say("S5: nothing matches"),
    ev(300, .hotkey),
    ty(700, "zzqx"),
    ev(2200, .escape),
    say("S6, write route: warning, ↵ doesn't run it, ⌘↵ does"),
    ty(500, "comment"),
    ev(900, .enter),
    ty(800, "281"),
    ev(400, .tab),
    ty(300, "Ship it"),
    ev(900, .enter),
    ev(1500, .cmd_enter),
    ev(2600, .escape),
    .{ .wait = 600, .a = .fresh },
    say("S8 elapsed after 3 s → S12 still working at 6 s → S9 at 14 s"),
    ev(300, .hotkey),
    ty(700, "orders"),
    ev(900, .enter),
    ev(16_000, .escape),
    .{ .wait = 600, .a = .fresh },
    say("S10: the route answered empty"),
    ev(300, .hotkey),
    ty(700, "rain"),
    ev(900, .enter),
    ev(2400, .escape),
    .{ .wait = 600, .a = .fresh },
    say("S13: needs the owner; Esc steps back"),
    ev(300, .hotkey),
    ty(700, "balance"),
    ev(900, .enter),
    ev(2400, .escape),
    ev(800, .escape),
    say("S14: a paid network route, ⌘↵ pays and runs"),
    ty(600, "by month"),
    ev(2200, .enter),
    ev(1800, .cmd_enter),
    ev(3200, .escape),
    .{ .wait = 600, .a = .fresh },
    say("S15: didn't answer → details → Try again → S9"),
    ev(300, .hotkey),
    ty(700, "parcel"),
    ev(900, .enter),
    ev(1800, .details),
    ev(1800, .enter),
    ev(2400, .escape),
    .{ .wait = 600, .a = .fresh },
    say("S15 409: several sites → pick one → goal mode learns and shows Used … Keep"),
    ev(300, .hotkey),
    ty(700, "news today"),
    ev(900, .goal_now),
    ev(1500, .down),
    ev(700, .enter),
    ev(4200, .escape),
    .{ .wait = 600, .a = .fresh },
    say("focus lost while running: dismissed, the call goes on, re-open shows S12, then the result"),
    ev(300, .hotkey),
    ty(700, "meetups"),
    ev(900, .enter),
    ev(300, .focus_lost),
    ev(700, .hotkey),
    ev(2500, .escape),
    say("done"),
    .{ .wait = 800, .a = .quit },
};

pub const Player = struct {
    host: *Host,
    i: usize = 0,
    ch: usize = 0,

    pub fn init(host: *Host) Player {
        return .{ .host = host };
    }

    pub fn start(p: *Player) void {
        p.next(script[0].wait);
    }

    fn next(p: *Player, wait: u32) void {
        _ = linux.timeout(@max(1, wait), onStep, p);
    }

    fn onStep(ctx: ?*anyopaque) callconv(.c) c_int {
        const p: *Player = @ptrCast(@alignCast(ctx));
        p.step();
        return 0;
    }

    fn step(p: *Player) void {
        const h = p.host;
        while (p.i < script.len) {
            const s = script[p.i];
            switch (s.a) {
                .ev => |e| h.send(e),
                .typed => |t| {
                    if (p.ch < t.len) {
                        h.send(.{ .chars = t[p.ch .. p.ch + 1] });
                        p.ch += 1;
                        if (p.ch < t.len) return p.next(70);
                    }
                    p.ch = 0;
                },
                .fresh => h.d.last_hidden_at = null,
                .say => |m| {
                    std.debug.print("drop demo {d:.0} ms: {s}\n", .{ h.now(), m });
                    h.mark("say", m);
                },
                .quit => std.process.exit(0),
            }
            p.i += 1;
            if (p.i < script.len) {
                const w = script[p.i].wait;
                if (w > 0) return p.next(w);
            }
        }
    }
};
