//! §6 of the spec: a route's result → the view that shows it. Deterministic, no model call: the same route
//! always looks the same. Pure: takes the result's `data` (JSON) and its typed fields, returns the view and the
//! records; `format` renders one value by its kind. The panel draws what this picks.
const std = @import("std");
const json = std.json;

pub const Kind = enum {
    text,
    long_text,
    number,
    boolean,
    money,
    link,
    date,
    address,
    list,
    object,
    empty,

    /// The node's names for kinds (`AnswerField.Kind`).
    pub fn parse(s: []const u8) Kind {
        const names = .{ .{ "text", .text }, .{ "long text", .long_text }, .{ "number", .number }, .{ "true/false", .boolean }, .{ "money", .money }, .{ "link", .link }, .{ "date", .date }, .{ "address", .address }, .{ "list", .list }, .{ "object", .object }, .{ "empty", .empty } };
        inline for (names) |n| if (std.mem.eql(u8, s, n[0])) return n[1];
        return .text;
    }
};

/// One typed field of a result, `AnswerField {path, kind, example}`.
pub const Field = struct { path: []const u8, kind: Kind, example: []const u8 = "" };

pub const View = enum {
    link_list,
    table,
    timeline,
    places,
    cards,
    figure,
    reading,
    answer,
    fact_sheet,
    /// No view fits the result (a bare number, a list of words, records with nothing to show): its values as plain
    /// text lines, labels from their paths.
    plain,
    empty,

    pub fn name(v: View) []const u8 {
        return switch (v) {
            .link_list => "Link list",
            .table => "Table",
            .timeline => "Timeline",
            .places => "Places",
            .cards => "Cards",
            .figure => "Figure",
            .reading => "Reading",
            .answer => "Answer",
            .fact_sheet => "Fact sheet",
            .plain => "Text",
            .empty => "Empty",
        };
    }
};

pub const Shape = enum { list, single, text, plain, empty };

/// Up to this many fields a view looks at.
pub const max_fields = 16;

pub const Picked = struct {
    view: View,
    shape: Shape,
    /// The records (list results) or the one object (single results).
    records: []const json.Value = &.{},
    single: ?json.ObjectMap = null,
    text: []const u8 = "",
    /// The fields of a record (or of the single object), their paths made relative to it ("title", "price").
    fields: [max_fields]Field = undefined,
    n_fields: usize = 0,
    /// Where the records are, as in the field paths: "items[]" (or "[]" when `data` is the list).
    records_path: []const u8 = "",
    /// The whole of `data`, for the plain view (`plainText`).
    data: json.Value = .null,

    pub fn fieldList(p: *const Picked) []const Field {
        return p.fields[0..p.n_fields];
    }
};

fn isRecordList(v: json.Value) bool {
    if (v != .array or v.array.items.len == 0) return false;
    for (v.array.items) |it| if (it != .object) return false;
    return true;
}

const Found = struct { list: []const json.Value, path_buf: [128]u8 = undefined, path_len: usize = 0 };

/// The longest array of objects anywhere in `v`, and its path ("items" for data.items).
fn longest(v: json.Value, prefix: []const u8, best: *Found) void {
    switch (v) {
        .array => |a| {
            if (isRecordList(v) and a.items.len > best.list.len) {
                best.list = a.items;
                const n = @min(prefix.len, best.path_buf.len);
                @memcpy(best.path_buf[0..n], prefix[0..n]);
                best.path_len = n;
            }
        },
        .object => |o| {
            var it = o.iterator();
            while (it.next()) |e| {
                var buf: [128]u8 = undefined;
                const p = if (prefix.len == 0)
                    std.fmt.bufPrint(&buf, "{s}", .{e.key_ptr.*}) catch continue
                else
                    std.fmt.bufPrint(&buf, "{s}.{s}", .{ prefix, e.key_ptr.* }) catch continue;
                longest(e.value_ptr.*, p, best);
            }
        },
        else => {},
    }
}

fn count(fields: []const Field, kinds: []const Kind) usize {
    var n: usize = 0;
    for (fields) |f| for (kinds) |k| {
        if (f.kind == k) n += 1;
    };
    return n;
}

