//! The look: Quartz's light palette (app.css and tokens.css: the film's ink
//! #1F2550 on paper, a cool canvas behind) as a nanoui theme, its dark twin,
//! and the few parts every screen is made of: page headers, panels, rows,
//! status words, wells and tables.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const kit = nanoui.kit;
const Color = ui.Color;

/// Colors the theme has no field for.
pub const Extra = struct {
    canvas: Color,
    well: Color,
    frame: Color,
    hair: Color,
    text2: Color,
    text3: Color,
    run: Color,
    warn: Color,
    fail_text: Color,
    selected: Color,
    /// A panel's outer frame, the grey its header sits on: lighter than the well (Quartz's --surface-frame).
    panel: Color,
};

const ink = Color.hex(0x1f2550);
const cream = Color.hex(0xfbf8f0);

pub const light: ui.Theme = .{
    .dark = false,
    .background = .hex(0xf4f6fb),
    .surface = .white,
    .surface_hover = ink.alpha(0.05),
    .text = ink,
    .muted = ink.alpha(0.66),
    .border = ink.alpha(0.16),
    .accent = ink,
    .accent_hover = .hex(0x323a6e),
    .accent_text = .white,
    .track = .hex(0xd5d8e4),
    .knob = .white,
    .danger = .hex(0xd9412f),
    .success = .hex(0x2c8a62),
    .shadow = ink.alpha(0.12),
};

pub const dark: ui.Theme = .{
    .dark = true,
    .background = .hex(0x14183b),
    .surface = .hex(0x1f2550),
    .surface_hover = cream.alpha(0.08),
    .text = cream,
    .muted = cream.alpha(0.66),
    .border = cream.alpha(0.18),
    .accent = cream,
    .accent_hover = .hex(0xe6e2d6),
    .accent_text = ink,
    .track = .hex(0x3a4176),
    .knob = cream,
    .danger = .hex(0xec5a48),
    .success = .hex(0x4cc08e),
    .shadow = Color.black.alpha(0.45),
};

const extra_light: Extra = .{
    .canvas = .hex(0xf4f6fb),
    .well = .hex(0xeef1f8),
    .frame = ink.alpha(0.14),
    .hair = ink.alpha(0.08),
    .text2 = ink.alpha(0.80),
    .text3 = ink.alpha(0.66),
    .run = .hex(0x2f55d8),
    .warn = .hex(0x8a5a0a),
    .fail_text = .hex(0xb3302a),
    .selected = ink.alpha(0.09),
    .panel = .hex(0xf5f7fb),
};

const extra_dark: Extra = .{
    .canvas = .hex(0x14183b),
    .well = .hex(0x272e63),
    .frame = cream.alpha(0.20),
    .hair = cream.alpha(0.10),
    .text2 = cream.alpha(0.80),
    .text3 = cream.alpha(0.66),
    .run = .hex(0x7fa4ff),
    .warn = .hex(0xe8b45a),
    .fail_text = .hex(0xf08a7c),
    .selected = cream.alpha(0.12),
    .panel = .hex(0x232a5a),
};

/// The palette for the system's appearance: the window's theme follows it,
/// and the view swaps in Quartz's colors at the top of every frame.
pub fn apply(c: *ui.Context) void {
    c.theme = if (c.theme.dark) dark else light;
}

pub fn x(c: *ui.Context) Extra {
    return if (c.theme.dark) extra_dark else extra_light;
}

// ---- type ----

pub fn title(c: *ui.Context, s: []const u8) void {
    ui.text(c, s, .{ .size = 24, .weight = .semibold });
}

pub fn body(c: *ui.Context, s: []const u8) void {
    ui.text(c, s, .{ .size = 13.5, .color = x(c).text2, .wrap = true, .leading = 1.25 });
}

pub fn small(c: *ui.Context, s: []const u8) void {
    ui.text(c, s, .{ .size = 12, .color = x(c).text3, .wrap = true });
}

