// Runs the real keeper.so in LiteSVM beside pump.fun's real programs and accounts, dumped from mainnet, with a clock the
// tests move.
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { LiteSVM, Rent } from "litesvm";
import { getTransactionDecoder } from "@solana/kit";
import {
  AddressLookupTableAccount,
  ComputeBudgetProgram,
  Keypair,
  PublicKey,
  SystemProgram,
  TransactionInstruction,
  TransactionMessage,
  VersionedTransaction,
} from "@solana/web3.js";
import * as K from "../sdk/keeper.mjs";

const require = createRequire(import.meta.url);
const ROOT = path.join(import.meta.dirname, "..");
export const PROGRAM = process.env.KEEPER_SO ?? path.join(ROOT, "target/deploy/keeper.so"); // build.sh makes it
const FIX = process.env.KEEPER_FIX ?? path.join(ROOT, "fixtures/pump"); // fixtures/fetch.mjs fills it
export const ENGINE = path.join(ROOT, "engine/src/lib.rs");
export const SOL = K.SOL;
const LOADER = K.LOADER_V3.toBase58();
const SYSTEM = K.SYSTEM.toBase58();
const ALT_PROGRAM = "AddressLookupTab1e1111111111111111111111111";
const decoder = getTransactionDecoder();
const b58 = (k) => (typeof k === "string" ? k : new PublicKey(k).toBase58());
export const MIDDLE = [1, 1, 1, 1, 1, 1];
export const transferIx = (from, to, lamports) =>
  SystemProgram.transfer({ fromPubkey: new PublicKey(from), toPubkey: new PublicKey(to), lamports: BigInt(lamports) });

/** A small seeded random source, so a failing run can be repeated. */
export const random = (seed) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

export class Chain {
  constructor({ init = true, houseBps = 1000, minShareBps = 2500 } = {}) {
    this.svm = new LiteSVM().withLogBytesLimit(200_000n);
    // what mainnet asked for an account on 27 December 2026: 2,575 lamports a byte, where LiteSVM still has 6,960
    this.svm.setRent(new Rent(BigInt(process.env.RENT ?? 2_575), 1, 50));
    this.admin = Keypair.generate();
    for (const f of fs.readdirSync(FIX)) if (f.endsWith(".so")) this.svm.addProgramFromFile(f.slice(0, -3), path.join(FIX, f));
    for (const f of fs.readdirSync(FIX)) {
      if (!f.endsWith(".json")) continue;
      const j = JSON.parse(fs.readFileSync(path.join(FIX, f), "utf8"));
      if (!j.account) continue;
      this.put(j.pubkey, Buffer.from(j.account.data[0], "base64"), j.account.owner, BigInt(j.account.lamports));
    }
    // our program as the upgradeable loader lays it out, with the admin as its upgrade authority
    const elf = fs.readFileSync(PROGRAM);
    const head = Buffer.alloc(45);
    head.writeUInt32LE(3, 0);
    head.writeBigUInt64LE(1n, 4);
    head[12] = 1;
    this.admin.publicKey.toBuffer().copy(head, 13);
    this.put(K.programDataPda(), Buffer.concat([head, elf]), LOADER, 10n * SOL);
    const program = Buffer.alloc(36);
    program.writeUInt32LE(2, 0);
    K.programDataPda().toBuffer().copy(program, 4);
    this.put(K.PROGRAM_ID, program, LOADER, 10n * SOL, true);
    this.svm.warpToSlot(1_000n);
    const c = this.svm.getClock();
    c.unixTimestamp = 1_800_000_000n;
    this.svm.setClock(c);
    this.fund(this.admin.publicKey, 1_000n * SOL);
    this.bot = this.wallet(1_000n);
    this.buyback = K.buybackRecipients(this.data(K.pumpGlobal))[0];
    this.shared = this.table(K.sharedKeys([this.buyback]));
    this.ok(this.send(K.makeAtaIx({ payer: this.bot.publicKey, owner: this.buyback, mint: K.WSOL, tokenProgram: K.TOKEN }), [this.bot]));
    if (init) this.ok(this.send(K.initIx({ admin: this.admin.publicKey, houseBps, minShareBps }), [this.admin]));
  }

  put(address, data, owner, lamports, executable = false) {
    this.svm.setAccount({ address: b58(address), data, executable, lamports, programAddress: b58(owner), space: BigInt(data.length) });
  }
  fund(address, lamports) {
    const a = this.svm.getAccount(b58(address));
    this.put(
      address,
      a.exists ? a.data : new Uint8Array(0),
      a.exists ? a.programAddress : SYSTEM,
      (a.exists ? a.lamports : 0n) + BigInt(lamports),
      a.exists ? a.executable : false,
    );
  }
  wallet(sol = 100n) {
    const k = Keypair.generate();
    this.fund(k.publicKey, BigInt(sol) * SOL);
    return k;
  }

