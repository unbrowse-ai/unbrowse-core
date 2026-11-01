//! Wallet (Wallet.tsx): the deposit agents pay from, what routes earned,
//! the bond, agent keys (each with a cap and an expiry, its setup shown
//! once), withdrawals and the node's identity on the chain.
const std = @import("std");
const nanoui = @import("nanoui");
const ui = nanoui.ui;
const kit = nanoui.kit;
const look = @import("../look.zig");
const fmt = @import("../fmt.zig");
const types = @import("../types.zig");
const app_mod = @import("../app.zig");
const App = app_mod.App;
const Move = app_mod.Move;

const description = "Your agents pay detail fees from the deposit; what your routes earn is claimed into your wallet. Fees are in USDC; the bond is in UNB. Test tokens on the local chain.";

pub fn view(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    if (!a.chainUp()) {
        const h = look.header(c, "Wallet", description);
        h.end();
        look.body(c, if (a.chainError()) |e| c.print("{s}: {s}", .{ a.chainDownWord(), e }) else a.chainDownWord());
        // The key doesn't wait on the chain: its address can be copied to fund it, and it can be written down or
        // brought back, with the chain down.
        identity(a, c, "", "");
        recovery(a, c);
        return;
    }
    const w = a.store.get(.wallet) orelse types.Wallet{};
    {
        const h = look.header(c, "Wallet", description);
        defer h.end();
        if (a.devnet() and look.secondary(c, "Get test USDC and UNB", .{ .size = .md })) openMove(a, .faucet, w);
        if (look.primary(c, "Add to deposit", .{ .size = .md })) openMove(a, .deposit, w);
    }
    if (a.store.err(.wallet)) |e| if (!a.store.keychain) look.failText(c, e);
    if (a.err.len > 0 and !a.dialog_open) look.failText(c, a.err.get());
    renewBanner(a, c);
    const withdraw_ready = w.pending_withdrawal > 0 and w.epoch >= w.withdraw_epoch;
    const unbond_ready = w.bond_unbonding > 0 and w.epoch >= w.bond_unbond_epoch;
    {
        const r = ui.div(c).row().wFull().gap(16).itemsStart();
        defer r.end();
        card(c);
        look.stat(c, "Deposit for your agents", fmt.usdc(fa, w.deposit), "USDC", if (w.pending_withdrawal > 0) c.print("{s} USDC leaving{s}", .{ fmt.usdc(fa, w.pending_withdrawal), if (withdraw_ready) ", ready now" else c.print(" from epoch {d}", .{w.withdraw_epoch}) }) else "Agents pay detail fees from here", true);
        c.end();
        card(c);
        look.stat(c, "In your wallet", fmt.usdc(fa, w.held), "USDC", c.print("Vested earnings withdraw to here; {s} UNB held for the bond", .{fmt.unbd(fa, w.unb_held, 2)}), false);
        look.stat(c, "Earned, all time", fmt.usdc(fa, w.earned.entries + w.earned.holding), "USDC", c.print("{s} paid fetches claimed", .{fmt.count(fa, w.earned.lines)}), false);
        look.stat(c, "Epoch", c.print("{d}", .{w.epoch}), "", c.print("Ends in {s}", .{fmt.duration(fa, w.epoch_ends_in)}), false);
        c.end();
    }
    {
        const r = ui.div(c).row().wFull().gap(16).itemsStart();
        defer r.end();
        {
            const col = ui.div(c).column().grow().minW(0);
            defer col.end();
            const p = look.panel(c, "Earned by day", "From the chain's claims");
            defer p.end();
            look.panelBody(c);
            const b = look.pad(c);
            defer b.end();
            const days = w.earned.by_day;
            if (days.len > 0) {
                const n = @min(days.len, 14);
                const vals = fa.alloc(f64, n) catch return;
                const labels = fa.alloc([]const u8, n) catch return;
                for (days[days.len - n ..], 0..) |d, i| {
                    vals[i] = d[1];
                    labels[i] = fmt.day(fa, d[0] * 86400);
                }
                look.bars(c, vals, labels, 110);
            } else look.body(c, c.print("Nothing earned yet. List a route on My routes; each paid fetch an agent makes pays you {d}% of its fee.", .{w.split.contributor}));
            kvRow(c, c.print("As contributor ({d}% of each fee)", .{w.split.contributor}), c.print("{s} USDC", .{fmt.usdcd(fa, w.earned.entries, 3)}));
            kvRow(c, c.print("As the serving node (your share of {d}%)", .{w.split.serving}), c.print("{s} USDC", .{fmt.usdcd(fa, w.earned.holding, 3)}));
            kvRow(c, "Vesting (locked)", c.print("{s} USDC", .{fmt.usdcd(fa, w.vesting, 3)}));
            kvRow(c, "Vested (ready to withdraw)", c.print("{s} USDC", .{fmt.usdcd(fa, w.vested, 3)}));
            look.small(c, "Earnings vest before they can leave the contract, so a fraud proof can still claw back a recent payout.");
            const r2 = ui.div(c).row().wFull().gap(12).itemsCenter();
            defer r2.end();
            look.small(c, "The node claims once it's worth the gas.");
            if (look.secondary(c, "Claim now", .{ .loading = a.store.isBusy("claim") })) a.store.act(.generic, "claim", "claim_now", "{}");
            if (look.primary(c, "Withdraw vested", .{ .disabled = w.vested <= 0, .loading = a.store.isBusy("vested") })) a.store.act(.generic, "vested", "withdraw_vested", "{}");
        }
        {
            const col = ui.div(c).column().grow().minW(0);
            defer col.end();
            const p = look.panel(c, "Your bond", c.print("Join price now {s} UNB", .{fmt.unbd(fa, w.join_price, 0)}));
            defer p.end();
            look.panelBody(c);
            const b = look.pad(c);
            defer b.end();
            const share: f32 = @floatCast(w.bond_filled / @max(w.bond_target, 1));
            kit.progress(c, share, .{ .status = if (share >= 1.0) .neutral else .warning });
            const staked = if (w.bond_assigned > 0) c.print(", {s} of it staked on routes", .{fmt.unbd(fa, w.bond_assigned, 0)}) else "";
            ui.text(c, c.print("{s} of {s} UNB bonded{s}.", .{ fmt.unbd(fa, w.bond_filled, 0), fmt.unbd(fa, w.bond_target, 0), staked }), .{ .size = 13.5, .wrap = true });
            if (w.bond_unbonding > 0) look.small(c, c.print("{s} UNB unbonding{s}", .{ fmt.unb(fa, w.bond_unbonding), if (unbond_ready) ", ready now." else c.print(", free from epoch {d}.", .{w.bond_unbond_epoch}) }));
            bullets(c, &bond_said);
            const r2 = ui.div(c).row().gap(8);
            defer r2.end();
            if (look.secondary(c, "Post bond", .{})) openMove(a, .bond, w);
            if (look.secondary(c, "Unbond", .{ .disabled = w.bond_filled <= w.bond_target })) openMove(a, .unbond, w);
            if (unbond_ready and look.primary(c, "Withdraw unbonded UNB", .{ .loading = a.store.isBusy("unbonded") })) a.store.act(.generic, "unbonded", "unbond", "{}");
        }
    }
    earnings(a, c);
    price(a, c, w);
    keys(a, c);
    delegation(c);
    {
        const r = ui.div(c).row().wFull().gap(16).itemsStart();
        defer r.end();
        {
            const col = ui.div(c).column().grow().minW(0);
            defer col.end();
            const p = look.panel(c, "Withdraw from the deposit", "");
            defer p.end();
            look.panelBody(c);
            const b = look.pad(c);
            defer b.end();
            look.body(c, "A withdrawal completes two epochs after you ask, so no agent's payment can be left without funds.");
            const r2 = ui.div(c).row().gap(8);
            defer r2.end();
            if (look.secondary(c, "Ask to withdraw", .{ .disabled = w.deposit <= 0 })) openMove(a, .withdraw, w);
            if (withdraw_ready and look.primary(c, "Complete withdrawal", .{ .loading = a.store.isBusy("withdraw") })) a.store.act(.generic, "withdraw", "withdraw", "{}");
            const dev = if (a.store.get(.node_info)) |i| i.dev else false;
            if (dev and look.ghost(c, "Advance a day (devnet)", .{ .size = .sm })) a.store.act(.generic, "day", "advance_day", "{}");
        }
        {
            const col = ui.div(c).column().grow().minW(0);
            defer col.end();
            identity(a, c, if (w.chain_id > 0) c.print("Chain {d}, block {s}", .{ w.chain_id, fmt.count(fa, w.block) }) else "", w.settlement);
        }
    }
    recovery(a, c);
}