pub fn label(c: *ui.Context, s: []const u8) void {
    ui.text(c, s, .{ .size = 13, .weight = .medium });
}

pub fn mono(c: *ui.Context, s: []const u8, color: ?Color) void {
    ui.text(c, s, .{ .size = 12, .mono = true, .color = color orelse x(c).text3 });
}

pub fn failText(c: *ui.Context, s: []const u8) void {
    ui.text(c, s, .{ .size = 13, .color = x(c).fail_text, .wrap = true });
}

// ---- page ----

/// A page header: the title, its description, and room on the right for
/// actions (draw them, then `end`).
pub const Header = struct {
    row: ui.Div,
    pub fn end(h: Header) void {
        h.row.end();
    }
};

pub fn header(c: *ui.Context, t: []const u8, description: []const u8) Header {
    const r = ui.div(c).row().wFull().gap(16).itemsStart();
    {
        const words = ui.div(c).column().grow().gap(6).maxW(720);
        defer words.end();
        title(c, t);
        body(c, description);
    }
    ui.spacer(c);
    return .{ .row = r };
}

/// Ends `d` and whatever is still open inside it, so a builder closes what it opened whichever of its steps ran.
fn endThrough(d: ui.Div) void {
    const stack = &d.c.stack;
    while (stack.items.len > 1 and stack.items[stack.items.len - 1] != d.index) d.c.end();
    d.end();
}

/// A panel, as Quartz's: a grey frame with its header on the grey and the
/// content in one white group 4px inside it. Draw the body, then `end`.
pub const Panel = struct {
    box: ui.Div,
    /// Ends the body `panelBody` opened (or the header, if none was), then the frame.
    pub fn end(p: Panel) void {
        endThrough(p.box);
    }
};

/// Opens a panel and its header row (title, meta, then whatever the caller
/// puts on the right); `panelBody` closes the header and opens the body,
/// then `end`.
pub fn panel(c: *ui.Context, t: []const u8, meta: []const u8) Panel {
    const box = frame(c);
    head(c, t, meta);
    return .{ .box = box };
}

/// Ends a panel's header row and opens its white body: what follows is in it.
pub fn panelBody(c: *ui.Context) void {
    c.end();
    _ = inset(c);
}

/// A panel that fills the height its column gives it, its body growing with it: one beside taller panels.
pub fn panelFill(c: *ui.Context, t: []const u8, meta: []const u8) Panel {
    const box = frame(c).grow();
    head(c, t, meta);
    return .{ .box = box };
}

/// `panelBody` for a `panelFill`.
pub fn panelBodyFill(c: *ui.Context) void {
    c.end();
    _ = inset(c).grow();
}

/// The grey frame of a panel or a table; 4px of it shows around the white body.
fn frame(c: *ui.Context) ui.Div {
    return ui.div(c).column().wFull().bg(x(c).panel).border(x(c).frame).rounded(12).px(4).pb(4).clip();
}

/// A frame's 40px header on the grey, with no rule under it: the title, then its meta, quieter. Left open for an
/// action on the right.
fn head(c: *ui.Context, t: []const u8, meta: []const u8) void {
    _ = ui.div(c).row().wFull().px(8).h(40).gap(8).itemsCenter();
    ui.text(c, t, .{ .size = 13.5, .weight = .medium });
    if (meta.len > 0) ui.text(c, meta, .{ .size = 13, .color = x(c).text3 });
    ui.spacer(c);
}

/// The white group inside a frame, its corner the frame's less the gap.
fn inset(c: *ui.Context) ui.Div {
    return ui.div(c).column().wFull().bg(c.theme.surface).border(x(c).hair).rounded(8).clip();
}

/// A padded column inside a panel's body.
pub fn pad(c: *ui.Context) ui.Div {
    return ui.div(c).column().wFull().p(16).gap(12);
}

