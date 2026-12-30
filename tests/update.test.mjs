// A keeper that the first program on mainnet opened goes on under this one: nothing in its book is lost, and from its first
// call it sizes itself by the liquidity pump.fun locked in the pool. Needs the old program: KEEPER_OLD=path/to/old/keeper.so
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { Chain, PROGRAM, SOL, random } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

const OLD = process.env.KEEPER_OLD;
const GRADUATED = 4e12; // engine/src/lib.rs
const [PAUSE, AWAY] = [140, 225]; // engine/src/lib.rs: SALE_GAP, AWAY

function become(c, file) {
  const elf = fs.readFileSync(file);
  const head = c.data(K.programDataPda()).subarray(0, 45);
  c.put(K.programDataPda(), Buffer.concat([head, elf]), K.LOADER_V3.toBase58(), 10n * SOL);
  const program = Buffer.alloc(36);
  program.writeUInt32LE(2, 0);
  K.programDataPda().toBuffer().copy(program, 4);
  c.put(K.PROGRAM_ID, program, K.LOADER_V3.toBase58(), 10n * SOL, true);
  c.wait(3);
}

/** People who push the price up and down around where it began, with noise, and move the fees along now and then. */
function people(c, mint, seed, graduated = false) {
  const rnd = random(seed);
  const crowd = Array.from({ length: 4 }, () => c.wallet(4_000n));
  let turn = 0;
  let start = 0;
  return () => {
    start ||= c.price(mint) * (graduated ? 1 : 1.5);
    const who = crowd[Math.floor(rnd() * crowd.length)];
    const have = c.coins(who.publicKey, mint);
    const p = c.pool(mint);
    const target = start * Math.exp(0.4 * Math.sin(turn++ / 9) + 0.25 * (rnd() - 0.5));
    const push = Math.sqrt(target / c.price(mint)) - 1;
    const base = Number(p ? c.tokens(p.baseAccount) : c.curve(mint).base);
    const quote = c.price(mint) * base;
    const amount = BigInt(Math.floor(Math.min(0.2, Math.abs(push) + 0.001) * (push > 0 ? quote * 1.02 : base)));
    if (push > 0 || have === 0n) c.ok(c.buy(who, mint, push > 0 ? amount : SOL / 50n));
    else c.ok(c.sell(who, mint, amount < have ? amount : have));
    c.wait(4);
    if (turn % 4 === 0) c.ok(c.share(mint)); // the fees reach the keeper
  };
}

for (const [seed, keeperBps, graduated] of [[1, 9_500, false], [2, 10_000, false], [4, 10_000, true], [5, 10_000, true]]) {
  test(`a keeper from the old program goes on under the new one, ${graduated ? "in the pool" : "on the curve"}, seed ${seed}`, { skip: !OLD }, async () => {
    const c = new Chain();
    become(c, OLD);
    const { mint } = c.launch({ keeperBps, buy: 3n * SOL });
    const trade = people(c, mint, seed, graduated);
    if (graduated) await c.graduate(mint);
    let n = 0;
    for (let i = 0; i < 220; i++) { trade(); const d = c.ok(c.work(mint)).did; n += d.why === 0; }
    assert.ok(n > 5, `it traded under the old program: ${n}`);
    const old = c.book(mint);
    become(c, PROGRAM);
    assert.deepEqual(c.book(mint), old, "an update alone changes nothing");
    const reserves = () => {
      const p = c.pool(mint);
      return p ? [c.tokens(p.quoteAccount) + p.virtualQuote, c.tokens(p.baseAccount)] : [c.curve(mint).quote, c.curve(mint).base];
    };
    const [quote, base] = reserves();
    const d = c.ok(c.work(mint)).did;
    const b = c.book(mint);
    const locked = graduated ? Math.min(1, GRADUATED / Math.sqrt(Number(quote) * Number(base))) : 1;
    assert.ok(graduated ? locked < 0.97 && locked > 0.9 : locked === 1, `the locked part of the pool: ${locked}`);
    assert.ok(Math.abs(Number(b.depth) / (Number(quote) * locked) - 1) < 1e-6, "it sizes itself by the locked part");
    if (d.why !== 0) {
      assert.equal(b.coins, old.coins);
      assert.equal(b.cost, old.cost);
    }
    assert.ok(Math.abs(b.mid - old.mid) < 0.01 && Math.abs(b.top - old.top) < 0.05 && b.epoch >= old.epoch, "it remembers its prices");
    let m = 0, most = 0;
    for (let i = 0; i < 220; i++) { trade(); const w = c.ok(c.work(mint)); m += w.did.why === 0; most = Math.max(most, w.units); }
    console.log(`   seed ${seed}: ${n} trades before, ${m} after, at most ${most} units, holds ${old.coins} coins at the update`);
    assert.ok(most < 400_000);
    assert.ok(m > 5, `it trades under the new program: ${m}`);
    assert.equal(c.coins(K.vaultPda(mint), mint), c.book(mint).coins, "the vault holds what the book says");
  });
}

test("a sale waits until 140 slots after the last fill, or after a long time without a call", async () => {
  const c = new Chain();
  const { mint } = c.launch({ keeperBps: 10_000, buy: 3n * SOL });
  const trade = people(c, mint, 1);
  for (let i = 0; i < 400 && (i < 60 || c.book(mint).coins < 4n * 10n ** 12n); i++) { // enough for three sales
    trade();
    c.ok(c.work(mint));
  }
  assert.ok(c.book(mint).coins >= 4n * 10n ** 12n, "it holds coins for three sales");
  c.wait(PAUSE);
  c.ok(c.buy(c.wallet(100n), mint, 30n * SOL)); // far over its offer
  const at = () => c.ok(c.work(mint)).did;
  const sale = at();
  assert.ok(sale.why === 0 && sale.sold > 0n, `it sells: ${K.WHY[sale.why]}`);
  const { fillSlot } = c.book(mint);
  c.ok(c.buy(c.wallet(100n), mint, 5n * SOL));
  c.ok(c.share(mint)); // fees, so that the next sale is earned
  c.wait(PAUSE - 2);
  const early = at();
  assert.ok(early.price > early.offer && K.WHY[early.why] === "resting", `${K.WHY[early.why]}`);
  assert.equal(c.book(mint).fillSlot, fillSlot);
  c.wait(2);
  const next = at();
  assert.ok(next.why === 0 && next.sold > 0n, `it sells again: ${K.WHY[next.why]}`);

  c.ok(c.buy(c.wallet(100n), mint, 5n * SOL));
  c.ok(c.share(mint));
  c.wait(AWAY + 1);
  const woken = at();
  assert.ok(woken.price > woken.offer && K.WHY[woken.why] === "resting", `${K.WHY[woken.why]}`);
  c.wait(PAUSE);
  const last = at();
  assert.ok(last.why === 0 && last.sold > 0n, `and again: ${K.WHY[last.why]}`);
});
