// Wrong accounts, unwanted gifts and a coin taken over: what a stranger can send, and what comes of it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Keypair, TransactionInstruction } from "@solana/web3.js";
import { Chain, SOL, transferIx, syncIx } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

/** A coin whose keeper has money and a dip in front of it. */
function dip(c, o) {
  const coin = c.launch(o);
  const w = c.wallet();
  c.ok(c.buy(w, coin.mint, 8n * SOL));
  c.ok(c.work(coin.mint));
  c.ok(c.send(transferIx(c.bot.publicKey, coin.inbox, 3n * SOL), [c.bot]));
  c.wait();
  c.ok(c.sell(w, coin.mint, c.coins(w.publicKey, coin.mint)));
  return { ...coin, w };
}
/** Three weeks without a trade: the mid comes to where the price is. */
const settle = (c, mint) => {
  for (let i = 0; i < 21; i++) {
    c.ok(c.work(mint));
    c.wait(216_000);
  }
  c.ok(c.work(mint));
  c.wait();
};
const sendTokens = (c, from, mint, to, amount) => {
  const a = Buffer.alloc(10);
  a[0] = 12;
  a.writeBigUInt64LE(amount, 1);
  a[9] = 6;
  return c.send(
    [
      K.makeAtaIx({ payer: from.publicKey, owner: to, mint }),
      new TransactionInstruction({
        programId: K.TOKEN_2022,
        keys: [
          { pubkey: K.ata(from.publicKey, mint), isSigner: false, isWritable: true },
          { pubkey: mint, isSigner: false, isWritable: false },
          { pubkey: K.ata(to, mint), isSigner: false, isWritable: true },
          { pubkey: from.publicKey, isSigner: true, isWritable: false },
        ],
        data: a,
      }),
    ],
    [from],
  );
};

for (const place of ["curve", "pool"]) {
  test(`no account of a call can be swapped for another (${place})`, async () => {
    const c = new Chain();
    const a = dip(c);
    const b = dip(c);
    if (place === "pool") {
      for (const x of [b, a]) {
        const { whale } = await c.graduate(x.mint);
        settle(c, x.mint);
        c.ok(c.sell(whale, x.mint, c.coins(whale.publicKey, x.mint) / 20n));
      }
    }
    assert.ok(Math.log(c.price(a.mint)) < c.book(a.mint).mid - 0.05, "there is a dip to buy");
    const good = c.workIx(a.mint);
    const others = c.workIx(b.mint);
    const stranger = c.wallet();
    const junk = Keypair.generate().publicKey;
    c.ok(c.send(K.makeAtaIx({ payer: stranger.publicKey, owner: stranger.publicKey, mint: a.mint }), [stranger]));
    const money = c.money(a.mint);
    let tried = 0;
    for (let i = 1; i < good.keys.length; i++) {
      for (const [what, pubkey] of [
        ["the other coin's", others.keys[i].pubkey],
        ["a stranger's wallet", stranger.publicKey],
        ["a stranger's coin account", K.ata(stranger.publicKey, a.mint)],
        ["an empty address", junk],
      ]) {
        if (pubkey.equals(good.keys[i].pubkey)) continue;
        const ix = c.workIx(a.mint);
        ix.keys[i] = { ...ix.keys[i], pubkey };
        const r = c.send(ix, [c.bot]);
        // pump.fun takes any of its own buyback recipients, and nothing else, in that one place
        assert.equal(r.ok, false, `account ${i} swapped for ${what}: it went through`);
        tried++;
      }
    }
    const short = c.workIx(a.mint);
    short.keys.pop();
    assert.equal(c.send(short, [c.bot]).ok, false, "one account short");
    const long = c.workIx(a.mint);
    long.keys.push({ pubkey: stranger.publicKey, isSigner: false, isWritable: true });
    assert.equal(c.send(long, [c.bot]).ok, false, "one account more");
    assert.equal(c.money(a.mint), money);
    const d = c.ok(c.work(a.mint)).did;
    assert.equal(d.why, 0, "and with the right ones it trades");
    console.log(`  ${tried} swaps refused, then bought for ${Number(d.spent) / 1e9} SOL in the ${place}`);
  });
}

test("a caller cannot sign for the vault or trade with somebody else's", () => {
  const c = new Chain();
  const a = dip(c);
  const b = dip(c);
  // coin a's book with coin b's vault as the buyer
  c.refused(
    c.send(K.workIx({ caller: c.bot.publicKey, mint: a.mint, trade: K.curveKeys({ user: b.vault, mint: a.mint, buyback: c.buyback }) }), [
      c.bot,
    ]),
    "BadAccounts",
  );
  c.refused(
    c.send(K.workIx({ caller: c.bot.publicKey, mint: a.mint, trade: K.curveKeys({ user: a.vault, mint: b.mint, buyback: c.buyback }) }), [
      c.bot,
    ]),
    "BadAccounts",
  );
  // the caller's own wallet as the buyer
  c.refused(
    c.send(
      K.workIx({ caller: c.bot.publicKey, mint: a.mint, trade: K.curveKeys({ user: c.bot.publicKey, mint: a.mint, buyback: c.buyback }) }),
      [c.bot],
    ),
    "BadAccounts",
  );
});