/// One item of a list in a panel: words on the left, the rest on the right.
pub const Item = struct {
    row: ui.Div,
    words: ui.Div,
    /// Ends the words: what follows sits on the right.
    pub fn right(it: Item) void {
        it.words.end();
    }
    /// Ends the item, its words too if `right` never did.
    pub fn end(it: Item) void {
        endThrough(it.row);
    }
};

pub fn item(c: *ui.Context, key: []const u8, t: []const u8, description: []const u8) Item {
    ui.key(c, key);
    const r = ui.div(c).row().wFull().px(16).py(10).gap(12).itemsCenter();
    const w = ui.div(c).column().grow().gap(2);
    ui.text(c, t, .{ .size = 13.5, .weight = .medium, .wrap = true });
    if (description.len > 0) ui.text(c, description, .{ .size = 12.5, .color = x(c).text2, .wrap = true });
    return .{ .row = r, .words = w };
}

pub fn rule(c: *ui.Context) void {
    const d = ui.div(c).wFull().h(1).bg(x(c).hair);
    d.end();
}

pub fn empty(c: *ui.Context, s: []const u8) void {
    const d = ui.div(c).wFull().p(16);
    defer d.end();
    body(c, s);
}

/// An empty list's line, or why it couldn't be read: a list that failed to load never looks like an empty one.
pub fn emptyOr(c: *ui.Context, failed: ?[]const u8, s: []const u8) void {
    const e = failed orelse return empty(c, s);
    const d = ui.div(c).wFull().p(16);
    defer d.end();
    failText(c, e);
}

/// A grey well for code and setup strings.
pub fn well(c: *ui.Context, s: []const u8) void {
    const d = ui.div(c).wFull().p(12).rounded(8).bg(x(c).well);
    defer d.end();
    ui.text(c, s, .{ .size = 12, .mono = true, .wrap = true, .leading = 1.3 });
}

// ---- status ----

pub const Status = @import("types.zig").Status;

/// A status word with its dot, as Quartz's Status.
pub fn status(c: *ui.Context, s: Status, word: []const u8) void {
    const col = switch (s) {
        .ok => c.theme.success,
        .fail => c.theme.danger,
        .idle => x(c).text3,
        .running => x(c).run,
        .warn => Color.hex(0xd99a1e),
    };
    const r = ui.div(c).row().minW(0).gap(6).itemsCenter();
    defer r.end();
    const dot = ui.div(c).w(7).h(7).roundedFull().bg(col);
    dot.end();
    ui.text(c, word, .{ .size = 12.5, .weight = .medium, .color = if (s == .fail) x(c).fail_text else x(c).text2, .wrap = true });
}

/// A small chip: a count or a word.
pub fn chip(c: *ui.Context, s: []const u8, warn: bool) void {
    const d = ui.div(c).px(8).py(2).rounded(6).bg(if (warn) Color.hex(0xd99a1e).alpha(0.18) else x(c).selected);
    defer d.end();
    ui.text(c, s, .{ .size = 11.5, .weight = .medium, .color = if (warn) x(c).warn else c.theme.text });
}

/// A switch, on in ink as Quartz's (the theme's success green is for status).
pub fn toggle(c: *ui.Context, v: *bool) bool {
    const saved = c.theme;
    defer c.theme = saved;
    c.theme.success = c.theme.accent;
    if (c.theme.dark) c.theme.knob = c.theme.accent_text;
    return ui.toggle(c, "", v);
}

// ---- buttons ----

/// What every button takes. With no size, each kind has its own: small, a ghost extra small.
pub const Button = struct { disabled: bool = false, loading: bool = false, size: ?kit.Size = null };

fn press(c: *ui.Context, s: []const u8, variant: kit.Variant, default: kit.Size, opts: Button) bool {
    return kit.button(c, s, .{ .variant = variant, .size = opts.size orelse default, .disabled = opts.disabled, .loading = opts.loading }).clicked;
}

