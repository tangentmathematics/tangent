// A keeper's life on the bonding curve, on pump.fun's real programs.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { Chain, ENGINE, SOL, transferIx } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

test("a launch opens the coin, locks its split and opens its keeper in one transaction", () => {
  const c = new Chain();
  const coin = c.launch({ picks: [0, 1, 2, 0, 1, 2], keeperBps: 8_000, buy: SOL });
  const b = c.book(coin.mint);
  const s = c.split(coin.mint);
  assert.equal(b.mint.toBase58(), coin.mint.toBase58());
  assert.deepEqual(b.picks, [0, 1, 2, 0, 1, 2]);
  assert.equal(b.number, 1);
  assert.equal(b.creator.toBase58(), coin.creator.publicKey.toBase58());
  assert.ok(s.locked && s.active);
  assert.equal(s.admin.toBase58(), coin.creator.publicKey.toBase58(), "pump.fun keeps the creator as the locked split's admin");
  assert.deepEqual(
    s.rows.map((r) => [r.address.toBase58(), r.bps]),
    [
      [coin.inbox.toBase58(), 8_000],
      [coin.creator.publicKey.toBase58(), 2_000],
    ],
  );
  assert.ok(c.coins(coin.creator.publicKey, coin.mint) > 0n, "the creator's own first buy");
  const opened = coin.r.events.find((e) => e.name === "Opened");
  assert.deepEqual([opened.number, opened.shareBps], [1, 8_000]);
  console.log(`  launch with a first buy: ${coin.r.bytes} bytes, ${coin.r.units} CU`);
  assert.ok(coin.r.bytes <= 1_232);
});

