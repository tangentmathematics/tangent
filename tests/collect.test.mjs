// pump.fun has instructions of its own that move a creator's fees, and anyone may call them. For a coin with a keeper
// the "creator" is the split's account, so a stranger could try to send its fees somewhere they are never shared from.
import { test } from "node:test";
import assert from "node:assert/strict";
import { TransactionInstruction, PublicKey } from "@solana/web3.js";
import { Chain, SOL } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

const m = (k, w = false, s = false) => ({ pubkey: new PublicKey(k), isWritable: w, isSigner: s });
const events = (p) => PublicKey.findProgramAddressSync([Buffer.from("__event_authority")], p)[0];
const wsol = (o) => K.ata(o, K.WSOL, K.TOKEN);
const make = (c, who, owner) => K.makeAtaIx({ payer: who.publicKey, owner, mint: K.WSOL, tokenProgram: K.TOKEN });
const collect = (creator) =>
  new TransactionInstruction({
    programId: K.PUMP,
    data: Buffer.from([20, 22, 86, 123, 198, 28, 219, 132]),
    keys: [m(creator, true), m(K.pumpCreatorVaultOf(creator), true), m(K.SYSTEM), m(events(K.PUMP)), m(K.PUMP)],
  });
const collect2 = (creator, quote = K.WSOL) => {
  const v = K.pumpCreatorVaultOf(creator);
  return new TransactionInstruction({
    programId: K.PUMP,
    data: Buffer.from([207, 17, 138, 242, 4, 34, 19, 56]),
    keys: [
      m(creator, true),
      m(wsol(creator), true),
      m(v, true),
      m(wsol(v), true),
      m(quote),
      m(K.TOKEN),
      m(K.ATA_PROGRAM),
      m(K.SYSTEM),
      m(events(K.PUMP)),
      m(K.PUMP),
    ],
  });
};
const collectPool = (creator, to) => {
  const v = K.ammCreatorVaultOf(creator);
  return new TransactionInstruction({
    programId: K.PUMP_AMM,
    data: Buffer.from([160, 57, 89, 42, 181, 139, 43, 66]),
    keys: [m(K.WSOL), m(K.TOKEN), m(creator), m(v), m(wsol(v), true), m(to, true), m(events(K.PUMP_AMM)), m(K.PUMP_AMM)],
  });
};

/** Everything of the split's fees that is anywhere on the way to being shared, and what ended up in the split's own account. */
const onTheWay = (c, mint) => {
  const s = K.sharingPda(mint);
  const p = K.pumpCreatorVaultOf(s);
  const a = K.ammCreatorVaultOf(s);
  return { way: c.balance(p) + c.wrapped(p) + c.wrapped(a), lost: c.balance(s) + c.wrapped(s) };
};

for (const where of ["curve", "pool"])
  test(`a stranger cannot move a split's fees out of the way: ${where}`, async () => {
    const c = new Chain();
    const coin = c.launch();
    const mint = coin.mint;
    const split = K.sharingPda(mint);
    const thief = c.wallet(500n);
    let whale = thief;
    if (where === "pool") ({ whale } = await c.graduate(mint));
    if (where === "pool") {
      c.ok(c.share(mint));
      c.wait();
      c.ok(c.sell(whale, mint, c.coins(whale.publicKey, mint) / 50n));
    } // the pool side has an account once somebody traded there
    c.ok(c.share(mint)); // pay out what is there, so that only new fees are looked at
    c.wait();
    c.ok(where === "pool" ? c.sell(whale, mint, c.coins(whale.publicKey, mint) / 5n) : c.buy(thief, mint, 30n * SOL));
    const pool = c.pool(mint);
    const payer = thief.publicKey;
    // sweep first, as a stranger may
    const sweeps = where === "pool" ? [K.sweepPoolIx({ payer, mint, pool })] : [K.sweepCurveIx({ payer, mint })];
    c.ok(c.send([make(c, thief, split), make(c, thief, payer), ...sweeps], [thief]));
    const before = onTheWay(c, mint);
    assert.ok(before.way > SOL / 100n, "there are fees to take");
    const tries = {
      collect: [collect(split)],
      "collect, new": [collect2(split)],
      "collect, old coin": [collect2(split, PublicKey.default)],
      "pool, to the thief": [collectPool(split, wsol(payer))],
      "pool, to the split": [collectPool(split, wsol(split))],
    };
    const got = {};
    for (const [name, ixs] of Object.entries(tries)) {
      const r = c.send(ixs, [thief]);
      const now = onTheWay(c, mint);
      got[name] =
        `${r.ok ? "went through" : (r.name ?? r.err)}, on the way ${Number(now.way) / 1e9}, in the split's account ${Number(now.lost - before.lost) / 1e9}`;
    }
    console.log(where, Number(before.way) / 1e9, got);
    const after = onTheWay(c, mint);
    assert.ok(after.way >= before.way, "nothing left the way");
    assert.equal(after.lost, before.lost);
    const inbox = c.balance(coin.inbox);
    c.ok(c.share(mint));
    assert.ok(c.balance(coin.inbox) > inbox, "and the keeper is paid");
  });
