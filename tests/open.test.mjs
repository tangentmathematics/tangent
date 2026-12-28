// Who may open a keeper, and for which coins.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Keypair } from "@solana/web3.js";
import { Chain, SOL, MIDDLE } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

/** A coin made on pump.fun without us, with `flags` for mayhem, cashback and holder rewards. */
function plain(c, { flags = [0, 0, 0] } = {}) {
  const creator = c.wallet(300n);
  const mint = Keypair.generate();
  c.ok(
    c.send(
      K.createIx({
        user: creator.publicKey,
        mint: mint.publicKey,
        name: "Old Coin",
        symbol: "OLD",
        uri: "https://example.com/old.json",
        flags,
      }),
      [creator, mint],
    ),
  );
  return c.coin(mint.publicKey, creator);
}
const rows = (coin, bps) => [
  { address: coin.inbox, bps },
  ...(bps < 10_000 ? [{ address: coin.creator.publicKey, bps: 10_000 - bps }] : []),
];
const lock = (c, coin, bps, more = []) =>
  c.send(
    [
      K.createSplitIx({ user: coin.creator.publicKey, mint: coin.mint, pool: c.pool(coin.mint) ? K.poolPda(coin.mint) : null }),
      K.lockSplitIx({ user: coin.creator.publicKey, mint: coin.mint, rows: rows(coin, bps) }),
      ...more,
    ],
    [coin.creator],
  );
const open = (coin, picks = MIDDLE, by = coin.creator) => K.openIx({ creator: by.publicKey, mint: coin.mint, picks });

test("a coin that already trades can get a keeper, in one transaction", () => {
  const c = new Chain();
  const coin = plain(c);
  const w = c.wallet();
  c.ok(c.buy(w, coin.mint, 5n * SOL));
  // pump.fun wants the fees booked so far paid out before the split
  const sweep = K.sweepCurveIx({ payer: coin.creator.publicKey, mint: coin.mint });
  sweep.keys[9].pubkey = K.pumpCreatorVaultOf(coin.creator.publicKey);
  sweep.keys[10].pubkey = K.ata(sweep.keys[9].pubkey, K.WSOL, K.TOKEN);
  const r = c.ok(
    c.send(
      [
        sweep,
        K.createSplitIx({ user: coin.creator.publicKey, mint: coin.mint }),
        K.lockSplitIx({ user: coin.creator.publicKey, mint: coin.mint, rows: rows(coin, 5_000) }),
        open(coin),
      ],
      [coin.creator],
    ),
  );
  console.log(`  opening for an existing coin: ${r.bytes} bytes, ${r.units} CU`);
  assert.equal(c.book(coin.mint).number, 1);
  const first = c.ok(c.work(coin.mint)).did;
  assert.equal(first.volume, 0n, "what traded before does not count");
});

test("and so can one that graduated, before or after its split was locked", async () => {
  const c = new Chain();
  const a = plain(c);
  c.ok(lock(c, a, 10_000));
  await c.graduate(a.mint);
  c.ok(c.send(open(a), [a.creator]));
  assert.equal(c.ok(c.work(a.mint)).did.place, 2);
});

test("only the coin's own creator, only with a locked split, only with enough of the fees", () => {
  const c = new Chain({ minShareBps: 2_500 });
  const coin = plain(c);
  const stranger = c.wallet();
  c.refused(c.send(open(coin), [coin.creator]), "BadSplit", "no split yet");
  c.ok(c.send(K.createSplitIx({ user: coin.creator.publicKey, mint: coin.mint }), [coin.creator]));
  c.refused(c.send(open(coin), [coin.creator]), "SplitNotLocked", "an unlocked split");
  c.ok(c.send(K.lockSplitIx({ user: coin.creator.publicKey, mint: coin.mint, rows: rows(coin, 2_500) }), [coin.creator]));
  c.refused(c.send(open(coin, MIDDLE, stranger), [stranger]), "NotCreator", "somebody else picks");
  for (const bad of [
    [3, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 255],
  ])
    c.refused(c.send(open(coin, bad), [coin.creator]), "BadPicks");
  c.ok(c.send(open(coin, [2, 2, 2, 2, 2, 2]), [coin.creator]));
  c.refused(c.send(open(coin, [0, 0, 0, 0, 0, 0]), [coin.creator]), "already in use", "a second time, with other picks");
  assert.deepEqual(c.book(coin.mint).picks, [2, 2, 2, 2, 2, 2]);

  const low = plain(c);
  c.ok(lock(c, low, 2_499));
  c.refused(c.send(open(low), [low.creator]), "ShareTooLow");
  const none = plain(c);
  c.ok(
    c.send(
      [
        K.createSplitIx({ user: none.creator.publicKey, mint: none.mint }),
        K.lockSplitIx({ user: none.creator.publicKey, mint: none.mint, rows: [{ address: none.creator.publicKey, bps: 10_000 }] }),
      ],
      [none.creator],
    ),
  );
  c.refused(c.send(open(none), [none.creator]), "ShareTooLow", "a split without the keeper in it");
  // another coin's accounts
  const other = c.launch();
  for (const [i, at] of [
    [4, K.curvePda(other.mint)],
    [6, K.sharingPda(other.mint)],
  ]) {
    const ix = open(low);
    ix.keys[i].pubkey = at;
    assert.equal(c.send(ix, [low.creator]).ok, false, `account ${i} of another coin`);
  }
});