test("fees in, a dip bought, a rise sold, the rest burned", () => {
  const c = new Chain();
  const coin = c.launch();
  const { mint } = coin;
  const w = c.wallet(300n);
  c.ok(c.buy(w, mint, 10n * SOL));
  let r = c.ok(c.work(mint));
  assert.equal(r.did.why, 1, "the first look only sets the mid");
  assert.equal(r.did.volume, 0n);
  assert.ok(Math.abs(r.did.mid - Math.log(c.price(mint))) < 1e-9);

  // volume comes from what pump.fun booked
  c.wait();
  c.ok(c.buy(w, mint, 4n * SOL));
  const w0 = c.balance(w.publicKey);
  c.ok(c.sell(w, mint, c.coins(w.publicKey, mint) / 10n));
  const out = Number(c.balance(w.publicKey) - w0 + 5_000n);
  r = c.ok(c.work(mint));
  const traded = 4e9 / 1.0125 + out / 0.9875;
  assert.ok(Math.abs(Number(r.did.volume) / traded - 1) < 1e-5, `volume ${r.did.volume} for ${traded} traded`);

  // fees reach the inbox through pump.fun's own distribute
  c.wait();
  c.ok(c.share(mint));
  const arrived = c.balance(coin.inbox) - c.rent(0);
  assert.ok(arrived > 40_000_000n, `30 bps of about 15 SOL: ${arrived}`);
  const house0 = c.balance(K.housePda());
  r = c.ok(c.work(mint));
  assert.equal(r.did.house, arrived / 10n);
  assert.equal(r.did.income, arrived - arrived / 10n);
  assert.equal(c.balance(K.housePda()) - house0, r.did.house);
  assert.equal(c.balance(coin.inbox), c.rent(0), "the inbox is emptied to its rent");

  // a dip
  c.ok(c.send(transferIx(c.bot.publicKey, coin.inbox, (3n * SOL) / 10n), [c.bot])); // savings, as if from earlier volume
  c.ok(c.work(mint));
  c.wait();
  c.ok(c.sell(w, mint, (c.coins(w.publicKey, mint) * 2n) / 3n));
  const before = { money: c.money(mint), bot: c.balance(c.bot.publicKey), supply: c.supply(mint), price: Math.log(c.price(mint)) };
  r = c.ok(c.work(mint));
  const d = r.did;
  assert.equal(d.why, 0, `it traded: ${K.WHY[d.why]}`);
  assert.ok(d.price < d.bid && d.spent > 0n && d.bought > 0n);
  assert.equal(d.coins, d.bought);
  assert.equal(d.cost, d.spent);
  assert.equal(c.coins(coin.vault, mint), d.bought, "the vault holds what it bought");
  assert.equal(d.burned, 0n);
  const setup = c.rent(170) + c.rent(137);
  assert.equal(before.money - c.money(mint), d.spent + K.TIP + setup, "the trade, the tip and its own accounts' rent, nothing else");
  assert.equal(c.balance(c.bot.publicKey) - before.bot, K.TIP - 5_000n, "the tip covers the caller's network fee");
  assert.ok(Math.log(c.price(mint)) > before.price && Math.log(c.price(mint)) <= d.bid + 1e-9);
  console.log(`  first buy on the curve: ${r.units} CU, ${r.bytes} bytes, spent ${Number(d.spent) / 1e9} SOL`);
  c.refused({ ...c.work(mint), ok: false, name: "", logs: ["again"] }, "again");
  assert.equal(c.book(mint).buys, 1, "not twice in the same slot");

  // keep buying while it is down
  for (let i = 0; i < 6; i++) {
    c.wait();
    c.ok(c.send(transferIx(c.bot.publicKey, coin.inbox, SOL / 10n), [c.bot]));
    r = c.ok(c.work(mint));
  }
  const held = c.book(mint);
  assert.ok(held.buys >= 4, `bought ${held.buys} times`);

  // a rise, and the 140 slots it leaves between a fill and a sale
  c.wait(140);
  c.ok(c.buy(w, mint, 25n * SOL));
  c.ok(c.send(transferIx(c.bot.publicKey, coin.inbox, SOL / 5n), [c.bot]));
  const supply = c.supply(mint);
  const m0 = c.money(mint);
  const h0 = c.balance(coin.inbox) - c.rent(0);
  r = c.ok(c.work(mint));
  const s = r.did;
  assert.equal(s.why, 0, K.WHY[s.why]);
  assert.ok(s.price > s.offer && s.sold > 0n && s.returned > 0n && s.burned > 0n);
  const took = held.coins - s.coins;
  const owed = held.cost - s.cost;
  assert.equal(s.sold + s.burned, took, "sold and burned are what left the shelf");
  assert.ok(
    s.returned >= owed && s.returned <= owed + owed / 1_000n + 10n,
    `gets back what they cost and no more: ${s.returned} for ${owed}`,
  );
  assert.equal(supply - c.supply(mint), s.burned, "burned for good");
  assert.equal(c.coins(coin.vault, mint), s.coins);
  assert.equal(c.money(mint), m0 + (h0 - h0 / 10n) + s.returned - K.TIP);
  console.log(`  a sale on the curve: ${r.units} CU, sold ${s.sold}, burned ${s.burned}`);

  // with more money than it can use it sells nothing at any price
  c.wait();
  c.ok(c.send(transferIx(c.bot.publicKey, coin.inbox, 20n * SOL), [c.bot]));
  c.ok(c.buy(w, mint, 10n * SOL));
  const rich = c.ok(c.work(mint)).did;
  assert.equal(rich.why, 1, K.WHY[rich.why]);
  assert.ok(Math.abs(rich.offer - rich.mid - 10) < 1e-9 && rich.sold === 0n && rich.coins > 0n);
});

test("the client's picks are the engine's", () => {
  const src = fs.readFileSync(ENGINE, "utf8");
  const list = (name) =>
    src
      .match(new RegExp(`pub const ${name}: \\[\\w+; 3\\] = \\[([^\\]]+)\\]`))[1]
      .split(",")
      .map((x) => Number(x.replaceAll("_", "")));
  const names = { window: "WINDOW", spread: "SPREAD", lean: "LEAN", bite: "BITE_BPS", purse: "PURSE_BPS", patience: "PATIENCE" };
  for (const p of K.PICKS) assert.deepEqual(p.values, list(names[p.id]), p.id);
  for (const n of [1, 2, 365, 500, 729]) assert.equal(K.picksNumber(K.picksFrom(n)), n);
  assert.equal(K.picksNumber([1, 1, 1, 1, 1, 1]), 365);
});
