//! Vault (Vault.tsx): logins agents get references to (never values) and
//! the live sessions on this node. A revealed password is held only while
//! shown, never logged, and wiped when hidden. A login can keep its site's
//! one-time code key, so agents fill the code by reference too.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const kit = nanoui.kit;
const look = @import("../look.zig");
const fmt = @import("../fmt.zig");
const types = @import("../types.zig");
const App = @import("../app.zig").App;

const login_cols = [_]look.Col{
    .{ .name = "Site", .w = 180 },
    .{ .name = "Account" },
    .{ .name = "Kind", .w = 150 },
    .{ .name = "Password", .w = 170 },
    .{ .name = "", .w = 290, .end = true },
};

const session_cols = [_]look.Col{
    .{ .name = "Site" },
    .{ .name = "Cookies", .w = 72, .end = true },
    .{ .name = "Last refreshed", .w = 110, .end = true },
    .{ .name = "", .w = 220, .end = true },
};

const limit_cols = [_]look.Col{
    .{ .name = "Card", .w = 150 },
    .{ .name = "Site" },
    .{ .name = "A payment", .w = 110, .end = true },
    .{ .name = "A day", .w = 110, .end = true },
    .{ .name = "Today", .w = 110, .end = true },
    .{ .name = "", .w = 120, .end = true },
};

fn keyOf(c: *ui.Context, l: types.Login) []const u8 {
    return c.print("{s}|{s}", .{ l.site, l.account });
}

pub fn view(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const x = look.x(c);
    {
        const h = look.header(c, "Vault", "Agents get a reference to a login, never its value. Sessions stay on this node; passwords stay in your Keychain or are derived and never stored.");
        defer h.end();
        if (look.secondary(c, "Import passwords", .{ .size = .md })) a.open(.import_logins);
        if (look.primary(c, "Add login", .{ .size = .md })) a.open(.add_login);
    }
    const logins = a.store.list(.vault_list);
    {
        const t = look.tableHead(c, "Logins", fmt.count(fa, @floatFromInt(logins.len)), &login_cols);
        defer t.end();
        if (logins.len == 0) {
            look.rule(c);
            look.emptyOr(c, a.store.failedToLoad(.vault_list), "No logins yet. A derived password is made for each site from your vault key and is never stored anywhere.");
        }
        for (logins) |l| {
            const k = keyOf(c, l);
            const shown = a.revealed != null and std.mem.eql(u8, a.revealed_key.get(), k);
            const derived = std.mem.eql(u8, l.kind, "derived");
            const tr = look.tableRow(c, k, false);
            defer tr.end();
            {
                const cell = look.cellBox(c, login_cols[0]);
                defer cell.end();
                look.label(c, l.site);
            }
            {
                const cell = look.cellBox(c, login_cols[1]);
                defer cell.end();
                ui.text(c, l.account, .{ .size = 13, .color = x.text2 });
            }
            {
                const cell = look.cellBox(c, login_cols[2]);
                defer cell.end();
                const col = ui.div(c).column().gap(2);
                defer col.end();
                ui.text(c, if (derived) c.print("Derived, version {d}", .{l.counter + 1}) else "Stored in Keychain", .{ .size = 12.5, .color = x.text2 });
                if (l.code) ui.text(c, "Two-step code: kept", .{ .size = 12, .color = x.text3 });
            }
            {
                const cell = look.cellBox(c, login_cols[3]);
                defer cell.end();
                if (shown) {
                    const sel = ui.div(c).column();
                    c.node(sel.index).style.selectable = true;
                    defer sel.end();
                    ui.text(c, a.revealed.?, .{ .size = 12, .mono = true });
                } else ui.text(c, "Hidden", .{ .size = 12.5, .color = x.text3 });
            }
            const cell = look.cellBox(c, login_cols[4]);
            defer cell.end();
            const btns = ui.div(c).row().gap(4);
            defer btns.end();
            if (look.secondary(c, if (shown) "Hide" else "Show", .{ .size = .xs, .loading = a.store.isBusy(k) })) {
                if (shown) a.hideReveal() else {
                    a.hideReveal();
                    a.revealed_key.set(k);
                    a.store.actWithAs(.vault_reveal, k, "vault_reveal", .{ .site = l.site, .account = l.account });
                }
            }
            if (look.ghost(c, if (l.code) "Replace code key" else "Add code key", .{})) {
                a.openOn(.code_key, l.site, l.account);
            }
            if (derived and look.ghost(c, "Rotate", .{})) {
                a.openOn(.rotate_login, l.site, l.account);
            }
            if (look.ghost(c, "Remove", .{})) {
                a.openOn(.remove_login, l.site, l.account);
            }
        }
    }
    cardLimits(a, c);
    const sessions = a.store.list(.sessions);
    var import_clicked = false;
    const t = look.tableHeadAction(c, "Live sessions on this node", fmt.count(fa, @floatFromInt(sessions.len)), &session_cols, "Import a site's session", &import_clicked);
    defer t.end();
    if (import_clicked) a.open(.import_session);
    if (sessions.len == 0) {
        look.rule(c);
        return look.emptyOr(c, a.store.failedToLoad(.sessions), "No live sessions. The first call to a site walks it once and keeps the session here.");
    }
    for (sessions) |s| {
        const tr = look.tableRow(c, s.host, false);
        defer tr.end();
        {
            const cell = look.cellBox(c, session_cols[0]);
            defer cell.end();
            look.label(c, s.host);
        }
        {
            const cell = look.cellBox(c, session_cols[1]);
            defer cell.end();
            look.figure(c, fmt.count(fa, s.cookies), false);
        }
        {
            const cell = look.cellBox(c, session_cols[2]);
            defer cell.end();
            look.figure(c, fmt.ago(fa, s.updated, a.now), false);
        }
        const cell = look.cellBox(c, session_cols[3]);
        defer cell.end();
        if (look.secondary(c, c.print("Sign out of {s}", .{s.host}), .{ .size = .xs })) {
            a.openOn(.forget_session, s.host, "");
        }
    }
}

