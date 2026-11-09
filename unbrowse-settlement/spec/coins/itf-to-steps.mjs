// Turns an ITF trace of `coins.qnt` (module `coins_current`) into the flat step list a Foundry replay of the route-coin
// contracts will run (README, "The bridge to the contracts"): each step's action and what the model says the chain
// holds after it. Keys are sorted, as `vm.parseJson` decodes an object into a struct by its keys in order.
//
//   node spec/coins/itf-to-steps.mjs <trace.itf.json> <out.json> [invariant]
//
// With an invariant (violations.sh), every step also carries `broken`: "" until the last step, the state the
// simulator stopped at because the invariant failed there, which carries the invariant's name.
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
const CONTENTS = ['b1', 'b1n', 'b2', 'b3', 'b4'];
const staked = (p) => p.lots.reduce((a, l) => a + l.n, 0);

const steps = itf.states.map((st, i) => {
  const w = pick(st, 'world');
  const last = pick(st, 'last');
  const out = {
    i, kind: last.kind, who: last.who, entry: last.entry, key: last.key, n: last.n, ok: last.ok, note: last.note,
    time: w.time,
    unbPlatform: w.unb.get('platform'), unbBurned: w.unb.get('burned'), unbBounties: w.unb.get('bounties'),
    unbStakes: w.unb.get('stakes'),
    usdcPlatform: w.usdc.get('platform'), usdcWebsite: w.usdc.get('website'), usdcBurnBuffer: w.usdc.get('burnBuffer'),
    usdcStakes: w.usdc.get('stakes'),
  };
  for (const x of WALLETS) {
    out[`unb${x}`] = w.unb.get(x);
    out[`usdc${x}`] = w.usdc.get(x);
  }
  // The coin the step touched (or b1's), as the contracts hold it: curve or pool, and each wallet's coins.
  const key = last.key && w.coins.has(last.key) ? last.key : 'b1';
  const c = w.coins.get(key);
  Object.assign(out, {
    coinKey: key, launched: c.launched, graduated: c.graduated,
    curveUnb: c.curveUnb, curveCoins: c.curveCoins, poolUnb: c.poolUnb, poolCoins: c.poolCoins,
    feeUnb: c.feeUnb, feeCoins: c.feeCoins, coinsStakes: w.bal.get(key).get('stakes'),
  });
  for (const x of WALLETS) {
    const p = w.pos.get(key).get(x);
    out[`held${x}`] = w.bal.get(key).get(x);
    out[`staked${x}`] = staked(p);
    out[`unstaking${x}`] = p.unstaking;
    out[`owedUsdc${x}`] = p.owedUsdc;
  }
  for (const e of CONTENTS) {
    const en = w.entries.get(e);
    out[`lister_${e}`] = en.lister;
    out[`live_${e}`] = en.live;
  }
  if (broken) out.broken = i === itf.states.length - 1 ? broken : '';
  return Object.fromEntries(Object.keys(out).sort().map((k) => [k, out[k]]));
});

const head = { source: inPath.split('/').pop(), count: steps.length };
if (broken) head.broken = broken;
fs.writeFileSync(outPath, JSON.stringify({ ...head, steps }, null, 1) + '\n');
console.log(`${outPath}: ${steps.length} steps, kinds ${[...new Set(steps.map((s) => s.kind))].join(',')}`);