  slot() {
    return this.svm.getClock().slot;
  }
  /** `n` slots pass (0.4 seconds each). */
  wait(n = 3) {
    const c = this.svm.getClock();
    this.svm.warpToSlot(c.slot + BigInt(n));
    const d = this.svm.getClock();
    d.unixTimestamp = c.unixTimestamp + (BigInt(n) * 2n) / 5n;
    this.svm.setClock(d);
  }

  data(address) {
    const a = this.svm.getAccount(b58(address));
    return a.exists ? Buffer.from(a.data) : null;
  }
  balance(address) {
    return this.svm.getBalance(b58(address)) ?? 0n;
  }
  rent(space = 0) {
    return this.svm.minimumBalanceForRentExemption(BigInt(space));
  }
  tokens(address) {
    return K.tokenAmount(this.data(address));
  }
  coins(owner, mint) {
    return this.tokens(K.ata(owner, mint));
  }
  wrapped(owner) {
    return this.tokens(K.ata(owner, K.WSOL, K.TOKEN));
  }
  supply(mint) {
    return K.mintSupply(this.data(mint));
  }
  config() {
    return K.readConfig(this.data(K.configPda()));
  }
  book(mint) {
    return K.readBook(this.data(K.bookPda(mint)));
  }
  curve(mint) {
    return K.readCurve(this.data(K.curvePda(mint)));
  }
  pool(mint) {
    const d = this.data(K.poolPda(mint));
    return d ? K.readPool(d) : null;
  }
  split(mint) {
    return K.readSplit(this.data(K.sharingPda(mint)));
  }
  /** lamports per base unit where the coin trades now */
  price(mint) {
    const p = this.pool(mint);
    if (p) return Number(this.tokens(p.quoteAccount) + p.virtualQuote) / Number(this.tokens(p.baseAccount));
    const c = this.curve(mint);
    return Number(c.quote) / Number(c.base);
  }

  table(addresses) {
    const key = Keypair.generate().publicKey;
    const meta = Buffer.alloc(56);
    meta.writeUInt32LE(1, 0);
    meta.writeBigUInt64LE(0xffffffffffffffffn, 4);
    meta[21] = 1;
    this.admin.publicKey.toBuffer().copy(meta, 22);
    const list = [...new Set(addresses.map(b58))].map((a) => new PublicKey(a));
    const data = Buffer.concat([meta, ...list.map((a) => a.toBuffer())]);
    this.put(key, data, ALT_PROGRAM, this.rent(data.length));
    return new AddressLookupTableAccount({
      key,
      state: {
        deactivationSlot: 0xffffffffffffffffn,
        lastExtendedSlot: 0,
        lastExtendedSlotStartIndex: 0,
        authority: this.admin.publicKey,
        addresses: list,
      },
    });
  }

  /** One transaction; the first signer pays. Uses the shared lookup table and any others given. */
  send(ixs, signers, { units = 1_400_000, tables = [] } = {}) {
    this.svm.expireBlockhash();
    const alts = [this.shared, ...tables].filter(Boolean);
    const message = new TransactionMessage({
      payerKey: signers[0].publicKey,
      recentBlockhash: this.svm.latestBlockhash(),
      instructions: [ComputeBudgetProgram.setComputeUnitLimit({ units }), ...[ixs].flat()],
    }).compileToV0Message(alts);
    const tx = new VersionedTransaction(message);
    tx.sign(signers);
    const wire = tx.serialize();
    const res = this.svm.sendTransaction(decoder.decode(wire));
    const failed = typeof res.err === "function";
    const meta = failed ? res.meta() : res;
    const logs = meta.logs();
    const line = logs.find((l) => l.includes("Error Code:"));
    return {
      ok: !failed,
      logs,
      bytes: wire.length,
      units: Number(meta.computeUnitsConsumed()),
      err: failed ? res.toString() : null,
      name: failed ? (line ? line.match(/Error Code: (\w+)/)[1] : (logs.find((l) => l.includes("failed:")) ?? res.toString())) : null,
      events: failed
        ? []
        : meta
            .innerInstructions()
            .flat()
            .map((i) => K.readEvent(i.instruction().data()))
            .filter(Boolean),
    };
  }
  ok(r) {
    if (!r.ok) throw new Error(`expected success, got ${r.name}: ${r.err}\n${r.logs.join("\n")}`);
    return r;
  }
  refused(r, name, label = name) {
    assert.equal(r.ok, false, `${label}: it went through`);
    if (r.name !== name && !r.logs.some((l) => l.includes(name)))
      throw new Error(`${label}: expected ${name}, got ${r.name}\n${r.logs.slice(-14).join("\n")}`);
    return r;
  }