/// The bond, said plainly (spec §74.3: the bond is the UNB a listing wallet locks behind its identity).
pub const bond_said = [_][]const u8{
    "Your bond is UNB locked behind your identity. It is what a fraud proof takes, and the only thing it takes.",
    "You post nothing up front. Until the bond is full, up to half of each payout buys UNB for it; after that you're paid in full.",
    "It comes back 30 days after you stop listing. Its value moves with UNB's price.",
    "Wrong data, downtime or a broken route never cost your bond. They cost you picks and ratings.",
};

/// Delegating, explained: UNB lent to a verifier counts in its bond and shares its route fees.
pub const delegation_said = [_][]const u8{
    "Delegate UNB to a verifier and it counts in that verifier's bond, so it can stake more on the routes it checks.",
    "You share its route fees after its commission, the cut it keeps of its delegators' part. A change of commission waits 30 days.",
    "You share its risk too: a fraud proof that takes its stake takes delegated UNB with it, in proportion.",
    "Taking it back waits 30 days. Holding UNB alone earns nothing.",
};

/// Lines of plain explanation, one a bullet.
pub fn bullets(c: *ui.Context, lines: []const []const u8) void {
    const col = ui.div(c).column().wFull().gap(4);
    defer col.end();
    for (lines) |l| look.small(c, c.print("•  {s}", .{l}));
}