/// Step 1 and 2 of §6: find the records, pick the view.
pub fn pick(data: json.Value, fields: []const Field) Picked {
    var p: Picked = .{ .view = .empty, .shape = .empty };
    var found: Found = .{ .list = &.{} };
    if (isRecordList(data)) {
        found.list = data.array.items;
    } else longest(data, "", &found);

    if (found.list.len > 0) {
        p.shape = .list;
        p.records = found.list;
        // Fields under "<path>[]." are a record's.
        var pre_buf: [140]u8 = undefined;
        const pre = std.fmt.bufPrint(&pre_buf, "{s}[].", .{found.path_buf[0..found.path_len]}) catch "";
        for (fields) |f| {
            if (p.n_fields == max_fields) break;
            if (std.mem.startsWith(u8, f.path, pre)) {
                p.fields[p.n_fields] = .{ .path = f.path[pre.len..], .kind = f.kind, .example = f.example };
                p.n_fields += 1;
            }
        }
        const fl = p.fieldList();
        const n = fl.len;
        if (n == 0) return plain(data);
        p.view = if (count(fl, &.{.link}) >= 1 and count(fl, &.{ .text, .long_text }) >= 1)
            .link_list
        else if (count(fl, &.{ .money, .number }) >= 1 and n <= 6)
            .table
        else if (count(fl, &.{.date}) >= 1 and n <= 4)
            .timeline
        else if (count(fl, &.{.address}) >= 1)
            .places
        else
            .cards;
        return p;
    }
    switch (data) {
        .object => |o| {
            if (o.count() == 0) return p;
            p.shape = .single;
            p.single = o;
            for (fields) |f| {
                if (p.n_fields == max_fields) break;
                if (std.mem.indexOf(u8, f.path, "[]") != null) continue;
                p.fields[p.n_fields] = f;
                p.n_fields += 1;
            }
            const fl = p.fieldList();
            const n = fl.len;
            if (count(fl, &.{ .text, .long_text, .number, .boolean, .money, .link, .date, .address }) == 0) return plain(data);
            p.view = if (count(fl, &.{ .money, .number }) == 1 and n <= 3)
                .figure
            else if (count(fl, &.{.long_text}) >= 1)
                .reading
            else if (n > 0 and count(fl, &.{.boolean}) == n)
                .answer
            else
                .fact_sheet;
        },
        .string => |s| {
            if (s.len == 0) return p;
            p.shape = .text;
            p.text = s;
            p.view = .reading;
        },
        .integer, .float, .number_string, .bool => return plain(data),
        .array => |a| if (a.items.len > 0) return plain(data),
        else => {},
    }
    return p;
}

/// The plain view: a result no other view fits, shown as its values (§6's "no rule" fallback).
fn plain(data: json.Value) Picked {
    return .{ .view = .plain, .shape = .plain, .data = data };
}

/// At most this many lines of plain text.
pub const plain_lines = 40;

/// `data` as plain text, one line per value: "Label: value" for an object's leaves (labels from their paths), a list's
/// words one a line, each record of a list as its values joined by " · ". Never JSON. At most `plain_lines` lines.
pub fn plainText(data: json.Value, now: i64, w: *std.Io.Writer) void {
    var lines: usize = 0;
    plainLine(data, "", now, w, &lines, 0);
}

fn plainLine(v: json.Value, path: []const u8, now: i64, w: *std.Io.Writer, lines: *usize, depth: usize) void {
    if (lines.* >= plain_lines or depth > 6) return;
    var buf: [256]u8 = undefined;
    var lb: [64]u8 = undefined;
    switch (v) {
        .object => |o| {
            var it = o.iterator();
            while (it.next()) |e| {
                var pb: [128]u8 = undefined;
                const p = if (path.len == 0) e.key_ptr.* else std.fmt.bufPrint(&pb, "{s}.{s}", .{ path, e.key_ptr.* }) catch e.key_ptr.*;
                plainLine(e.value_ptr.*, p, now, w, lines, depth + 1);
            }
        },
        .array => |a| for (a.items) |it| {
            if (lines.* >= plain_lines) return;
            if (it == .object) {
                var first = true;
                var oi = it.object.iterator();
                while (oi.next()) |e| {
                    const s = format(e.value_ptr.*, kindOf(e.key_ptr.*, e.value_ptr.*), now, &buf) orelse continue;
                    w.print("{s}{s}", .{ if (first) "" else " · ", s }) catch return;
                    first = false;
                }
                if (!first) {
                    w.writeAll("\n") catch return;
                    lines.* += 1;
                }
            } else plainLine(it, path, now, w, lines, depth + 1);
        },
        else => {
            // Numbers as the node sent them: plain text doesn't know an id from an amount.
            const s = switch (v) {
                .integer => |x| std.fmt.bufPrint(&buf, "{d}", .{x}) catch return,
                .float => |x| std.fmt.bufPrint(&buf, "{d}", .{x}) catch return,
                .number_string => |x| x,
                else => format(v, kindOf(path, v), now, &buf) orelse return,
            };
            if (path.len > 0) w.print("{s}: ", .{label(path, &lb)}) catch return;
            w.print("{s}\n", .{s}) catch return;
            lines.* += 1;
        },
    }
}

