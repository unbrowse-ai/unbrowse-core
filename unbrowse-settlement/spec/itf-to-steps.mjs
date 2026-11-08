// Turns an ITF trace of `settlement.qnt` (module `replayable`) into the step list `test/lean/QuintTraces.t.sol` replays:
// each step's action and what the model says the chain holds after it, flat, so Solidity reads it with `vm.parseJson*`.
//
//   node spec/itf-to-steps.mjs <trace.itf.json> <out.json>
import fs from 'node:fs';

const [, , inPath, outPath] = process.argv;
const itf = JSON.parse(fs.readFileSync(inPath, 'utf8'));

const val = (x) => {
  if (x === null || typeof x !== 'object') return x;
  if ('#bigint' in x) return Number(x['#bigint']);
  if ('#map' in x) return new Map(x['#map'].map(([k, v]) => [val(k), val(v)]));
  if ('#set' in x) return x['#set'].map(val);
  if (Array.isArray(x)) return x.map(val);
  return Object.fromEntries(Object.entries(x).map(([k, v]) => [k, val(v)]));
};
const pick = (state, name) => val(state[Object.keys(state).find((k) => k.endsWith(`::${name}`))]);

const VEST_EPOCHS = 14;
const ring = (chain, w) => {
  let vested = 0, vesting = 0;
  for (const [at, n] of chain.vesting.get(w)) (at + VEST_EPOCHS <= chain.epoch ? (vested += n) : (vesting += n));
  return { vested, vesting };
};

const steps = itf.states.map((st, i) => {
  const chain = pick(st, 'chain');
  const node = pick(st, 'node');
  const last = pick(st, 'last');
  const acct = (p) => chain.accounts.get(p);
  const line = node.lines.find((l) => l.id === last.line);
  const e1 = chain.entries.get('e1'), e2 = chain.entries.get('e2');
  const out = {
    i, kind: last.kind, who: last.who, agent: last.agent, entry: last.entry, n: last.n, ok: last.ok,
    // The line a claim pays, by its index under its voucher (0 for a step that pays none).
    line: Math.max(last.line, 0),
    // A claim's line, as the node's key signed it.
    lineEpoch: line ? line.epoch : 0,
    epoch: chain.epoch,
    balN: acct('N').balance, penN: acct('N').pending, atN: acct('N').availableAt,
    balW: acct('W').balance, penW: acct('W').pending, atW: acct('W').availableAt,
    usdcN: chain.usdc.get('N'), usdcW: chain.usdc.get('W'), usdcC: chain.usdc.get('C'), usdcS: chain.usdc.get('S'),
    usdcP: chain.usdc.get('platform'), held: chain.held,
    escrow1: chain.escrow.get('d1'), escrow2: chain.escrow.get('d2'), burn: chain.burnBuffer,
    e1By: e1.contributor, e1Live: e1.live, e2By: e2.contributor, e2Live: e2.live,
    feeN: chain.feeOf.get('N'), root: chain.rootPosted,
  };
  for (const w of ['N', 'W', 'C', 'S']) {
    const r = ring(chain, w);
    out[`vested${w}`] = r.vested;
    out[`vesting${w}`] = r.vesting;
  }
  // Sorted, as `vm.parseJson` decodes an object into a struct by its keys in order.
  return Object.fromEntries(Object.keys(out).sort().map((k) => [k, out[k]]));
});

const lister = pick(itf.states[0], 'node').lister;
fs.writeFileSync(outPath, JSON.stringify({ source: inPath.split('/').pop(), lister, count: steps.length, steps }, null, 1) + '\n');
console.log(`${outPath}: ${steps.length} steps, lister ${lister}, kinds ${[...new Set(steps.map((s) => s.kind))].join(',')}`);