/// Where earnings come from, as the web window says it (`SOURCES` in Wallet.tsx).
const Source = struct { label: []const u8, said: []const u8, always: bool, collects: bool };
const sources = [_]Source{
    .{ .label = "From your routes", .said = "55% of each paid fetch of a route you learned, less the 30% of that its verifiers share", .always = true, .collects = false },
    .{ .label = "From verifying", .said = "Your share of the routes' pools your stake checks, by stake", .always = true, .collects = true },
    .{ .label = "From delegating", .said = "What your delegations earned, after each verifier's commission", .always = false, .collects = true },
    .{ .label = "From serving", .said = "Your share of the 5% for serving a route's recipe", .always = false, .collects = false },
};

const earn_cols = [_]look.Col{
    .{ .name = "Where from" },
    .{ .name = "Earned", .w = 84, .end = true },
    .{ .name = "Vesting", .w = 84, .end = true },
    .{ .name = "Ready to withdraw", .w = 120, .end = true },
    .{ .name = "Into your bond", .w = 100, .end = true },
    .{ .name = "To collect", .w = 84, .end = true },
    .{ .name = "Held", .w = 72, .end = true },
};

pub const earnings_note = "In USDC. Every payout vests for 14 days before you can withdraw it, so a fraud proof can still reach a recent one. Until your bond is full, up to half goes into it as UNB. Verifying and delegating earnings wait in their pools until you collect them; held is stake earnings frozen while a fraud vote runs, paid back if the vote spares you.";

/// Earnings by where they came from (the owner, 1 Nov 2026): your own routes, verifying and delegating, each apart, with
/// what is vesting, ready to withdraw, held with stake a fraud proof froze, and still to collect (`earnings`).
fn earnings(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const e = a.store.get(.earnings) orelse types.Earnings{};
    const lines = [_]types.EarningsLine{ e.routes, e.verifying, e.delegating, e.serving };
    const to_collect = e.verifying.uncollected + e.delegating.uncollected;
    const t = look.tableHead(c, "Earnings", c.print("{s} USDC ready, {s} vesting", .{ fmt.usdcd(fa, e.withdrawable, 4), fmt.usdcd(fa, e.vesting, 4) }), &earn_cols);
    defer t.end();
    for (sources, lines, 0..) |src, l, i| {
        if (!src.always and l.earned <= 0 and l.uncollected <= 0) continue;
        const tr = look.tableRow(c, c.print("earn-{d}", .{i}), false);
        defer tr.end();
        {
            const cell = look.cellBox(c, earn_cols[0]);
            defer cell.end();
            look.label(c, src.label);
            look.small(c, src.said);
        }
        const vals = [_]?f64{ l.earned, l.vesting, l.withdrawable, l.to_bond, if (src.collects) l.uncollected else null, l.held };
        for (vals, 1..) |v, k| {
            const cell = look.cellBox(c, earn_cols[k]);
            defer cell.end();
            if (v) |n| look.figure(c, fmt.usdcd(fa, n, 4), n <= 0) else look.figure(c, "n/a", true);
        }
    }
    look.rule(c);
    const b = look.pad(c);
    defer b.end();
    look.small(c, earnings_note);
    const r = ui.div(c).row().gap(8);
    defer r.end();
    if (look.secondary(c, if (to_collect > 0) c.print("Collect {s} USDC", .{fmt.usdcd(fa, to_collect, 4)}) else "Collect", .{ .disabled = to_collect <= 0, .loading = a.store.isBusy("collect") })) a.store.act(.generic, "collect", "collect_earnings", "{}");
    if (look.primary(c, "Withdraw ready", .{ .disabled = e.withdrawable <= 0, .loading = a.store.isBusy("vested") })) a.store.act(.generic, "vested", "withdraw_vested", "{}");
}