/// How many lines `plainText` writes for `data`.
pub fn plainCount(data: json.Value) usize {
    var buf: [8192]u8 = undefined;
    var w: std.Io.Writer = .fixed(&buf);
    plainText(data, 0, &w);
    return std.mem.count(u8, w.buffered(), "\n");
}

// ---- typing a result the node sent without kinds ----

/// A text longer than this is a body (the node's `LONG_TEXT`).
const long_text = 160;
/// The longest a money value is (the node's `SHORT_MONEY`).
const short_money = 24;

fn isMoney(s: []const u8) bool {
    if (s.len == 0 or s.len > short_money) return false;
    var digits = false;
    for (s) |ch| digits = digits or std.ascii.isDigit(ch);
    if (!digits) return false;
    const marks = [_][]const u8{ "$", "€", "£", "¥", "₹", "₩" };
    for (marks) |m| if (std.mem.startsWith(u8, s, m) or std.mem.endsWith(u8, s, m)) return true;
    // "S$12", "US$12", "SGD 12", "12 USD"
    if (std.mem.indexOf(u8, s, "$") != null) return true;
    const t = std.mem.trim(u8, s, " ");
    if (t.len > 4 and isCode(t[0..3]) and t[3] == ' ') return true;
    if (t.len > 4 and isCode(t[t.len - 3 ..]) and t[t.len - 4] == ' ') return true;
    return false;
}

fn isCode(c: []const u8) bool {
    return c.len == 3 and std.ascii.isUpper(c[0]) and std.ascii.isUpper(c[1]) and std.ascii.isUpper(c[2]);
}

/// The kind of one value, as the node names kinds: from the value, and from its field's name only for an address.
pub fn kindOf(path: []const u8, v: json.Value) Kind {
    return switch (v) {
        .null => .empty,
        .bool => .boolean,
        .integer, .float, .number_string => .number,
        .array => |a| if (a.items.len == 0) .empty else .list,
        .object => .object,
        .string => |s| blk: {
            if (std.mem.trim(u8, s, " \t\r\n").len == 0) break :blk .empty;
            if (std.mem.startsWith(u8, s, "http://") or std.mem.startsWith(u8, s, "https://")) break :blk .link;
            if (s.len <= 30 and parseDate(s) != null) break :blk .date;
            if (isMoney(s)) break :blk .money;
            const leaf = if (std.mem.lastIndexOfScalar(u8, path, '.')) |i| path[i + 1 ..] else path;
            if (std.ascii.findIgnoreCase(leaf, "address") != null and s.len <= long_text) break :blk .address;
            if (s.len > long_text) break :blk .long_text;
            break :blk .text;
        },
    };
}

/// Fields for a result the node sent without kinds (the owner's `call_route` answers `fields.returned: ["*"]`): each
/// field of the records (or of the one object), typed from its values. A record's object field gives its own fields
/// one level down ("links.home"). Paths as the node writes them: "items[].title", "[].title" for a bare list.
pub fn typeData(data: json.Value, out: []Field, names: []u8) []Field {
    var n: usize = 0;
    var used: usize = 0;
    var found: Found = .{ .list = &.{} };
    if (isRecordList(data)) {
        found.list = data.array.items;
    } else longest(data, "", &found);
    if (found.list.len > 0) {
        var pre_buf: [140]u8 = undefined;
        const pre = std.fmt.bufPrint(&pre_buf, "{s}[].", .{found.path_buf[0..found.path_len]}) catch return out[0..0];
        for (found.list[0..@min(found.list.len, 5)]) |rec| {
            if (rec != .object) continue;
            addFields(rec.object, pre, "", found.list, out, &n, names, &used, 0);
        }
        return shown(out[0..n]);
    }
    if (data == .object) addFields(data.object, "", "", &.{}, out, &n, names, &used, 0);
    return shown(out[0..n]);
}

/// The fields with something to show: one every record left empty is hidden (§6 step 3), so it counts for no view.
fn shown(fields: []Field) []Field {
    var n: usize = 0;
    for (fields) |f| if (f.kind != .empty) {
        fields[n] = f;
        n += 1;
    };
    return fields[0..n];
}