  /** A coin with a keeper, launched in one transaction: { mint, creator, vault, inbox, r }. */
  launch({
    picks = MIDDLE,
    keeperBps = 10_000,
    buy = 0n,
    creator = this.wallet(),
    name = "Test Coin",
    symbol = "TEST",
    uri = "https://example.com/coin/0123456789abcdef.json",
  } = {}) {
    const mint = Keypair.generate();
    const r = this.ok(
      this.send(
        K.launchIx({ creator: creator.publicKey, mint: mint.publicKey, name, symbol, uri, keeperBps, picks, buy, buyback: this.buyback }),
        [creator, mint],
      ),
    );
    return this.coin(mint.publicKey, creator, r);
  }
  coin(mint, creator, r = null) {
    return { mint, creator, vault: K.vaultPda(mint), inbox: K.inboxPda(mint), r };
  }
  /** What a user's trade needs: where the coin trades and through which accounts. */
  keys(user, mint) {
    const pool = this.pool(mint);
    return pool ? K.poolKeys({ user, mint, pool, buyback: this.buyback }) : K.curveKeys({ user, mint, buyback: this.buyback });
  }
  buy(who, mint, lamports, { partial = false } = {}) {
    const user = who.publicKey;
    const pool = this.pool(mint);
    const make = K.makeAtaIx({ payer: user, owner: user, mint });
    if (!pool) return this.send([make, K.curveBuyIx({ user, mint, buyback: this.buyback, spend: lamports, partial })], [who]);
    const w = K.ata(user, K.WSOL, K.TOKEN);
    return this.send(
      [
        make,
        K.makeAtaIx({ payer: user, owner: user, mint: K.WSOL, tokenProgram: K.TOKEN }),
        transferIx(user, w, lamports),
        syncIx(w),
        K.poolBuyIx({ user, mint, pool, buyback: this.buyback, spend: lamports }),
      ],
      [who],
    );
  }
  sell(who, mint, amount) {
    const user = who.publicKey;
    const pool = this.pool(mint);
    if (!pool) return this.send(K.curveSellIx({ user, mint, buyback: this.buyback, amount }), [who]);
    return this.send(
      [
        K.makeAtaIx({ payer: user, owner: user, mint: K.WSOL, tokenProgram: K.TOKEN }),
        K.poolSellIx({ user, mint, pool, buyback: this.buyback, amount }),
      ],
      [who],
    );
  }
  /** Moves what pump.fun holds for the coin's split to the people in it. */
  share(mint) {
    const payer = this.bot.publicKey;
    const pool = this.pool(mint);
    const rows = this.split(mint).rows;
    const out = [];
    if (this.curve(mint).creatorFees > 0n) out.push(K.sweepCurveIx({ payer, mint }));
    if (pool) {
      if (pool.creatorFees > 0n) out.push(K.sweepPoolIx({ payer, mint, pool }));
      if (pool.creatorFees > 0n || this.data(K.ata(K.ammCreatorVault(mint), K.WSOL, K.TOKEN))) out.push(K.poolToPumpIx({ payer, mint }));
    } // no account there before the first trade in the pool
    return this.send([...out, K.distributeIx({ payer, mint, rows })], [this.bot]);
  }
  workIx(mint, { caller = this.bot, trade = null } = {}) {
    return K.workIx({ caller: caller.publicKey, mint, trade: trade ?? this.keys(K.vaultPda(mint), mint) });
  }
  work(mint, o = {}) {
    const r = this.send(this.workIx(mint, o), [o.caller ?? this.bot]);
    r.did = r.events.find((e) => e.name === "Worked");
    return r;
  }
  /** The vault's money as the program counts it, wrapped SOL included. */
  money(mint) {
    const v = K.vaultPda(mint);
    return this.balance(v) - this.rent(0) + this.wrapped(v);
  }

  /** Somebody buys the rest of the curve, and anybody opens the pool. */
  async graduate(mint) {
    const whale = this.wallet(500n);
    this.ok(this.buy(whale, mint, 200n * SOL, { partial: true }));
    assert.ok(this.curve(mint).complete);
    const midway = this.work(mint);
    this.wait(5);
    const pump = require("@pump-fun/pump-sdk");
    const W = require("@solana/web3.js");
    const k = (x) => new W.PublicKey(b58(x));
    const g = pump.PUMP_SDK.decodeGlobal({ data: this.data(K.pumpGlobal) });
    const mig = await pump.PUMP_SDK.migrateV2Instruction({
      withdrawAuthority: g.withdrawAuthority,
      mint: k(mint),
      user: k(this.bot.publicKey),
      quoteMint: k(K.WSOL),
      baseTokenProgram: k(K.TOKEN_2022),
      quoteTokenProgram: k(K.TOKEN),
    });
    const ix = new TransactionInstruction({
      programId: new PublicKey(b58(mig.programId)),
      keys: mig.keys.map((x) => ({ pubkey: new PublicKey(b58(x.pubkey)), isSigner: x.isSigner, isWritable: x.isWritable })),
      data: Buffer.from(mig.data),
    });
    this.ok(this.send(ix, [this.bot], { tables: [this.table(ix.keys.map((x) => x.pubkey))] }));
    assert.ok(this.pool(mint), "the pool is open");
    return { whale, midway };
  }
}
export const syncIx = (account) =>
  new TransactionInstruction({
    programId: K.TOKEN,
    keys: [{ pubkey: account, isSigner: false, isWritable: true }],
    data: Buffer.from([17]),
  });