/// Delegating to a verifier, explained where the wallet shows the bond.
fn delegation(c: *ui.Context) void {
    const p = look.panel(c, "Delegate to a verifier", "");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c);
    defer b.end();
    bullets(c, &delegation_said);
    look.small(c, "Delegate with the SDK's delegate(wallet, amount), or in the web window's Wallet.");
}

/// Asked before the wallet's grant to this node's agents runs out (§76.2 item 3): renew it in one step.
fn renewBanner(a: *App, c: *ui.Context) void {
    const signed = if (a.store.get(.link_status)) |l| l.owner != null else false;
    if (!signed) return;
    const n = a.store.get(.owner_nodes) orelse return;
    const by = n.renew_by orelse return;
    const r = ui.div(c).row().wFull().gap(12).itemsCenter();
    defer r.end();
    look.status(c, .warn, c.print("Your wallet's grant to this node's agents runs out on {s}. After that they pay from this node's own deposit.", .{fmt.date(c.alloc(), by)}));
    if (look.primary(c, "Renew", .{ .loading = a.store.isBusy("renew") })) a.store.act(.generic, "renew", "wallet_renew", "{}");
}

/// The node's own address (the key that signs its writes and pays their gas) and the owner's wallet linked to it,
/// read from `identity` and `link_status` rather than the chain's wallet reply, so both show while Settlement isn't
/// deployed: when the owner needs the address to fund it. Settlement's address, once there is one.
fn identity(a: *App, c: *ui.Context, meta: []const u8, settlement: []const u8) void {
    const p = look.panel(c, "Identity", meta);
    defer p.end();
    look.panelBody(c);
    {
        const it = look.item(c, "node-address", "This node's address", "Signs the node's writes and pays their gas: send gas here.");
        defer it.end();
        const me = if (a.store.get(.identity)) |i| i.address else "";
        look.mono(c, if (me.len > 0) me else "Reading the key", null);
        it.right();
        copyButton(a, c, "Copy", me, "Copied the node's address");
    }
    look.rule(c);
    {
        const owner = if (a.store.get(.link_status)) |l| l.owner orelse "" else "";
        const it = look.item(c, "owner-wallet", "Your wallet", if (owner.len > 0) "" else "Not signed in: your node stays local until you sign in");
        defer it.end();
        if (owner.len > 0) look.mono(c, owner, null);
        it.right();
        copyButton(a, c, "Copy", owner, "Copied your wallet's address");
        if (owner.len > 0) {
            if (look.ghost(c, "Sign out", .{ .disabled = a.store.isBusy("unlink") })) a.store.act(.generic, "unlink", "unlink", "{}");
        }
    }
    signIn(a, c);
    if (settlement.len > 0) {
        look.rule(c);
        const it = look.item(c, "settlement", "Settlement contract", "");
        defer it.end();
        look.mono(c, settlement, null);
        it.right();
    }
}

/// Signing in to the network (R1.35), while the owner hasn't: a button that opens the website's sign-in in the owner's
/// browser (`link_start`), and, while the node waits for it, that it is waiting, with a way to start again. Why the
/// last one failed shows under it. The node says when the sign-in lands (its `identity` event), and the window reads
/// `link_status` again then. Nothing when signed in.
pub fn signIn(a: *App, c: *ui.Context) void {
    const l = a.store.get(.link_status) orelse return;
    if (l.owner != null) return;
    ui.key(c, "sign-in");
    const b = look.pad(c);
    defer b.end();
    if (l.waiting) {
        look.body(c, "Waiting for you to sign in in your browser…");
        look.small(c, "Sign in with email or Google, or your own wallet, on the page that opened. Closed it? Start again.");
    } else {
        look.body(c, "Sign in to use other people's routes and earn from yours. Until you do, your node is local: nothing leaves this machine.");
    }
    if (l.@"error") |e| look.failText(c, e);
    const r = ui.div(c).row().gap(8);
    defer r.end();
    const busy = a.store.isBusy("link_start");
    if (l.waiting) {
        if (look.secondary(c, "Start again", .{ .loading = busy })) a.store.act(.generic, "link_start", "link_start", "{}");
    } else if (look.primary(c, "Sign in", .{ .loading = busy })) a.store.act(.generic, "link_start", "link_start", "{}");
}