test("not for coins whose creator fees go to somebody else", () => {
  const c = new Chain();
  for (const [name, flags] of [
    ["cashback", [0, 1, 0]],
    ["holder rewards", [0, 0, 1]],
    ["mayhem", [1, 0, 0]],
  ]) {
    const creator = c.wallet(300n);
    const mint = Keypair.generate();
    const made = c.send(
      K.createIx({ user: creator.publicKey, mint: mint.publicKey, name, symbol: "X", uri: "https://example.com/x.json", flags }),
      [creator, mint],
    );
    if (!made.ok) {
      console.log(`  pump.fun itself refuses a ${name} coin made this way: ${String(made.name).slice(0, 60)}`);
      continue;
    }
    const coin = c.coin(mint.publicKey, creator);
    const l = lock(c, coin, 10_000);
    const r = c.send(open(coin), [creator]);
    assert.equal(r.ok, false, name);
    console.log(`  ${name}: ${l.ok ? "" : "no split possible, and "}${r.name}`);
  }
  // the flag alone is enough, whatever else is right with the coin
  for (const [at, name] of [
    [81, "FeesGoElsewhere"],
    [82, "FeesGoElsewhere"],
    [124, "FeesGoElsewhere"],
    [123, "FeeCanChange"],
  ]) {
    const coin = plain(c);
    c.ok(lock(c, coin, 10_000));
    const d = c.data(K.curvePda(coin.mint));
    d[at] = 1;
    c.put(K.curvePda(coin.mint), d, K.PUMP, c.balance(K.curvePda(coin.mint)));
    c.refused(c.send(open(coin), [coin.creator]), name, `curve byte ${at}`);
  }
});

test("a launch refuses bad picks, a small share, and a second use of its mint", () => {
  const c = new Chain();
  const creator = c.wallet();
  const go = (o, mint = Keypair.generate()) =>
    c.send(
      K.launchIx({
        creator: creator.publicKey,
        mint: mint.publicKey,
        name: "A",
        symbol: "A",
        uri: "https://example.com/a",
        keeperBps: 10_000,
        picks: MIDDLE,
        buyback: c.buyback,
        ...o,
      }),
      [creator, mint],
    );
  c.refused(go({ picks: [0, 0, 3, 0, 0, 0] }), "BadPicks");
  c.refused(go({ keeperBps: 2_400 }), "ShareTooLow");
  c.refused(go({ keeperBps: 10_001 }), "BadSetting");
  const mint = Keypair.generate();
  c.ok(go({}, mint));
  assert.equal(go({}, mint).ok, false);
  assert.equal(c.config().opened, 1);
  // the longest a coin's words can be
  const r = c.ok(go({ name: "N".repeat(32), symbol: "S".repeat(10), uri: "https://example.com/" + "u".repeat(60), buy: SOL }));
  console.log(`  a launch with the longest words: ${r.bytes} bytes, ${r.units} CU`);
  assert.ok(r.bytes <= 1_232);
});

test("what a creator pays beside the first buy", () => {
  const c = new Chain();
  const spent = (who, before) => Number(before - c.balance(who.publicKey)) / 1e9;
  const a = c.wallet();
  const b = c.wallet();
  const d = c.wallet();
  let had = c.balance(a.publicKey);
  c.launch({ creator: a });
  const bare = spent(a, had);
  had = c.balance(b.publicKey);
  c.launch({ creator: b, buy: SOL });
  const bought = spent(b, had) - 1;
  const mint = Keypair.generate();
  c.ok(
    c.send(K.createIx({ user: d.publicKey, mint: mint.publicKey, name: "Old Coin", symbol: "OLD", uri: "https://example.com/old.json" }), [
      d,
      mint,
    ]),
  );
  had = c.balance(d.publicKey);
  c.ok(
    c.send(
      [
        K.createSplitIx({ user: d.publicKey, mint: mint.publicKey }),
        K.lockSplitIx({
          user: d.publicKey,
          mint: mint.publicKey,
          rows: [
            { address: K.inboxPda(mint.publicKey), bps: 5_000 },
            { address: d.publicKey, bps: 5_000 },
          ],
        }),
        K.openIx({ creator: d.publicKey, mint: mint.publicKey, picks: MIDDLE }),
      ],
      [d],
    ),
  );
  const opened = spent(d, had);
  console.log(`  a launch ${bare.toFixed(5)} SOL, with a first buy ${bought.toFixed(5)}, a keeper for an old coin ${opened.toFixed(5)}`);
  assert.ok(bare < 0.03 && bought < 0.03 && opened < 0.015);
});
