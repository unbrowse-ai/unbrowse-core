// Turns an ITF trace of `coins.qnt` (module `coins_current`) into the step list the Foundry replay of the route-coin
// contracts runs (`test/coins/QuintCoinsReplay.sol`; README, "The bridge to the contracts").
//
//   node spec/coins/itf-to-steps.mjs <trace.itf.json> <out.json> [invariant]
//
// Each step carries the action the model took (`kind`, `who`, `entry`, `key`, `n`, `ok`, `note`, `time` in minutes),
// the arguments the contracts need to take it (`args`, read from the state before and after it: the model records
// only `kind … note`), and what the model says the chain holds after it (`expect`): a flat list of rows of five
// integers `code, a, b, c, value`, one row per compared quantity:
//
//    1 UNB of account a             2 USDC of account a            3 coins of coin a held by account b
//    5 coins of coin a staked by wallet b in its lot of exit delay c (minutes)
//    6 coins of coin a wallet b asked back       7 USDC owed to wallet b for coin a
//   10/11 coin a's curve UNB / coins             16 coin a launched (0/1)
// `coins_current` has no graduation: a coin never has a pool, and stake earns USDC only. The converter refuses a trace
// in which a coin graduates or a holder is owed UNB or coins (the 8, 9, 12-15 and 17 of the with-graduation model).
//   18 wallet b checked on entry a (0/1)         19 wallet b's latest paid call on entry a passed (0/1)
//   21 bounty a's state: 0 open, 1 approved, 2 released by use, 3 refunded, 4 settled with a share kept for an entry
//
// Accounts: the wallets A1 A2 A3 L P S U (0..6), then platform 7, burned 8, bounties 9, stakes 10, swap 11,
// website 12, burnBuffer 13, bonds 14. Coins and entries: b1 b1n b2 b3 b4 (0..4). Sites (routes): r1..r4 (0..3).
// Rows for a coin appear once it is launched. Keys are sorted, as `vm.parseJson` decodes an object by its keys.
//
// `args` by kind (all integers; wallets and entries as indices):
//   list [entry, lister, price, first]      launch [unbUsed, coinsOut]        buy [unbUsed, coinsOut, tax]
//   sell [coinsIn, unbOut]                  stake [coins, delay]              unstake [delay, coins, delay, coins, …]
//   withdraw [delay, …] (each lot the model's unstaking came from)           claim [usdc]
//   pay / pick / qualify / falseFail: one group of six per batch of lines: [entry, server, lines, passed, counting,
//     bought (the payer's coins of the entry's coin grew: the fetch bought), …]
//   post [site, amount, deadline, limit]    approve [bounty, entry, coinsGot, unbUsed]
//   settle [bounty, used, entry, …] (the entries the release by use bought for)
//     a settle of a bounty already in state 4 is a later release of its kept shares: the entries are those it kept for
//   tick [minutes]   transfer [to, coins, unb]   swap [amount, out, buyUnb]
// With an invariant (violations.sh), every step also carries `broken`: "" but on the last step, its name.
import fs from 'node:fs';

const [, , inPath, outPath, broken] = process.argv;
const itf = JSON.parse(fs.readFileSync(inPath, 'utf8'));

const val = (x) => {
  if (x === null || typeof x !== 'object') return x;
  if ('#bigint' in x) return Number(x['#bigint']);
  if ('#map' in x) return new Map(x['#map'].map(([k, v]) => [val(k), val(v)]));
  if ('#set' in x) return x['#set'].map(val);
  if ('#tup' in x) return x['#tup'].map(val);
  if (Array.isArray(x)) return x.map(val);
  return Object.fromEntries(Object.entries(x).map(([k, v]) => [k, val(v)]));
};
const pick = (state, name) => val(state[Object.keys(state).find((k) => k === name || k.endsWith(`::${name}`))]);

const WALLETS = ['A1', 'A2', 'A3', 'L', 'P', 'S', 'U'];
const ACCOUNTS = [...WALLETS, 'platform', 'burned', 'bounties', 'stakes', 'swap', 'website', 'burnBuffer', 'bonds'];
const CONTENTS = ['b1', 'b1n', 'b2', 'b3', 'b4'];
const ROUTES = ['r1', 'r2', 'r3', 'r4'];
const DELAYS = [60, 1440, 10080];
const STATES = { open: 0, approved: 1, released: 2, refunded: 3, kept: 4 };
const acct = (x) => ACCOUNTS.indexOf(x);
const ent = (e) => CONTENTS.indexOf(e);
const routeOf = (e) => (e === 'b1' || e === 'b1n' ? 'r1' : e === 'b2' ? 'r2' : e === 'b3' ? 'r3' : 'r4');
const sum = (xs) => xs.reduce((a, b) => a + b, 0);
const byDelay = (p) => Object.fromEntries(DELAYS.map((d) => [d, sum(p.lots.filter((l) => l.delay === d).map((l) => l.n))]));
const get = (m, k, d = 0) => (m.has(k) ? m.get(k) : d);