/// A copy button labelled `label` for `value`, when there is one: it goes to the clipboard and a toast says so.
pub fn copyButton(a: *App, c: *ui.Context, label: []const u8, value: []const u8, said: []const u8) void {
    if (value.len > 0 and look.ghost(c, label, .{})) {
        c.clipboard.write(c.clipboard.ctx, value);
        a.toaster.push(.{ .status = .success, .title = said, .duration = 2 });
    }
}

/// The node's address, shortened, with its Copy button: for the sidebar, so it is a click away from any screen.
pub fn shortAddress(a: *App, c: *ui.Context) void {
    const me = if (a.store.get(.identity)) |i| i.address else "";
    if (me.len == 0) return;
    ui.key(c, "sidebar-address");
    const r = ui.div(c).row().gap(4).itemsCenter();
    defer r.end();
    look.mono(c, fmt.short(c.alloc(), me), null);
    copyButton(a, c, "Copy address", me, "Copied the node's address");
}

/// The root key as 24 words: shown only while asked for, never kept anywhere but on screen, wiped on hide.
fn recovery(a: *App, c: *ui.Context) void {
    const p = look.panel(c, "Recovery phrase", "24 words, this node's root key");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c);
    defer b.end();
    look.body(c, "These 24 words are this node's root key. Everything is made from it: your address, every agent key, every derived password. Write them down and keep them off this machine: anyone with them has all of it.");
    look.small(c, "They bring back this node's key, here or on another Mac. Another wallet reading them makes a different address.");
    if (a.phrase) |words| {
        const grid = ui.div(c).row().wFull().gap(12).p(12).rounded(10).border(look.x(c).frame);
        defer grid.end();
        c.node(grid.index).style.selectable = true;
        var it = std.mem.tokenizeScalar(u8, words, ' ');
        var all: [24][]const u8 = undefined;
        var n: usize = 0;
        while (it.next()) |w| : (n += 1) {
            if (n == all.len) break;
            all[n] = w;
        }
        const rows = (n + 3) / 4;
        for (0..4) |col_i| {
            const col = ui.div(c).column().grow().gap(6);
            defer col.end();
            for (0..rows) |r| {
                const i = col_i * rows + r;
                if (i >= n) break;
                const line = ui.div(c).row().gap(8);
                defer line.end();
                ui.text(c, c.print("{d}", .{i + 1}), .{ .size = 12, .color = look.x(c).text3, .mono = true });
                ui.text(c, all[i], .{ .size = 13, .mono = true });
            }
        }
    }
    const r = ui.div(c).row().gap(8);
    defer r.end();
    if (a.phrase != null) {
        if (look.secondary(c, "Hide", .{})) a.hidePhrase();
    } else if (look.secondary(c, "Show recovery phrase", .{ .loading = a.store.isBusy("phrase") })) a.store.act(.wallet_phrase, "phrase", "wallet_phrase", "{}");
    if (look.ghost(c, "Restore from phrase", .{})) a.open(.restore_key);
}

fn restoreKey(a: *App, c: *ui.Context) void {
    const d = kit.dialog(c, "restorekey", &a.dialog_open, .{
        .title = "Restore from a recovery phrase",
        .description = "Restoring replaces this node's key. The current key is kept in your Keychain, not deleted.",
        .ok = "",
        .cancel = "",
    }) orelse return;
    {
        const f = look.field(c, "The 24 words", .{});
        _ = ui.textField(c, &a.fields[0], .{ .width = .fill, .multiline = true, .max_lines = 4, .placeholder = "word word word …" });
        f.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const words = a.field(0);
        if (look.danger(c, "Replace this node's key", .{ .disabled = words.len == 0, .loading = a.store.isBusy("restore") }))
            a.store.actWith(.wallet_restore, "restore", "wallet_restore", .{ .words = words });
    }
    _ = d.end();
}

/// The node's price: one fee for every route it lists, set by hand or moved with demand once an epoch.
fn price(a: *App, c: *ui.Context, w: types.Wallet) void {
    const fa = c.alloc();
    const p = look.panel(c, "Your price", if (w.pricing.auto) c.print("Follows demand and the market between {s} and {s} USDC", .{ fmt.usdcd(fa, w.pricing.floor, 4), fmt.usdcd(fa, w.pricing.ceiling, 4) }) else "Set by you");
    defer p.end();
    look.panelBody(c);
    const b = look.pad(c);
    defer b.end();
    const r = ui.div(c).row().wFull().gap(16).itemsCenter();
    defer r.end();
    const col = ui.div(c).column().grow().gap(2);
    look.label(c, if (w.fee > 0) c.print("{s} USDC a fetch, for every route you list", .{fmt.usdcd(fa, w.fee, 3)}) else "No fee set on the chain: each listing carries its own price");
    look.small(c, if (w.pricing.auto) c.print("Each new epoch the fee moves up a tenth if more paid fetches came than the epoch before, down a tenth if fewer or none. Last epoch: {d} paid fetches.", .{w.pricing.lines}) else "One write on the chain reprices every listed route at once.");
    col.end();
    if (look.secondary(c, if (w.fee > 0) "Change price" else "Set price", .{})) {
        a.open(.pricing);
        a.auto_fee = w.pricing.auto;
        var buf: [32]u8 = undefined;
        a.fields[0].set(std.fmt.bufPrint(&buf, "{d}", .{if (w.fee > 0) w.fee else 0.1}) catch "");
        a.fields[1].set(std.fmt.bufPrint(&buf, "{d}", .{w.pricing.floor}) catch "");
        a.fields[2].set(std.fmt.bufPrint(&buf, "{d}", .{w.pricing.ceiling}) catch "");
    }
}