/// What agents may pay with a card without asking. A card with no limit here asks on every payment.
fn cardLimits(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const limits = a.store.list(.card_limits);
    var add = false;
    const t = look.tableHeadAction(c, "Card limits", fmt.count(fa, @floatFromInt(limits.len)), &limit_cols, "Add card limit", &add);
    defer t.end();
    if (add) a.open(.card_limit);
    if (limits.len == 0) {
        look.rule(c);
        look.emptyOr(c, a.store.failedToLoad(.card_limits), "No limits. Every card payment asks you first. Add a limit and only what costs more than it asks.");
    }
    for (limits) |l| {
        const tr = look.tableRow(c, c.print("{s}|{s}", .{ l.card, l.site }), false);
        defer tr.end();
        inline for (.{ .{ 0, l.card }, .{ 1, l.site } }) |cell_of| {
            const cell = look.cellBox(c, limit_cols[cell_of[0]]);
            defer cell.end();
            look.label(c, cell_of[1]);
        }
        inline for (.{ .{ 2, l.per_payment }, .{ 3, l.per_day }, .{ 4, l.spent } }) |cell_of| {
            const cell = look.cellBox(c, limit_cols[cell_of[0]]);
            defer cell.end();
            look.label(c, c.print("{d}", .{cell_of[1]}));
        }
        const cell = look.cellBox(c, limit_cols[5]);
        defer cell.end();
        if (look.ghost(c, "Remove", .{})) a.store.actWith(.card_limit, "card_limit", .{ .card = l.card, .site = l.site, .per_payment = @as(f64, 0), .per_day = @as(f64, 0) });
    }
}

/// The card-limit dialog's fields, by slot in `App.fields`.
const Limit = struct {
    const card = 0;
    const site = 1;
    const one = 2;
    const day = 3;
};