fn addFields(o: json.ObjectMap, pre: []const u8, inner: []const u8, recs: []const json.Value, out: []Field, n: *usize, names: []u8, used: *usize, depth: usize) void {
    var it = o.iterator();
    while (it.next()) |e| {
        if (n.* == out.len) return;
        var ib: [128]u8 = undefined;
        const rel = if (inner.len == 0) e.key_ptr.* else std.fmt.bufPrint(&ib, "{s}.{s}", .{ inner, e.key_ptr.* }) catch continue;
        const v = e.value_ptr.*;
        if (v == .object and depth == 0) {
            addFields(v.object, pre, rel, recs, out, n, names, used, depth + 1);
            continue;
        }
        const path = std.fmt.bufPrint(names[used.*..], "{s}{s}", .{ pre, rel }) catch return;
        var seen = false;
        for (out[0..n.*]) |*f| if (std.mem.eql(u8, f.path, path)) {
            seen = true;
            // A record that left it empty said nothing of its kind: a later one may.
            if (f.kind == .empty) f.kind = kindOf(rel, v);
        };
        if (seen) continue;
        used.* += path.len;
        out[n.*] = .{ .path = path, .kind = kindOf(rel, v) };
        n.* += 1;
    }
}

/// The views that fit a result (for ⌘⇧V, §6 step 5): the picked one first.
pub fn fitting(p: *const Picked, out: *[6]View) []View {
    var n: usize = 0;
    out[n] = p.view;
    n += 1;
    const others: []const View = switch (p.shape) {
        .list => &.{ .link_list, .table, .timeline, .places, .cards },
        .single => &.{ .figure, .reading, .fact_sheet },
        else => &.{},
    };
    for (others) |v| if (v != p.view and n < out.len) {
        out[n] = v;
        n += 1;
    };
    return out[0..n];
}

/// A field's value in `obj` by its relative path ("price", "cheapest.price").
pub fn get(obj: json.ObjectMap, path: []const u8) ?json.Value {
    var cur: json.Value = .{ .object = obj };
    var it = std.mem.splitScalar(u8, path, '.');
    while (it.next()) |seg| {
        if (cur != .object) return null;
        cur = cur.object.get(seg) orelse return null;
    }
    return cur;
}

/// A label from a field path's last segment, readable: `price_usd` → "Price usd".
pub fn label(path: []const u8, buf: []u8) []const u8 {
    const last = if (std.mem.lastIndexOfScalar(u8, path, '.')) |i| path[i + 1 ..] else path;
    const n = @min(last.len, buf.len);
    for (last[0..n], 0..) |ch, i| buf[i] = if (ch == '_' or ch == '-') ' ' else ch;
    if (n > 0) buf[0] = std.ascii.toUpper(buf[0]);
    return buf[0..n];
}

/// The first field of `kind` (or of any of `kinds`), skipping `skip`.
pub fn firstOf(fields: []const Field, kinds: []const Kind, skip: usize) ?usize {
    var seen: usize = 0;
    for (fields, 0..) |f, i| for (kinds) |k| {
        if (f.kind == k) {
            if (seen == skip) return i;
            seen += 1;
        }
    };
    return null;
}

fn groupThousands(n: i64, buf: []u8) []const u8 {
    var tmp: [32]u8 = undefined;
    const neg = n < 0;
    const digits = std.fmt.bufPrint(&tmp, "{d}", .{@abs(n)}) catch return "";
    var o: usize = 0;
    if (neg) {
        buf[o] = '-';
        o += 1;
    }
    for (digits, 0..) |d, i| {
        if (i > 0 and (digits.len - i) % 3 == 0) {
            buf[o] = ',';
            o += 1;
        }
        buf[o] = d;
        o += 1;
    }
    return buf[0..o];
}

/// Seconds since the epoch of an ISO date ("2026-11-23T08:59:40Z" or "2026-11-23"); null if it isn't one.
pub fn parseDate(s: []const u8) ?i64 {
    if (s.len < 10 or s[4] != '-' or s[7] != '-') return null;
    const y = std.fmt.parseInt(i32, s[0..4], 10) catch return null;
    const mo = std.fmt.parseInt(u8, s[5..7], 10) catch return null;
    const d = std.fmt.parseInt(u8, s[8..10], 10) catch return null;
    var hh: i64 = 0;
    var mm: i64 = 0;
    var ss: i64 = 0;
    if (s.len >= 19 and (s[10] == 'T' or s[10] == ' ')) {
        hh = std.fmt.parseInt(i64, s[11..13], 10) catch 0;
        mm = std.fmt.parseInt(i64, s[14..16], 10) catch 0;
        ss = std.fmt.parseInt(i64, s[17..19], 10) catch 0;
    }
    // Days from civil (Howard Hinnant's).
    const yy: i64 = if (mo <= 2) y - 1 else y;
    const era = @divFloor(yy, 400);
    const yoe = yy - era * 400;
    const mp: i64 = @mod(@as(i64, mo) + 9, 12);
    const doy = @divFloor(153 * mp + 2, 5) + @as(i64, d) - 1;
    const doe = yoe * 365 + @divFloor(yoe, 4) - @divFloor(yoe, 100) + doy;
    const days = era * 146097 + doe - 719468;
    return days * 86400 + hh * 3600 + mm * 60 + ss;
}