fn pricingDialog(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const split = (a.store.get(.wallet) orelse types.Wallet{}).split;
    const d = kit.dialog(c, "pricing", &a.dialog_open, .{ .title = "Your price", .description = c.print("Agents pay this fee per detail fetch that passes, on every route your node lists. {d}% comes to you, {d}% to the site, {d}% to the nodes that serve it, {d}% to the platform and {d}% is burned.", .{ split.contributor, split.site, split.serving, split.platform, split.burn }), .ok = "", .cancel = "", .width = 500 }) orelse return;
    const fee = a.number(0) orelse 0;
    const floor = a.number(1) orelse 0;
    const ceiling = a.number(2) orelse 0;
    {
        const f = look.field(c, "Detail fee per fetch, USDC", .{ .hint = if (fee > 0) c.print("You earn {s} USDC each time an agent's fetch passes. A failed call is never charged.", .{fmt.usdcd(fa, fee * split.contributor / 100, 4)}) else "Set a fee above zero." });
        _ = ui.textField(c, &a.fields[0], .{ .width = .fill });
        f.end();
    }
    {
        const r = ui.div(c).row().wFull().gap(16).itemsStart();
        defer r.end();
        const w = ui.div(c).column().grow().gap(2);
        look.label(c, "Adjust with demand");
        look.small(c, "Once an epoch: up a tenth when more paid fetches came than the epoch before, down a tenth when fewer or none, never past your bounds.");
        w.end();
        _ = look.toggle(c, &a.auto_fee);
    }
    const bad_bounds = a.auto_fee and (floor <= 0 or ceiling < floor);
    if (a.auto_fee) {
        const r = ui.div(c).row().wFull().gap(12);
        defer r.end();
        inline for (.{ .{ 1, "Floor, USDC" }, .{ 2, "Ceiling, USDC" } }) |fl| {
            const col = ui.div(c).column().grow().minW(0);
            defer col.end();
            const f = look.field(c, fl[1], .{});
            _ = ui.textField(c, &a.fields[fl[0]], .{ .width = .fill });
            f.end();
        }
    }
    if (bad_bounds) look.failText(c, "Set a floor above zero and a ceiling at or above it.");
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        if (look.primary(c, "Save price", .{ .size = .md, .disabled = !(fee > 0) or bad_bounds, .loading = a.store.isBusy("price") }))
            a.store.actWith(.close, "price", "set_pricing", .{ .fee = fee, .auto = a.auto_fee, .floor = if (a.auto_fee) floor else 0.01, .ceiling = if (a.auto_fee) ceiling else 1 });
    }
    _ = d.end();
}

fn card(c: *ui.Context) void {
    _ = ui.div(c).row().grow().minW(0).gap(20).p(16).rounded(12).border(look.x(c).frame);
}

fn kvRow(c: *ui.Context, k: []const u8, v: []const u8) void {
    const r = ui.div(c).row().wFull().gap(12);
    defer r.end();
    ui.text(c, k, .{ .size = 13, .color = look.x(c).text2 });
    ui.spacer(c);
    ui.text(c, v, .{ .size = 13, .mono = true });
}

const key_cols = [_]look.Col{
    .{ .name = "Agent" },
    .{ .name = "Spent this epoch", .w = 112, .end = true },
    .{ .name = "Cap an epoch", .w = 96, .end = true },
    .{ .name = "Expires", .w = 96, .end = true },
    .{ .name = "", .w = 64, .end = true },
};

