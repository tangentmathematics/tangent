// Long random lives: hundreds of trades by others on the curve and then in the pool, the keeper called after each, and
// the books checked to the lamport every time.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Chain, SOL, random, transferIx } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

function step(c, mint, traded, exact, over = 1) {
  const vault = K.vaultPda(mint);
  const before = {
    money: c.money(mint),
    supply: c.supply(mint),
    coins: c.coins(vault, mint),
    book: c.book(mint),
    inbox: c.balance(K.inboxPda(mint)) - c.rent(0),
    house: c.balance(K.housePda()),
    w: c.data(K.ata(vault, K.WSOL, K.TOKEN)),
    t: c.data(K.ata(vault, mint)),
    v: c.data(c.pool(mint) ? K.poolVolumePda(vault) : K.curveVolumePda(vault)),
  };
  const r = c.ok(c.work(mint));
  const d = r.did;
  const b = c.book(mint);
  const trade = d.why === 0;
  const pool = d.place === 2;
  const setup = trade ? (before.t ? 0n : c.rent(170)) + (pool && !before.w ? c.rent(165) : 0n) + (before.v ? 0n : c.rent(137)) : 0n;
  assert.equal(
    c.money(mint),
    before.money + d.income + d.returned - d.spent - setup - (trade ? K.TIP : 0n),
    "every lamport is accounted for",
  );
  assert.equal(d.money, c.money(mint));
  assert.equal(d.income + d.house, before.inbox >= K.INTAKE_MIN ? before.inbox : 0n);
  assert.equal(c.balance(K.housePda()) - before.house, d.house);
  assert.equal(c.coins(vault, mint), b.coins, "the vault holds exactly what the book says");
  assert.equal(before.coins + d.bought - d.sold - d.burned, b.coins);
  assert.equal(before.supply - c.supply(mint), d.burned);
  assert.ok(Number(d.volume) <= traded * over * 1.00001 + 3e5, `volume is never overstated: ${d.volume} of ${traded}`);
  if (exact) assert.ok(Number(d.volume) >= traded * 0.9999 - 3e5, `nor missed: ${d.volume} of ${traded}`);
  if (d.spent > 0n) assert.ok(d.price < d.bid && Math.log(c.price(mint)) <= d.bid + 1e-9, "buys under its bid only");
  if (d.sold > 0n) {
    assert.ok(d.price > d.offer && Math.log(c.price(mint)) >= d.offer - 1e-9, "sells over its offer only");
    // coins that grew too old in the same call leave first; every coin on the shelf carries the same cost
    const old = before.book.lots.reduce((sum, coins, i) => {
      const age = (BigInt(i) - before.book.epoch - 1n) % 16n;
      return sum + ((age + 16n) % 16n < b.epoch - before.book.epoch ? coins : 0n);
    }, 0n);
    const take = before.book.coins - old - b.coins;
    assert.equal(d.sold + d.burned, take + old + (before.coins - before.book.coins), "what was sold and burned is what left the shelf");
    assert.ok(
      d.returned * before.book.coins >= (before.book.cost - 2n) * take,
      `gets their cost back: ${d.returned} for ${take} of ${before.book.coins} coins that cost ${before.book.cost}`,
    );
    assert.ok(d.burned > 0n, "and always burns some");
  }
  return d;
}