test("coins sent to a vault are burned, SOL sent to it is spent like the rest", () => {
  const c = new Chain();
  const a = dip(c);
  const friend = c.wallet();
  c.ok(c.work(a.mint));
  c.ok(c.buy(friend, a.mint, SOL));
  const gift = c.coins(friend.publicKey, a.mint);
  const held = c.book(a.mint).coins;
  c.ok(sendTokens(c, friend, a.mint, a.vault, gift));
  c.wait();
  const s0 = c.supply(a.mint);
  const d = c.ok(c.work(a.mint)).did;
  assert.equal(d.burned, gift);
  assert.equal(s0 - c.supply(a.mint), gift);
  assert.equal(c.coins(a.vault, a.mint), held + d.bought);
  const m0 = c.money(a.mint);
  c.ok(c.send(transferIx(friend.publicKey, a.vault, SOL), [friend]));
  assert.equal(c.money(a.mint), m0 + SOL);
  // even before it ever traded
  const fresh = c.launch();
  const g2 = c.wallet();
  c.ok(c.buy(g2, fresh.mint, SOL));
  const n = c.coins(g2.publicKey, fresh.mint);
  c.ok(sendTokens(c, g2, fresh.mint, fresh.vault, n));
  assert.equal(c.ok(c.work(fresh.mint)).did.burned, n);
});

test("money left at a keeper's future addresses does not block it", async () => {
  const c = new Chain();
  const creator = c.wallet();
  const mint = Keypair.generate();
  const who = c.wallet();
  const dust = [
    K.bookPda(mint.publicKey),
    K.inboxPda(mint.publicKey),
    K.vaultPda(mint.publicKey),
    K.curveVolumePda(K.vaultPda(mint.publicKey)),
    K.poolVolumePda(K.vaultPda(mint.publicKey)),
    K.sharingPda(mint.publicKey),
  ];
  c.ok(
    c.send(
      dust.map((d) => transferIx(who.publicKey, d, c.rent(0))),
      [who],
    ),
  );
  c.ok(
    c.send(
      K.launchIx({
        creator: creator.publicKey,
        mint: mint.publicKey,
        name: "Dusty",
        symbol: "DUST",
        uri: "https://example.com/d",
        keeperBps: 10_000,
        picks: [1, 1, 1, 1, 1, 1],
        buyback: c.buyback,
      }),
      [creator, mint],
    ),
  );
  const w = c.wallet();
  c.ok(c.buy(w, mint.publicKey, 8n * SOL));
  c.ok(c.work(mint.publicKey));
  c.ok(c.send(transferIx(c.bot.publicKey, K.inboxPda(mint.publicKey), 3n * SOL), [c.bot]));
  c.wait();
  c.ok(c.sell(w, mint.publicKey, c.coins(w.publicKey, mint.publicKey)));
  assert.equal(c.ok(c.work(mint.publicKey)).did.why, 0);
});

test("a coin pump.fun hands to somebody else: the keeper works on with what it has", () => {
  const c = new Chain();
  const a = dip(c);
  const at = K.sharingPda(a.mint);
  const d = c.data(at);
  Keypair.generate().publicKey.toBuffer().copy(d, 80);
  c.put(at, d, K.PUMP_FEES, c.balance(at));
  let r = c.ok(c.work(a.mint)).did;
  assert.equal(r.why, 0);
  assert.ok(r.spent > 0n);
  // the split's account gone altogether
  c.put(at, Buffer.alloc(0), K.SYSTEM, 0n);
  c.wait(8_000);
  r = c.ok(c.work(a.mint)).did;
  assert.ok(r.why === 0 || r.why === 2, K.WHY[r.why]);
});

test("wrapped SOL sent to a vault is spent in the pool", async () => {
  const c = new Chain();
  const a = dip(c);
  const { whale } = await c.graduate(a.mint);
  settle(c, a.mint);
  const w = K.ata(a.vault, K.WSOL, K.TOKEN);
  c.ok(
    c.send(
      [
        K.makeAtaIx({ payer: whale.publicKey, owner: a.vault, mint: K.WSOL, tokenProgram: K.TOKEN }),
        transferIx(whale.publicKey, w, SOL),
        syncIx(w),
      ],
      [whale],
    ),
  );
  c.ok(c.sell(whale, a.mint, c.coins(whale.publicKey, a.mint) / 20n));
  c.ok(c.send(transferIx(c.bot.publicKey, a.inbox, SOL), [c.bot]));
  const lamports = c.balance(a.vault);
  const d = c.ok(c.work(a.mint)).did;
  assert.ok(d.why === 0 && d.spent > 0n);
  assert.equal(c.wrapped(a.vault), SOL - d.spent, "the wrapped SOL goes first");
  assert.ok(c.balance(a.vault) > lamports);
});