fn keys(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const agents = a.store.list(.agents_list);
    var live: f64 = 0;
    for (agents) |ag| live += @floatFromInt(@intFromBool(!ag.revoked));
    var new_key = false;
    const t = look.tableHeadAction(c, "Agent keys", fmt.count(fa, live), &key_cols, "New agent key", &new_key);
    defer t.end();
    if (new_key) a.open(.new_key);
    if (agents.len == 0) {
        look.rule(c);
        return look.empty(c, "No agent keys yet. Give each agent its own, with a cap and an expiry.");
    }
    for (agents) |ag| {
        const tr = look.tableRow(c, c.print("key-{d}", .{ag.index}), false);
        defer tr.end();
        var spent: ?f64 = null;
        for (a.store.list(.agents_spend)) |s| if (s.index == ag.index) {
            spent = s.spent;
        };
        {
            const cell = look.cellBox(c, key_cols[0]);
            defer cell.end();
            look.label(c, ag.name);
            look.mono(c, fmt.short(fa, ag.address), null);
        }
        {
            const cell = look.cellBox(c, key_cols[1]);
            defer cell.end();
            if (spent) |s| look.figure(c, c.print("{s} USDC", .{fmt.usdc(fa, s)}), false) else look.figure(c, "None", true);
        }
        {
            const cell = look.cellBox(c, key_cols[2]);
            defer cell.end();
            look.figure(c, c.print("{s} USDC", .{fmt.usdcd(fa, ag.cap_usdc, 2)}), false);
        }
        {
            const cell = look.cellBox(c, key_cols[3]);
            defer cell.end();
            if (ag.revoked) look.chip(c, "Revoked", true) else look.figure(c, fmt.date(fa, ag.expires), false);
        }
        const cell = look.cellBox(c, key_cols[4]);
        defer cell.end();
        if (!ag.revoked and look.ghost(c, "Revoke", .{})) {
            a.open(.revoke);
            a.index = ag.index;
            a.target.set(ag.name);
        }
    }
}

/// Each move, the token it moves and the command that makes it.
const MoveText = struct { title: []const u8, description: []const u8, cmd: []const u8, button: []const u8, unit: []const u8 };

fn moveText(m: Move) MoveText {
    return switch (m) {
        .faucet => .{ .title = "Get test USDC and UNB", .description = "The local chain's faucets mint this much test USDC and test UNB into your wallet. On a live network, USDC comes from its faucet and UNB through the pool.", .cmd = "faucet", .button = "Mint test tokens", .unit = "of each" },
        .deposit => .{ .title = "Add to your agents' deposit", .description = "Moves USDC from your wallet into the Settlement contract, where your agents' payments are drawn.", .cmd = "deposit", .button = "Add to deposit", .unit = "USDC" },
        .withdraw => .{ .title = "Ask to withdraw", .description = "The amount leaves the deposit two epochs from now. Until then it still backs what your agents signed.", .cmd = "request_withdraw", .button = "Ask to withdraw", .unit = "USDC" },
        .bond => .{ .title = "Post UNB to the bond", .description = "One bond per wallet stands behind every entry you list and route you serve. It is refundable and earns nothing by itself; a full bond stops claims being withheld into it.", .cmd = "post_bond", .button = "Post bond", .unit = "UNB" },
        .unbond => .{ .title = "Unbond UNB", .description = "Only bond above the base price and above what is staked on routes can leave; it comes back after the unbonding period.", .cmd = "request_unbond", .button = "Unbond", .unit = "UNB" },
    };
}

fn maxOf(m: Move, w: types.Wallet) ?f64 {
    return switch (m) {
        .deposit => w.held, // deposit is USDC
        .bond => w.unb_held, // the bond is UNB
        .withdraw => w.deposit,
        .unbond => if (w.bond_filled > w.bond_target) w.bond_filled - w.bond_target else 0,
        .faucet => null,
    };
}

fn openMove(a: *App, m: Move, w: types.Wallet) void {
    a.open(.move);
    a.move = m;
    var buf: [32]u8 = undefined;
    const start: ?f64 = if (m == .faucet) 300000 else if (maxOf(m, w)) |mx| @floor(mx) else null;
    if (start) |s| if (s > 0) a.fields[0].set(std.fmt.bufPrint(&buf, "{d}", .{s}) catch "");
}

pub fn dialogs(a: *App, c: *ui.Context) void {
    switch (a.dialog) {
        .move => moveDialog(a, c),
        .new_key => newKey(a, c),
        .revoke => revoke(a, c),
        .pricing => pricingDialog(a, c),
        .restore_key => restoreKey(a, c),
        else => {},
    }
}

fn footer(c: *ui.Context) ui.Div {
    return ui.div(c).row().wFull().gap(8).justifyEnd().pt(4);
}