/// What the model says the chain holds.
function expect(w) {
  const rows = [];
  const row = (code, a, b, c, v) => rows.push(code, a, b, c, typeof v === 'boolean' ? (v ? 1 : 0) : v);
  ACCOUNTS.forEach((x, i) => {
    row(1, i, 0, 0, get(w.unb, x));
    row(2, i, 0, 0, get(w.usdc, x));
  });
  CONTENTS.forEach((k, ki) => {
    const c = w.coins.get(k);
    row(16, ki, 0, 0, c.launched);
    if (!c.launched) return;
    if (c.graduated || c.poolUnb || c.poolCoins || c.feeUnb || c.feeCoins) {
      throw new Error(`${k} graduated or has a pool: not a trace of coins_current`);
    }
    row(10, ki, 0, 0, c.curveUnb);
    row(11, ki, 0, 0, c.curveCoins);
    for (const x of [...WALLETS, 'stakes', 'bounties']) row(3, ki, acct(x), 0, w.bal.get(k).get(x));
    WALLETS.forEach((x, xi) => {
      const p = w.pos.get(k).get(x);
      const d = byDelay(p);
      for (const delay of DELAYS) row(5, ki, xi, delay, d[delay]);
      row(6, ki, xi, 0, p.unstaking);
      row(7, ki, xi, 0, p.owedUsdc);
      if (p.owedUnb || p.owedCoins) throw new Error(`${x} is owed UNB or coins of ${k}: not a trace of coins_current`);
    });
  });
  CONTENTS.forEach((e, ei) => {
    if (w.entries.get(e).lister === '') return;
    WALLETS.forEach((x, xi) => {
      const s = w.standing.get(e).get(x);
      row(18, ei, xi, 0, s.checked);
      row(19, ei, xi, 0, s.latestPassed);
    });
  });
  w.bounties.forEach((b, i) => row(21, i, 0, 0, STATES[b.state]));
  return rows;
}

/// The batches of lines a pay, pick or qualify step claimed: [entry, server, lines, passed, counting] each. A counted
/// batch leaves a line record (served by another wallet, R4.33); the server the model drew is not recorded, so a
/// counted batch is taken as served by the entry's credited lister (or, when the payer is the lister, another wallet
/// that lists it or seeds it), and an uncounted one as served by the payer itself.
function lines(w0, w1, last) {
  const payer = last.who;
  const fresh = w1.records.get(payer).slice(w0.records.get(payer).length);
  const serverFor = (e) => {
    const en = w0.entries.get(e);
    if (en.lister !== payer) return en.lister;
    const others = [...en.listers, ...w0.seeding.filter(([, s]) => s === e).map(([x]) => x)].filter((x) => x !== payer);
    return others.sort()[0] ?? payer;
  };
  // Whether the batch's fetch bought the payer coins (its coins of the entry's coin grew, wherever they are).
  const coinsOf = (w, k) => {
    const p = w.pos.get(k).get(payer);
    return w.bal.get(k).get(payer) + p.lots.reduce((a, l) => a + l.n, 0) + p.unstaking + p.owedCoins;
  };
  const bought = (e) => (coinsOf(w1, e) > coinsOf(w0, e) ? 1 : 0);
  if (fresh.length > 0) return fresh.flatMap((r) => [ent(r.entry), acct(serverFor(r.entry)), r.n, 1, 1, bought(r.entry)]);
  const e = last.entry;
  const en = w0.entries.get(e);
  const n = last.kind === 'pick' ? 1 : last.n;
  if (en.broken) return [ent(e), acct(serverFor(e)), n, 0, 1, 0]; // a failed line: free, and the payer's call failed
  return [ent(e), acct(payer), n, 1, 0, bought(e)]; // served by the payer itself: paid, not counted
}