pub fn primary(c: *ui.Context, s: []const u8, opts: Button) bool {
    return press(c, s, .primary, .sm, opts);
}

pub fn secondary(c: *ui.Context, s: []const u8, opts: Button) bool {
    return press(c, s, .default, .sm, opts);
}

pub fn ghost(c: *ui.Context, s: []const u8, opts: Button) bool {
    return press(c, s, .ghost, .xs, opts);
}

pub fn danger(c: *ui.Context, s: []const u8, opts: Button) bool {
    return press(c, s, .danger, .sm, opts);
}

// ---- tables ----

/// A column of a table: its width (0 grows) and whether it's right-aligned.
pub const Col = struct { name: []const u8, w: f32 = 0, end: bool = false };

/// A table: its frame, the title on the grey, and the rows in the white body
/// under their column names; `end` closes both.
pub const Table = struct {
    box: ui.Div,
    pub fn end(t: Table) void {
        t.box.c.end();
        t.box.end();
    }
};

/// A table's frame and header row; rows go in with `cell`.
pub fn tableHead(c: *ui.Context, t: []const u8, n: []const u8, cols: []const Col) Table {
    return tableHeadAction(c, t, n, cols, "", null);
}

/// A table with a button in its header; `clicked` says whether it was.
pub fn tableHeadAction(c: *ui.Context, t: []const u8, n: []const u8, cols: []const Col, action: []const u8, clicked: ?*bool) Table {
    const box = frame(c);
    head(c, t, n);
    if (action.len > 0) {
        const hit = secondary(c, action, .{ .size = .xs });
        if (clicked) |p| p.* = hit;
    }
    c.end();
    _ = inset(c);
    const r = ui.div(c).row().wFull().px(12).py(8).gap(12);
    defer r.end();
    for (cols) |col| {
        const cell = cellBox(c, col);
        defer cell.end();
        ui.text(c, col.name, .{ .size = 12, .weight = .medium, .color = x(c).text3 });
    }
    return .{ .box = box };
}

/// A table cell's box for `col`.
pub fn cellBox(c: *ui.Context, col: Col) ui.Div {
    var d = ui.div(c).column().gap(2);
    d = if (col.w == 0) d.grow().minW(0).clip() else d.w(col.w);
    if (col.end) d = d.itemsEnd();
    return d;
}

/// A table's row, keyed; then its cells with `cellBox`.
pub fn tableRow(c: *ui.Context, key: []const u8, failing: bool) ui.Div {
    ui.key(c, key);
    rule(c);
    var r = ui.div(c).row().wFull().px(12).py(10).gap(12).itemsStart();
    if (failing) r = r.bg(c.theme.danger.alpha(0.05));
    return r;
}

/// A right-aligned figure in a table cell.
pub fn figure(c: *ui.Context, s: []const u8, muted: bool) void {
    ui.text(c, s, .{ .size = 13, .mono = !muted, .color = if (muted) x(c).text3 else c.theme.text });
}

// ---- stats ----

pub fn stat(c: *ui.Context, lbl: []const u8, value: []const u8, unit: []const u8, description: []const u8, big: bool) void {
    const d = ui.div(c).column().gap(4).grow().minW(0);
    defer d.end();
    if (lbl.len > 0) ui.text(c, lbl, .{ .size = 12.5, .weight = .medium, .color = x(c).text2 });
    {
        const r = ui.div(c).row().gap(6).itemsEnd();
        defer r.end();
        ui.text(c, value, .{ .size = if (big) 36 else 22, .weight = .medium, .color = c.theme.text });
        if (unit.len > 0) ui.text(c, unit, .{ .size = 13, .weight = .medium, .color = x(c).text3 });
    }
    if (description.len > 0) small(c, description);
}

