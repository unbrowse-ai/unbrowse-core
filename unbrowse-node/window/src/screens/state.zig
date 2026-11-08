//! What each screen keeps of its own between frames, held by App one per screen (`a.money`, `a.settings`, …). Here
//! rather than in each screen's file so App can hold them without importing the screens that draw it.
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const Text = @import("../text.zig").Text;

/// What the Money screen keeps between frames.
pub const Money = struct {
    /// The Advanced fold: closed until the owner opens it.
    advanced: bool = false,
    /// "Already have USDC?" opened (here or on the overview): the node's address to send it to.
    own: bool = false,
    /// The balance last read, and a rise in it ("Funds arrived"): how much and when, shown for a minute.
    seen: f64 = -1,
    arrived: f64 = 0,
    arrived_at: f64 = 0,
};

/// What the Settings screen keeps between frames: its folds, and the fields the owner types in, each seeded from the
/// node's settings (`App.seed`) with the value it last showed.
pub const Settings = struct {
    /// The Security fold and the Advanced fold: closed until the owner opens them.
    security_open: bool = false,
    advanced: bool = false,
    exclude: ui.TextBuffer = .{},
    port_field: ui.TextBuffer = .{},
    port_seen: Text = .{},
    /// The per-fetch maximum.
    max_fetch_field: ui.TextBuffer = .{},
    max_fetch_seen: Text = .{},
    /// The earn-from-use stake budget.
    auto_stake_field: ui.TextBuffer = .{},
    auto_stake_seen: Text = .{},
};

/// What the first-run screen keeps between frames: which document it shows, whether it has asked the node for them,
/// and the owner's choice on the network, none until they make one.
pub const FirstRun = struct {
    tab: usize = 0,
    asked: bool = false,
    keep_off: ?bool = null,
};

/// What the Activity screen keeps between frames: which of its views is open.
pub const Activity = struct { tab: usize = 0 };

/// The add-login dialog's site field, by slot in `App.fields` (vault.zig's AddLogin), which App fills when it offers to
/// keep a login.
pub const add_login_site = 0;