fn cardLimit(a: *App, c: *ui.Context) void {
    const d = kit.dialog(c, "cardlimit", &a.dialog_open, .{
        .title = "Add a card limit",
        .description = "Agents may pay up to this with the card on this site without asking you. The node can't see what a checkout really charges, so it goes by what the agent says: give a limit only to agents and sites you trust.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    inline for (.{ .{ Limit.card, "Card", "visa" }, .{ Limit.site, "Site", "shop.example" }, .{ Limit.one, "Most for one payment", "20" }, .{ Limit.day, "Most in a day", "50" } }) |f_of| {
        const f = look.field(c, f_of[1], .{});
        _ = ui.textField(c, &a.fields[f_of[0]], .{ .width = .fill, .placeholder = f_of[2] });
        f.end();
    }
    const one = a.number(Limit.one) orelse 0;
    const day = a.number(Limit.day) orelse one;
    if (a.err.len > 0) look.failText(c, a.err.get());
    look.small(c, "You'll be asked to confirm this. Past either amount, or when an agent doesn't say what it costs, the node asks you again.");
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const ready = a.field(Limit.card).len > 0 and a.field(Limit.site).len > 0 and one > 0 and day >= one;
        if (look.primary(c, "Add limit", .{ .size = .md, .disabled = !ready, .loading = a.store.isBusy("card_limit") }))
            a.store.actWith(.card_limit, "card_limit", .{ .card = a.field(Limit.card), .site = a.field(Limit.site), .per_payment = one, .per_day = day });
    }
    _ = d.end();
}

pub fn dialogs(a: *App, c: *ui.Context) void {
    switch (a.dialog) {
        .card_limit => cardLimit(a, c),
        .add_login => addLogin(a, c),
        .remove_login => removeLogin(a, c),
        .rotate_login => rotateLogin(a, c),
        .code_key => codeKey(a, c),
        .forget_session => forget(a, c),
        .import_logins => importLogins(a, c),
        .import_session => importSession(a, c),
        else => {},
    }
}


/// The add-login dialog's fields, by slot in `App.fields`.
pub const AddLogin = struct {
    pub const site = 0;
    const account = 1;
    const password = 2;
};