let sales = 0;
// slump: how far (ln) the price lies lower in the middle third of each half. A coin that only swings evenly around one price
// never comes down to the bid of a keeper with the widest gap.
for (const [seed, picks, keeperBps, slump] of [
  [1, [0, 0, 0, 0, 0, 0], 10_000, 0],
  [2, [1, 1, 1, 1, 1, 1], 2_500, 0],
  [3, [2, 2, 2, 2, 2, 2], 2_500, 1.5],
  [4, [0, 2, 1, 2, 0, 0], 7_500, 1.5],
]) {
  test(`a random life, seed ${seed}, keeper ${K.picksNumber(picks)}`, async () => {
    const c = new Chain();
    const rnd = random(seed);
    const { mint } = c.launch({ picks, keeperBps, buy: SOL / 2n });
    const crowd = Array.from({ length: 6 }, () => c.wallet(4_000n));
    const seenWhy = new Set();
    let traded = 0;
    const n = { buys: 0, sales: 0 };
    let exact = false;
    let checked = 0;
    // the volume is exact while pump.fun's rate stays the same, and off by no more than the rates' ratio when it changes
    let rates = new Set();
    const look = () => {
      rates.add(c.book(mint).creatorBps).add(rate(c, mint));
      if (rates.size > 1) exact = false;
      const d = step(c, mint, traded, exact, Math.max(...rates) / Math.min(...[...rates].filter(Boolean)));
      checked += exact;
      rates = new Set();
      seenWhy.add(d.why);
      n.buys += d.spent > 0n;
      n.sales += d.sold > 0n;
      traded = 0;
      exact = true;
    };
    const live = async (rounds) => {
      const start = c.price(mint) * 1.5;
      for (let i = 0; i < rounds; i++) {
        c.wait(1 + Math.floor(rnd() * 40));
        const who = crowd[Math.floor(rnd() * crowd.length)];
        const have = c.coins(who.publicKey, mint);
        const p = c.pool(mint);
        const r0 = rate(c, mint);
        const bucket0 = p ? p.creatorFees : c.curve(mint).creatorFees;
        // the crowd pushes the price up and down around where it began, with noise
        const low = i * 3 >= rounds && i * 3 < rounds * 2 ? slump : 0;
        const target = start * Math.exp(0.4 * Math.sin(i / 9) + 0.25 * (rnd() - 0.5) - low);
        const push = Math.sqrt(target / c.price(mint)) - 1;
        const quote = c.price(mint) * Number(p ? c.tokens(p.baseAccount) : c.curve(mint).base);
        const base = quote / c.price(mint);
        const amount = BigInt(Math.floor(Math.min(0.2, Math.abs(push) + 0.001) * (push > 0 ? quote * 1.02 : base)));
        if (push > 0 || have === 0n) c.ok(c.buy(who, mint, push > 0 ? amount : SOL / 50n));
        else c.ok(c.sell(who, mint, amount < have ? amount : have));
        // the trade's size before fees, from the creator fee pump.fun booked and the rate it uses (checked on its own in curve.test)
        const now = c.pool(mint);
        const bucket = now ? now.creatorFees : c.curve(mint).creatorFees;
        traded += (Number(bucket - bucket0) / r0) * 1e4;
        rates.add(r0);
        const x = rnd();
        if (x < 0.2) {
          look();
          c.wait();
          c.ok(c.share(mint));
          look();
        } // the crank's way: look, share the fees out, look again
        else if (x < 0.3) {
          c.ok(c.share(mint));
          exact = false;
        } // somebody else's sweep: some volume goes unseen, none is made up
        else if (x < 0.9) look();
      }
    };
    c.ok(c.send(transferIx(c.bot.publicKey, K.inboxPda(mint), SOL / 5n), [c.bot]));
    await live(260);
    const onCurve = { ...n };
    if (!c.pool(mint)) {
      const { midway } = await c.graduate(mint);
      assert.equal(c.ok(midway).did.why, 7, "between the curve and the pool it takes fees and waits");
      // the trade that ended the curve was booked on the curve; the pool starts from nothing
      [traded, exact] = [0, false];
      look();
      assert.equal(c.book(mint).place, 2);
      c.wait();
    }
    await live(260);
    const b = c.book(mint);
    console.log(
      `  seed ${seed}: curve ${onCurve.buys} buys ${onCurve.sales} sales, pool ${n.buys - onCurve.buys} buys ${n.sales - onCurve.sales} sales, burned ${(Number(b.burned) / 1e13).toFixed(3)}% of supply, spent ${(Number(b.spent) / 1e9).toFixed(2)}, got back ${(Number(b.returned) / 1e9).toFixed(2)} SOL, holds ${(Number(c.money(mint)) / 1e9).toFixed(2)} SOL`,
    );
    sales += n.sales;
    assert.ok(n.buys > 0 && checked > 100, `${n.buys} buys, ${n.sales} sales, ${checked} looks with exact volume`);
    assert.equal(b.buys + b.sales, n.buys + n.sales);
  });
}

test("and some of them sold", () => assert.ok(sales > 20, `${sales} sales`));

/** The creator's rate now, from the schedule in the coin's fee account. */
function rate(c, mint) {
  const pool = !!c.pool(mint);
  const d = c.data(pool ? K.poolFees : K.curveFees);
  const cap = c.price(mint) * Number(c.supply(mint));
  let r = Number(d.readBigUInt64LE(69 + 32));
  for (let i = 0, n = d.readUInt32LE(65); i < n; i++) {
    const o = 69 + i * 40;
    if (cap >= Number(d.readBigUInt64LE(o))) r = Number(d.readBigUInt64LE(o + 32));
  }
  return r;
}