/// "3 h ago", "in 2 d", "just now".
pub fn relative(when: i64, now: i64, buf: []u8) []const u8 {
    const d = now - when;
    const a: i64 = @intCast(@abs(d));
    const v, const unit = if (a < 60) .{ @as(i64, 0), "" } else if (a < 3600) .{ @divFloor(a, 60), "min" } else if (a < 86400) .{ @divFloor(a, 3600), "h" } else .{ @divFloor(a, 86400), "d" };
    if (v == 0) return "just now";
    return if (d >= 0)
        std.fmt.bufPrint(buf, "{d} {s} ago", .{ v, unit }) catch ""
    else
        std.fmt.bufPrint(buf, "in {d} {s}", .{ v, unit }) catch "";
}

/// The host of a link: "https://github.com/a/b" → "github.com".
pub fn host(url: []const u8) []const u8 {
    var s = url;
    if (std.mem.indexOf(u8, s, "://")) |i| s = s[i + 3 ..];
    if (std.mem.indexOfAny(u8, s, "/?#")) |i| s = s[0..i];
    return s;
}

/// §6 step 3: one value as its kind shows it. `buf` holds what's made; null for a value that's hidden (`empty`).
pub fn format(v: json.Value, kind: Kind, now: i64, buf: []u8) ?[]const u8 {
    switch (v) {
        .null => return null,
        .string => |s| {
            if (s.len == 0) return null;
            return switch (kind) {
                .link => host(s),
                .date => if (parseDate(s)) |t| relative(t, now, buf) else s,
                .long_text => if (s.len > 140) (std.fmt.bufPrint(buf, "{s}… more", .{s[0..@min(s.len, 132)]}) catch s) else s,
                else => s,
            };
        },
        .integer => |n| return switch (kind) {
            .boolean => if (n != 0) "✓" else "–",
            else => groupThousands(n, buf),
        },
        .float => |f| {
            if (kind == .money) return std.fmt.bufPrint(buf, "{d:.2}", .{f}) catch null;
            if (@floor(f) == f and @abs(f) < 1e15) return groupThousands(@intFromFloat(f), buf);
            return std.fmt.bufPrint(buf, "{d}", .{f}) catch null;
        },
        .bool => |b| return if (b) "✓" else "–",
        .array => |a| {
            if (a.items.len == 0) return null;
            var o: usize = 0;
            for (a.items[0..@min(3, a.items.len)], 0..) |it, i| {
                const s = if (it == .string) it.string else "…";
                const w = std.fmt.bufPrint(buf[o..], "{s}{s}", .{ if (i > 0) ", " else "", s }) catch break;
                o += w.len;
            }
            if (a.items.len > 3) {
                const more = std.fmt.bufPrint(buf[o..], " +{d}", .{a.items.len - 3}) catch buf[o..o];
                o += more.len;
            }
            return buf[0..o];
        },
        .object => |o| {
            var it = o.iterator();
            while (it.next()) |e| if (e.value_ptr.* == .string) return e.value_ptr.string;
            return "…";
        },
        else => return null,
    }
}

/// The fields of a result as the spec's model, from a CallResult's `fields.returned` (each `{path, kind, example}`).
pub fn fieldsOf(result: json.Value, out: []Field) []Field {
    var n: usize = 0;
    const fobj = (if (result == .object) result.object.get("fields") else null) orelse return out[0..0];
    if (fobj != .object) return out[0..0];
    const ret = fobj.object.get("returned") orelse return out[0..0];
    if (ret != .array) return out[0..0];
    for (ret.array.items) |f| {
        if (n == out.len or f != .object) break;
        const path = f.object.get("path") orelse continue;
        const kind = f.object.get("kind") orelse continue;
        if (path != .string or kind != .string) continue;
        const ex = f.object.get("example");
        out[n] = .{ .path = path.string, .kind = Kind.parse(kind.string), .example = if (ex != null and ex.? == .string) ex.?.string else "" };
        n += 1;
    }
    return out[0..n];
}