fn addLogin(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const stored = a.login_tab == 1;
    const d = kit.dialog(c, "addlogin", &a.dialog_open, .{
        .title = "Add a login",
        .description = if (stored) "For an account you already have: the password goes into your Keychain." else "For a new or reset account: the password is made from your vault key, the site and a counter. Nothing is stored.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    _ = kit.tabs(c, &.{ "Derived password", "Stored password" }, &a.login_tab, .{ .variant = .segmented, .size = .sm });
    {
        const f = look.field(c, "Site", .{});
        _ = ui.textField(c, &a.fields[AddLogin.site], .{ .width = .fill, .placeholder = "github.com" });
        f.end();
    }
    {
        const f = look.field(c, "Account", .{});
        _ = ui.textField(c, &a.fields[AddLogin.account], .{ .width = .fill, .placeholder = "lewis@unbrowse.ai" });
        f.end();
    }
    if (stored) {
        const f = look.field(c, "Password", .{});
        _ = ui.textField(c, &a.fields[AddLogin.password], .{ .width = .fill, .password = true });
        f.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    look.small(c, c.print("Added {s}. Agents see only a reference to it.", .{fmt.date(fa, a.now)}));
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const site = a.field(AddLogin.site);
        const account = a.field(AddLogin.account);
        const pw = a.fields[AddLogin.password].text();
        if (look.primary(c, "Add login", .{ .size = .md, .disabled = site.len == 0 or account.len == 0 or (stored and pw.len == 0), .loading = a.store.isBusy("vault_add") })) {
            a.store.actWith(.close, "vault_add", .{ .site = site, .account = account, .kind = if (stored) "stored" else "derived", .password = if (stored) @as(?[]const u8, pw) else null });
        }
    }
    _ = d.end();
}

/// The login a dialog acts on, as the vault lists it now.
fn loginOf(a: *App, site: []const u8, account: []const u8) ?types.Login {
    for (a.store.list(.vault_list)) |l| if (std.mem.eql(u8, l.site, site) and std.mem.eql(u8, l.account, account)) return l;
    return null;
}

/// The key the site showed when two-step sign-in was turned on: the node keeps it in the Keychain and makes each code
/// when an agent fills `vault:code:<site>:<account>`.
fn codeKey(a: *App, c: *ui.Context) void {
    const site = a.target.get();
    const account = a.target2.get();
    const replace = if (loginOf(a, site, account)) |l| l.code else false;
    const d = kit.dialog(c, "codekey", &a.dialog_open, .{
        .title = c.print("{s} code key for {s} on {s}", .{ if (replace) "Replace the" else "Add a", account, site }),
        .description = "Paste the otpauth:// address or the secret the site showed when you turned on two-step sign-in. The key stays in your Keychain; agents fill the code by reference and never see it.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    {
        const f = look.field(c, "Code key", .{});
        _ = ui.textField(c, &a.fields[0], .{ .width = .fill, .password = true, .placeholder = "otpauth://totp/… or JBSW Y3DP EHPK 3PXP" });
        f.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    look.small(c, c.print("Agents fill it as vault:code:{s}:{s}.", .{ site, account }));
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const key = a.field(0);
        if (look.primary(c, "Keep code key", .{ .size = .md, .disabled = key.len == 0, .loading = a.store.isBusy("vault_code") }))
            a.store.actWith(.close, "vault_code", .{ .site = site, .account = account, .key = key });
    }
    _ = d.end();
}

/// What rotating does, said before it is done: the vault's password moves on, and nothing tells the site (TRUST-12).
pub const rotate_said = "The vault makes a new password for this login. The site isn't told: it keeps the old one until you change it there, and agents signing in fail until you do. The old password can't be brought back, so show it and keep it until the site has the new one.";

fn rotateLogin(a: *App, c: *ui.Context) void {
    const site = a.target.get();
    const account = a.target2.get();
    const d = kit.dialog(c, "rotatelogin", &a.dialog_open, .{ .title = c.print("Rotate the password for {s} on {s}?", .{ account, site }), .description = rotate_said, .ok = "", .cancel = "" }) orelse return;
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Keep this password", .{ .size = .md })) a.close();
        if (look.danger(c, "Rotate password", .{ .loading = a.store.isBusy("vault_rotate") })) {
            a.hideReveal();
            a.store.actWith(.close, "vault_rotate", .{ .site = site, .account = account });
        }
    }
    _ = d.end();
}

fn removeLogin(a: *App, c: *ui.Context) void {
    const site = a.target.get();
    const account = a.target2.get();
    const stored = if (loginOf(a, site, account)) |l| !std.mem.eql(u8, l.kind, "derived") else false;
    const d = kit.dialog(c, "removelogin", &a.dialog_open, .{
        .title = c.print("Remove {s} on {s}?", .{ account, site }),
        .description = if (stored) "The stored password is deleted from your Keychain." else "Nothing is stored for a derived password; it can be made again by adding the login back.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Keep it", .{ .size = .md })) a.close();
        if (look.danger(c, "Remove login", .{ .loading = a.store.isBusy("vault_remove") })) a.store.actWith(.close, "vault_remove", .{ .site = site, .account = account });
    }
    _ = d.end();
}

fn forget(a: *App, c: *ui.Context) void {
    const host = a.target.get();
    const d = kit.dialog(c, "forget", &a.dialog_open, .{
        .title = c.print("Sign out of {s}?", .{host}),
        .description = "The node drops this site's session. The next call your agents make walks the site in the browser once to sign in again.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Keep session", .{ .size = .md })) a.close();
        if (look.danger(c, c.print("Sign out of {s}", .{host}), .{ .loading = a.store.isBusy("forget_session") })) a.store.actWith(.close, "forget_session", .{ .host = host });
    }
    _ = d.end();
}

/// Where each exporter keeps its export. Any CSV with the site's address, the username and the password works.
const sources = [_][2][]const u8{
    .{ "Chrome, Edge, Brave, Arc", "Settings, then Passwords (or Password Manager), then Export passwords" },
    .{ "Firefox", "about:logins, then the menu, then Export passwords" },
    .{ "Safari", "File, then Export, then Passwords" },
    .{ "1Password, Bitwarden, LastPass, Dashlane, KeePass", "Export your vault or items as CSV" },
};