/// A bar chart of `values` with `labels` under them, drawn as boxes in the run blue mark (Quartz's hue-3).
/// The last two weeks of `days` ([day, USDC] pairs, as the node's `earned.by_day` has them) as bars, each under its day.
pub fn dayBars(c: *ui.Context, days: []const [2]f64) void {
    const fa = c.alloc();
    const n = @min(days.len, 14);
    const vals = fa.alloc(f64, n) catch return;
    const labels = fa.alloc([]const u8, n) catch return;
    for (days[days.len - n ..], 0..) |d, i| {
        vals[i] = d[1];
        labels[i] = @import("fmt.zig").day(fa, d[0] * 86400);
    }
    bars(c, vals, labels, 110);
}

pub fn bars(c: *ui.Context, values: []const f64, labels: []const []const u8, height: f32) void {
    var top: f64 = 0;
    for (values) |v| top = @max(top, v);
    if (top <= 0) top = 1;
    const r = ui.div(c).row().wFull().h(height + 18).gap(6).itemsEnd();
    defer r.end();
    for (values, 0..) |v, i| {
        ui.key(c, c.print("bar-{d}", .{i}));
        const col = ui.div(c).column().grow().gap(4).itemsCenter();
        defer col.end();
        const h: f32 = @floatCast(@max(2, v / top * height));
        const b = ui.div(c).wFull().h(h).rounded(3).bg(Color.hex(0x7ea4ff));
        b.end();
        ui.text(c, labels[i], .{ .size = 10, .color = x(c).text3 });
    }
}

test {
    std.testing.refAllDecls(@This());
}

/// A labelled field as wide as the dialog: its label, then the control
/// (draw it, then `end`), then a hint.
/// Lines of plain explanation, one a bullet.
pub fn bullets(c: *ui.Context, lines: []const []const u8) void {
    const col = ui.div(c).column().wFull().gap(4);
    defer col.end();
    for (lines) |l| small(c, c.print("•  {s}", .{l}));
}

/// A copy button labelled `name` for `value`, when there is one: it goes to the clipboard and a toast says so.
pub fn copyButton(c: *ui.Context, toaster: *kit.Toaster, name: []const u8, value: []const u8, said: []const u8) void {
    if (value.len > 0 and ghost(c, name, .{})) {
        c.clipboard.write(c.clipboard.ctx, value);
        toaster.push(.{ .status = .success, .title = said, .duration = 2 });
    }
}

/// A row of a key and its value, the value in mono.
pub fn kvRow(c: *ui.Context, k: []const u8, v: []const u8) void {
    const r = ui.div(c).row().wFull().gap(12);
    defer r.end();
    ui.text(c, k, .{ .size = 13, .color = x(c).text2 });
    ui.spacer(c);
    ui.text(c, v, .{ .size = 13, .mono = true });
}

/// The 44px header of a white sheet (the Live screen's cards, the Browser's page): its title, then whatever the caller
/// adds; `end` it.
pub fn sheetHead(c: *ui.Context, t: []const u8) ui.Div {
    const row = ui.div(c).row().wFull().px(16).h(44).gap(10).itemsCenter();
    ui.text(c, t, .{ .size = 14, .weight = .semibold });
    return row;
}

/// A dialog's row of buttons, at its foot and to the right.
pub fn footer(c: *ui.Context) ui.Div {
    return ui.div(c).row().wFull().gap(8).justifyEnd().pt(4);
}

pub const Field = struct {
    c: *ui.Context,
    box: ui.Div,
    hint: []const u8,
    pub fn end(f: Field) void {
        if (f.hint.len > 0) ui.text(f.c, f.hint, .{ .size = 11.5, .color = x(f.c).text3, .wrap = true });
        f.box.end();
    }
};

pub fn field(c: *ui.Context, lbl: []const u8, opts: struct { hint: []const u8 = "" }) Field {
    const box = ui.div(c).column().wFull().gap(5);
    ui.text(c, lbl, .{ .size = 12.5, .weight = .medium });
    return .{ .c = c, .box = box, .hint = opts.hint };
}
