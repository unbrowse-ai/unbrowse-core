//! Every number the approved UX spec (../../ux-spec.md, §1, §3, §4) fixes, in one place. Times in ms, sizes in
//! points. Change a number here and the panel, the tests and the trace checker all follow it.

// ---- §1 shape ----
pub const width: f32 = 640;
/// The notch shape the panel grows from and shrinks back to (§3).
pub const notch_w: f32 = 200;
pub const notch_h: f32 = 32;
pub const input_h: f32 = 56;
pub const max_h: f32 = 560;
/// The panel is at most this share of the screen's height (§1).
pub const max_screen_share: f32 = 0.62;
pub const radius: f32 = 18;
/// The notch blend: #000 at the top fading to ink over this height.
pub const blend_h: f32 = 28;
/// Without a notch: the 2 pt ink lip along the screen's edge.
pub const lip_h: f32 = 2;
pub const footer_h: f32 = 22;
pub const thread_h: f32 = 2;
pub const max_rows: usize = 6;

pub const ink: u24 = 0x14183b;
pub const black: u24 = 0x000000;
pub const cream: u24 = 0xfbf8f0;
pub const run_blue: u24 = 0x7fa4ff;
pub const success: u24 = 0x2c8a62;
pub const warn: u24 = 0x8a5a0a;
pub const danger: u24 = 0xd9412f;
/// Hairlines: cream at this alpha.
pub const hair_alpha: f32 = 0.08;
/// List selection: a cream fill at this alpha, no outline (§5).
pub const select_alpha: f32 = 0.06;

pub const body_size: f32 = 13.5;
pub const mono_size: f32 = 11.5;
pub const input_size: f32 = 17;

// ---- §3 drop-in (S0 → S2), 260 ms ----
pub const drop_total: f64 = 260;
/// 0–200: width 200 → 640 and height together, the ink fading in from the bottom.
pub const drop_grow: f64 = 200;
/// 120: the caret appears, with the keys typed since 0.
pub const drop_caret: f64 = 120;
/// 160–260: the idle rows rise in.
pub const rows_from: f64 = 160;
pub const rows_to: f64 = 260;
/// Each row: this far up and faded, 100 ms, 30 ms apart; §3 asks for the rows to be in place by 260 ms, which
/// six rows at 30 ms apart and 100 ms each can't do (they'd end at 410), so `motion.rowWindow` keeps 160–260 and
/// shortens the stagger and the duration together. See NOTES.md.
pub const row_rise: f32 = 8;
pub const row_ms: f64 = 100;
pub const row_stagger: f64 = 30;

// ---- §3 dismiss (any → S0), 180 ms ----
pub const dismiss_total: f64 = 180;
pub const dismiss_fade: f64 = 80;
pub const dismiss_shrink_from: f64 = 40;

// ---- §3, §4 inside the panel ----
/// A height change (list grows, result arrives): bottom edge moves, top pinned (`look.quick`).
pub const height_ms: f64 = 160;
pub const crossfade_ms: f64 = 120;
/// S3 → S4: the network search starts this long after the last key.
pub const search_pause: f64 = 250;
/// S8: elapsed seconds appear in the footer after this.
pub const elapsed_after: f64 = 3000;
pub const outcome_hold: f64 = 600;
pub const outcome_fade: f64 = 300;
/// Re-open within this long restores the last state (§10 Q7).
pub const restore_ms: f64 = 30_000;
/// Reduced motion: sizes jump, content only fades, this long.
pub const reduced_fade: f64 = 100;
/// The hand-off to the window: Drop dismisses with it (§4).
pub const handoff_ms: f64 = 300;

// ---- not fixed by the spec: the prototype's choices (NOTES.md) ----
/// The thread's travelling segment: its length and how long one sweep across takes.
pub const thread_seg: f32 = 160;
pub const thread_sweep: f64 = 1100;

// ---- §4 tolerances, which step 6 checks the running panel against ----
pub const Tol = struct { lo: f64, hi: f64 };
pub const tol_drop = Tol{ .lo = 200, .hi = 350 };
pub const tol_dismiss = Tol{ .lo = 140, .hi = 260 };
pub const tol_pause = Tol{ .lo = 200, .hi = 350 };
pub const tol_height = Tol{ .lo = 120, .hi = 220 };
pub const tol_result_settle: f64 = 350;
pub const tol_frame: f64 = 50;
pub const tol_network: f64 = 2500;