/// Imports a CSV a browser or password manager exported: each login goes into the Keychain, as the node reads it.
/// The file's name is kept in `target` to say what to delete after.
fn importLogins(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const done: ?types.VaultImport = if (a.imported) |raw| types.parse(types.VaultImport, fa, raw) catch null else null;
    const d = kit.dialog(c, "import", &a.dialog_open, .{
        .title = "Import passwords",
        .description = "Export your passwords as a CSV from your browser or password manager, then choose the file. Each login goes into your Keychain; agents only ever get a reference to it.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    const name = a.target.get();
    if (done) |r| {
        const codes = if (r.codes > 0) c.print(" {s} came with a two-step code key.", .{fmt.count(fa, r.codes)}) else "";
        const known = if (r.known > 0) c.print(" {s} already in the vault kept the vault's password.", .{fmt.count(fa, r.known)}) else "";
        ui.text(c, c.print("Imported {s} {s} from {s}.{s}{s}", .{ fmt.count(fa, r.added), if (r.added == 1) "login" else "logins", name, codes, known }), .{ .size = 13.5, .wrap = true, .leading = 1.25 });
        for (r.skipped) |sk| if (sk.count > 0) look.body(c, c.print("Left out {s}: {s}", .{ fmt.count(fa, sk.count), sk.why }));
        ui.text(c, c.print("Delete {s} now: it holds every password in plain text.", .{name}), .{ .size = 13.5, .wrap = true, .leading = 1.25 });
    } else for (sources) |src| {
        const col = ui.div(c).column().wFull();
        defer col.end();
        look.label(c, src[0]);
        look.body(c, src[1]);
    }
    if (done == null) look.body(c, "If you export a file and stop here, delete it: it holds every password in plain text.");
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = look.footer(c);
        defer f.end();
        if (done != null) {
            if (look.primary(c, "Done", .{ .size = .md })) a.close();
        } else {
            if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
            if (look.primary(c, "Choose export file", .{ .size = .md, .loading = a.store.isBusy("vault_import") })) nanoui.App.onMain(a, pickExportLater);
        }
    }
    _ = d.end();
}

/// Import the owner's browser session for one site: the node copies that browser's cookie store into a throwaway
/// profile, opens it with no window, and keeps the cookies for this site alone as the node's session for it.
fn importSession(a: *App, c: *ui.Context) void {
    const d = kit.dialog(c, "importsession", &a.dialog_open, .{
        .title = "Import a site's session",
        .description = "Name a site you're signed in to in your browser. The node reads that browser's cookies for that one site and keeps them as its session, so its first call is already signed in. No window opens, and no other site's cookies are read.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    {
        const f = look.field(c, "Site", .{ .hint = "The browser the node uses (change it in Settings) is the one read." });
        _ = ui.textField(c, &a.fields[0], .{ .width = .fill, .placeholder = "github.com" });
        f.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = look.footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const host = a.field(0);
        if (look.primary(c, "Import session", .{ .size = .md, .disabled = host.len == 0, .loading = a.store.isBusy("import_session") }))
            a.store.actWith(.close, "import_session", .{ .host = host });
    }
    _ = d.end();
}

/// Starts the import file chooser after the current frame, never inside it. The chooser runs a nested GTK loop; run
/// from a view it would re-enter the draw and corrupt it, so it is scheduled onto the main loop to run once the frame
/// has returned.
fn pickExportLater(ctx: ?*anyopaque) callconv(.c) void {
    pickExport(@ptrCast(@alignCast(ctx.?)));
}

fn pickExport(a: *App) void {
    const io = a.io orelse return;
    const w = a.window orelse return;
    if (w.app.flags.hidden) return;
    const paths = (nanoui.dialog.open(a.gpa, .{ .title = "Import passwords", .button = "Import", .extensions = &.{"csv"} }) catch null) orelse return;
    defer nanoui.dialog.freePaths(a.gpa, paths);
    if (paths.len == 0) return;
    const text = std.Io.Dir.cwd().readFileAlloc(io, paths[0], a.gpa, .limited(16 << 20)) catch {
        a.fail("That file couldn't be read.");
        return;
    };
    defer {
        std.crypto.secureZero(u8, text);
        a.gpa.free(text);
    }
    importText(a, std.fs.path.basename(paths[0]), text);
}

/// Sends an export's text to the node; `name` is what the dialog calls the file.
pub fn importText(a: *App, name: []const u8, text: []const u8) void {
    a.err.len = 0;
    a.target.set(name);
    a.store.actWith(.vault_import, "vault_import", .{ .csv = text });
}