fn moveDialog(a: *App, c: *ui.Context) void {
    const fa = c.alloc();
    const m = moveText(a.move);
    const w = a.store.get(.wallet) orelse types.Wallet{};
    const max = maxOf(a.move, w);
    const d = kit.dialog(c, "move", &a.dialog_open, .{ .title = m.title, .description = m.description, .ok = "", .cancel = "" }) orelse return;
    const n = a.number(0) orelse 0;
    const too_much = if (max) |mx| n > mx else false;
    {
        const f = look.field(c, c.print("Amount, {s}", .{m.unit}), .{ .hint = if (max) |mx| c.print("{s} {s} available.", .{ fmt.fixed(fa, mx, 2), m.unit }) else "" });
        _ = ui.textField(c, &a.fields[0], .{ .width = .fill });
        f.end();
    }
    if (too_much) look.failText(c, "That's more than you have.");
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        if (look.primary(c, m.button, .{ .size = .md, .disabled = !(n > 0) or too_much, .loading = a.store.isBusy("go") })) a.store.actWith(.close, "go", m.cmd, .{ .amount = n });
    }
    _ = d.end();
}

/// US-004: a key per agent, its cap and expiry set on the chain. The setup
/// string is shown once, then wiped from this window's memory.
fn newKey(a: *App, c: *ui.Context) void {
    if (a.setup) |setup| {
        const d = kit.dialog(c, "newkey", &a.dialog_open, .{ .title = c.print("{s}'s key is ready", .{a.target.get()}), .description = "Give the agent this setup once. It won't be shown again; a lost one means a new key.", .ok = "", .cancel = "", .width = 520 }) orelse return;
        look.well(c, setup);
        if (look.secondary(c, "Copy setup string", .{})) {
            c.clipboard.write(c.clipboard.ctx, setup);
            a.toaster.push(.{ .status = .success, .title = "Copied the setup string", .duration = 2 });
        }
        look.small(c, "The agent then says what it wants and the node does it, learning routes as it goes: tools unbrowse_do, unbrowse_browse, unbrowse_search and unbrowse_call.");
        {
            const f = footer(c);
            defer f.end();
            if (look.primary(c, "Done", .{ .size = .md })) a.close();
        }
        _ = d.end();
        return;
    }
    const d = kit.dialog(c, "newkey", &a.dialog_open, .{ .title = "New agent key", .description = "Derived from your root key; the agent never sees the root key. Its cap and expiry are set on the chain, which enforces them too.", .ok = "", .cancel = "", .width = 480 }) orelse return;
    if (a.fields[1].len == 0 and a.fields[2].len == 0) {
        a.fields[1].set("5");
        a.fields[2].set("30");
    }
    const rows = [_]struct { []const u8, []const u8, []const u8 }{
        .{ "Agent name", "Claude Code", "" },
        .{ "Cap an epoch, USDC", "", "Spending past it is refused before signing and again by the contract." },
        .{ "Expires after, days", "", "" },
    };
    for (rows, 0..) |r, i| {
        ui.key(c, c.print("kf-{d}", .{i}));
        const f = look.field(c, r[0], .{ .hint = r[2] });
        _ = ui.textField(c, &a.fields[i], .{ .width = .fill, .placeholder = r[1] });
        f.end();
    }
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = footer(c);
        defer f.end();
        if (look.secondary(c, "Cancel", .{ .size = .md })) a.close();
        const name = a.field(0);
        if (look.primary(c, "Create key", .{ .size = .md, .disabled = name.len == 0, .loading = a.store.isBusy("create") })) {
            a.target.set(name);
            a.store.actWith(.agent_create, "create", "agent_create", .{
                .name = name,
                .cap_usdc = a.number(1) orelse 0,
                .days = @as(u64, @intFromFloat(@max(0, a.number(2) orelse 0))),
            });
        }
    }
    _ = d.end();
}

fn revoke(a: *App, c: *ui.Context) void {
    const name = a.target.get();
    const d = kit.dialog(c, "revoke", &a.dialog_open, .{ .title = c.print("Revoke {s}'s key?", .{name}), .description = "Revoking is an on-chain write. What the key signed before still pays; nothing it signs after does, from the next epoch.", .ok = "", .cancel = "" }) orelse return;
    if (a.err.len > 0) look.failText(c, a.err.get());
    {
        const f = footer(c);
        defer f.end();
        if (look.secondary(c, "Keep the key", .{ .size = .md })) a.close();
        if (look.danger(c, c.print("Revoke {s}'s key", .{name}), .{ .loading = a.store.isBusy("revoke") })) a.store.actWith(.close, "revoke", "agent_revoke", .{ .index = a.index });
    }
    _ = d.end();
}
