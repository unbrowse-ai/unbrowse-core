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
            .empty => "Empty",
        };
    }
};

pub const Shape = enum { list, single, text, empty };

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
        else => {},
    }
    return p;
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