function argsOf(w0, w1, last) {
  const k = last.key;
  const x = last.who;
  switch (last.kind) {
    case 'list': {
      const en = w1.entries.get(last.entry);
      return [ent(last.entry), acct(en.lister), en.price, last.ok ? 1 : 0];
    }
    case 'launch':
      return [w0.unb.get(x) - w1.unb.get(x), last.n];
    case 'buy':
      return [w0.unb.get(x) - w1.unb.get(x), last.n, w1.unb.get('burned') - w0.unb.get('burned')];
    case 'sell':
      return [w0.bal.get(k).get(x) - w1.bal.get(k).get(x), last.n];
    case 'stake': {
      const lots = w1.pos.get(k).get(x).lots;
      return [last.n, lots[lots.length - 1].delay];
    }
    case 'unstake': {
      const a = byDelay(w0.pos.get(k).get(x));
      const b = byDelay(w1.pos.get(k).get(x));
      return DELAYS.filter((d) => a[d] !== b[d]).flatMap((d) => [d, a[d] - b[d]]);
    }
    case 'withdraw':
      return [];
    case 'claim': {
      const p = w0.pos.get(k).get(x);
      return [p.owedUsdc];
    }
    case 'pay':
    case 'pick':
    case 'qualify':
      return lines(w0, w1, last);
    case 'falseFail': {
      // A free failed line the wallet claims on a working entry another wallet serves (`open.fail-keep-body`).
      const en = w0.entries.get(last.entry);
      const others = [...en.listers, ...w0.seeding.filter(([, s]) => s === last.entry).map(([y]) => y)].filter((y) => y !== x);
      const server = en.lister !== x ? en.lister : others.sort()[0];
      return [ent(last.entry), acct(server), 1, 0, 1, 0];
    }
    case 'post': {
      const b = w1.bounties[w1.bounties.length - 1];
      return [ROUTES.indexOf(b.site), b.amount, b.deadline, b.limit];
    }
    case 'approve': {
      const i = w1.bounties.findIndex((b, j) => b.state !== w0.bounties[j].state);
      return [i, ent(last.entry), last.n, w0.unb.get('bounties') - w1.unb.get('bounties') - (w1.unb.get(x) - w0.unb.get(x))];
    }
    case 'settle': {
      // A first settle changes the bounty's state; a later one (of a bounty that kept a share) changes what it holds.
      const i = w1.bounties.findIndex((b, j) => b.state !== w0.bounties[j].state || b.amount !== w0.bounties[j].amount);
      const b = w0.bounties[i];
      const got = b.state === 'kept'
        ? CONTENTS.filter((e) => b.kept.has(e) && b.kept.get(e) > 0)
        : CONTENTS.filter((e) => routeOf(e) === b.site && w0.entries.get(e).lister !== ''
          && WALLETS.some((y) => w0.records.get(y).some((r) => r.entry === e && r.t >= b.postedAt && r.t <= b.deadline)));
      return [i, last.n, ...got.map(ent)];
    }
    case 'tick':
      return [last.n];
    case 'transfer': {
      const to = last.entry;
      return [acct(to), last.n, w1.unb.get(to) - w0.unb.get(to)];
    }
    case 'swap':
      return last.note === 'buy'
        ? [last.n, w1.unb.get(x) - w0.unb.get(x), 1]
        : [last.n, w1.usdc.get(x) - w0.usdc.get(x), 0];
    default:
      return [];
  }
}

let prev = null;
const steps = itf.states.map((st, i) => {
  const w = pick(st, 'world');
  const last = pick(st, 'last');
  const out = {
    i, kind: last.kind, who: last.who, entry: last.entry, key: last.key, n: last.n, ok: last.ok, note: last.note,
    time: w.time, args: prev ? argsOf(prev, w, last) : [], expect: expect(w),
  };
  if (broken) out.broken = i === itf.states.length - 1 ? broken : '';
  prev = w;
  return Object.fromEntries(Object.keys(out).sort().map((k) => [k, out[k]]));
});

const head = { source: inPath.split('/').pop(), count: steps.length };
if (broken) head.broken = broken;
// One step per line: the files stay diffable.
const body = steps.map((s) => ' ' + JSON.stringify(s)).join(',\n');
fs.writeFileSync(outPath, `{"count":${head.count},${broken ? `"broken":${JSON.stringify(broken)},` : ''}"source":${JSON.stringify(head.source)},"steps":[\n${body}\n]}\n`);
console.log(`${outPath}: ${steps.length} steps, kinds ${[...new Set(steps.map((s) => s.kind))].join(',')}`);
