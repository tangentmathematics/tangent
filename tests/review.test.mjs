// What our own review found on 27 December 2026, before the launch. Each of these once worked against the keeper.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Keypair, PublicKey } from "@solana/web3.js";
import { Chain, SOL, MIDDLE, transferIx, syncIx } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

/** Pushes a dead coin's price up, holds it for `hold` slots, then sells to the keeper hour by hour, a little under its bid. */
function drain({ vault, spend, hold, hours, crank }) {
  const c = new Chain();
  const coin = c.launch();
  const m = coin.mint;
  const crowd = c.wallet(2_000n);
  const thief = c.wallet(1_000n);
  c.ok(c.buy(crowd, m, 20n * SOL));
  c.ok(c.work(m));
  c.wait();
  c.ok(c.sell(crowd, m, c.coins(crowd.publicKey, m)));
  for (let i = 0; i < 24; i++) {
    c.ok(c.work(m));
    c.wait(90_000);
  }
  c.ok(c.send(transferIx(c.bot.publicKey, coin.vault, vault * SOL - c.money(m)), [c.bot]));
  c.ok(c.work(m));
  c.wait(1);
  const cash = c.balance(thief.publicKey);
  const money = c.money(m);
  c.ok(c.buy(thief, m, spend * SOL));
  c.ok(c.share(m));
  if (crank)
    for (let t = 0; t < hold; t += 18_000) {
      c.wait(18_000);
      c.ok(c.work(m));
    }
  else c.wait(hold);
  let fills = 0;
  for (let h = 0; h < hours && c.coins(thief.publicKey, m) > 0n; h++) {
    c.wait(9_000);
    const b = c.book(m);
    const q = c.curve(m);
    const have = c.coins(thief.publicKey, m);
    const target = b.mid - 0.03 - Math.sqrt(b.var);
    const p = Math.log(c.price(m));
    if (p > target) {
      const n = BigInt(Math.floor(Number(q.base) * (Math.exp((p - target) / 2) - 1)));
      if (n > 0n) c.ok(c.sell(thief, m, n < have ? n : have));
    }
    if (h % 6 === 5) c.share(m);
    fills += c.ok(c.work(m)).did.spent > 0n;
  }
  const left = c.coins(thief.publicKey, m);
  if (left > 0n) c.ok(c.sell(thief, m, left));
  c.ok(c.share(m));
  c.ok(c.work(m));
  const won = Number(c.balance(thief.publicKey) - cash) / 1e9;
  const gone = Number(money - c.money(m)) / 1e9;
  console.log(
    `  ${vault} SOL vault, ${spend} SOL pump, ${(hold / 216_000).toFixed(0)} days ${crank ? "with" : "without"} a crank, ${fills} fills: the thief ends at ${won.toFixed(3)} SOL, the vault at ${(-gone).toFixed(3)}`,
  );
  assert.ok(won < 0, "the thief loses");
}
test("holding a dead coin's price up for days brings nothing", () => {
  drain({ vault: 10n, spend: 31n, hold: 657_000, hours: 100, crank: true });
  drain({ vault: 10n, spend: 31n, hold: 1_300_000, hours: 100, crank: false });
  drain({ vault: 5n, spend: 12n, hold: 2_600_000, hours: 60, crank: false });
});

test("the admin role cannot be given up while that would freeze anything", () => {
  const c = new Chain();
  const admin = c.admin.publicKey;
  const send = (ix) => c.send(ix, [c.admin]);
  c.refused(send(K.setAdminIx({ admin })), "NotFinished", "no house coin yet");
  const { mint } = c.launch();
  c.ok(send(K.setHouseMintIx({ admin, mint })));
  c.ok(send(K.setPausedIx({ admin, paused: true })));
  c.refused(send(K.setAdminIx({ admin })), "NotFinished", "paused");
  c.ok(send(K.setPausedIx({ admin, paused: false })));
  c.ok(send(K.setAdminIx({ admin })));
  assert.ok(c.config().admin.equals(PublicKey.default));
});

test("a split that names anybody but the keeper and the creator is refused", () => {
  const c = new Chain();
  for (const other of [K.PUMP, c.wallet().publicKey]) {
    const creator = c.wallet(300n);
    const mint = Keypair.generate();
    c.ok(
      c.send(
        K.createIx({ user: creator.publicKey, mint: mint.publicKey, name: "Old Coin", symbol: "OLD", uri: "https://example.com/old.json" }),
        [creator, mint],
      ),
    );
    const locked = c.send(
      [
        K.createSplitIx({ user: creator.publicKey, mint: mint.publicKey }),
        K.lockSplitIx({
          user: creator.publicKey,
          mint: mint.publicKey,
          rows: [
            { address: K.inboxPda(mint.publicKey), bps: 9_000 },
            { address: other, bps: 1_000 },
          ],
        }),
      ],
      [creator],
    );
    c.ok(locked);
    c.refused(c.send(K.openIx({ creator: creator.publicKey, mint: mint.publicKey, picks: MIDDLE }), [creator]), "OthersInSplit");
  }
});

test("SOL put into the vault's wrapped account by hand does not stop it", async () => {
  const c = new Chain();
  const coin = c.launch();
  const m = coin.mint;
  c.ok(c.work(m));
  const { whale } = await c.graduate(m);
  const wrapped = K.ata(coin.vault, K.WSOL, K.TOKEN);
  for (let i = 0; i < 21; i++) {
    c.ok(c.work(m));
    c.wait(216_000);
  }
  c.ok(c.work(m));
  const dip = () => {
    c.wait();
    c.ok(c.sell(whale, m, c.coins(whale.publicKey, m) / 30n));
    c.ok(c.send(transferIx(c.bot.publicKey, coin.inbox, SOL), [c.bot]));
    return c.ok(c.work(m)).did;
  };
  assert.ok(dip().spent > 0n && c.data(wrapped), "it traded in the pool");
  c.ok(c.send(transferIx(c.bot.publicKey, wrapped, SOL), [c.bot])); // not synced: the token program does not know yet
  const had = c.money(m);
  const d = dip();
  assert.ok(d.spent > 0n, `it still buys: ${K.WHY[d.why]}`);
  assert.equal(c.money(m) + d.spent + K.TIP - d.income, had + SOL, "the gift counts as money, and not against the trade");
  const b = c.book(m);
  assert.equal(b.cost, b.spent, "and the coins' cost is what was paid");
});

test("a vault with nothing but wrapped SOL waits instead of failing", async () => {
  const c = new Chain();
  const coin = c.launch();
  const m = coin.mint;
  const w = c.wallet(900n);
  await c.graduate(m);
  c.ok(c.work(m));
  const spare = c.balance(coin.vault) - c.rent(0);
  const wrapped = K.ata(coin.vault, K.WSOL, K.TOKEN);
  c.fund(coin.vault, -spare);
  c.ok(
    c.send(
      [
        K.makeAtaIx({ payer: c.bot.publicKey, owner: coin.vault, mint: K.WSOL, tokenProgram: K.TOKEN }),
        transferIx(c.bot.publicKey, wrapped, SOL),
        syncIx(wrapped),
      ],
      [c.bot],
    ),
  );
  c.wait(20);
  c.ok(c.buy(w, m, 20n * SOL));
  c.wait(20);
  c.ok(c.work(m));
  c.wait(20);
  c.ok(c.sell(w, m, c.coins(w.publicKey, m)));
  const r = c.ok(c.work(m)).did;
  assert.equal(r.spent, 0n);
});
