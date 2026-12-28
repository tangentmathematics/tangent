// What the crank reads from the chain, and how it builds and sends transactions. No keys in here.
//   RPC_URL       the RPC to use; the public one by default, which is slow and often refuses
//   LOOKUP_TABLE  the table on mainnet with the accounts every coin shares; without it a payout does not fit in one transaction
//   PRIORITY      micro lamports a compute unit
import { AddressLookupTableAccount, ComputeBudgetProgram, PublicKey, TransactionMessage, VersionedTransaction } from "@solana/web3.js";
import * as K from "../sdk/keeper.mjs";

const RPC = process.env.RPC_URL ?? "https://api.mainnet-beta.solana.com";
const TABLE = process.env.LOOKUP_TABLE ?? "HJui8aCAQfuPTtphujPBJQL8Ny1GByhkTMN3YicQVFL7";
const PRIORITY = Number(process.env.PRIORITY ?? 20_000);

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** An error's text without the RPC address, which may carry a key. */
export const say = (e) =>
  String(e?.message ?? e)
    .replace(/https?:\/\/\S+/g, "(rpc)")
    .slice(0, 300);

// ---------------------------------------------------------------- reading

let id = 0;
/** One JSON RPC call, tried four times when the RPC is busy. */
export async function rpc(method, params) {
  for (let i = 0; ; i++) {
    try {
      const r = await fetch(RPC, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params }),
        signal: AbortSignal.timeout(20_000),
      });
      if (r.status === 429 || r.status >= 500) throw new Error(`rpc http ${r.status}`);
      const j = await r.json();
      if (j.error) throw Object.assign(new Error(`${method}: ${j.error.message}`), { final: true });
      return j.result;
    } catch (e) {
      if (e.final || i >= 3) throw e;
      await sleep(300 * 2 ** i);
    }
  }
}

/** Accounts by address: a Map of base58 to { data, lamports, owner }, without the ones that do not exist. */
export async function accounts(keys) {
  const list = [...new Set(keys.map(String))];
  const out = new Map();
  const parts = [];
  for (let i = 0; i < list.length; i += 100) parts.push(list.slice(i, i + 100));
  await Promise.all(
    parts.map(async (part) => {
      const { value } = await rpc("getMultipleAccounts", [part, { encoding: "base64", commitment: "confirmed" }]);
      value.forEach((a, i) => {
        if (a) out.set(part[i], { data: Buffer.from(a.data[0], "base64"), lamports: a.lamports, owner: a.owner });
      });
    }),
  );
  return out;
}

const once = (load) => {
  let p;
  return () =>
    (p ??= load().catch((e) => {
      p = undefined;
      throw e;
    }));
};
/** What an empty account must hold. */
export const rent0 = once(async () => BigInt(await rpc("getMinimumBalanceForRentExemption", [0])));
const buybacks = once(async () => K.buybackRecipients((await accounts([K.pumpGlobal])).get(String(K.pumpGlobal)).data));
const shared = once(async () => {
  if (!TABLE) return [];
  const a = (await accounts([TABLE])).get(TABLE);
  if (!a) throw new Error("the lookup table does not exist");
  return [new AddressLookupTableAccount({ key: new PublicKey(TABLE), state: AddressLookupTableAccount.deserialize(a.data) })];
});

/** The mints of every coin with a keeper, from the program's own accounts. */
export async function allMints() {
  const book = { memcmp: { offset: 0, encoding: "base64", bytes: K.BOOK_DISC.toString("base64") } };
  const list = await rpc("getProgramAccounts", [
    String(K.PROGRAM_ID),
    { encoding: "base64", commitment: "confirmed", dataSlice: { offset: 8, length: 32 }, filters: [book] },
  ]);
  return list.map((a) => new PublicKey(Buffer.from(a.account.data[0], "base64")));
}

/** The addresses that say how a coin stands. All of them come from its mint, so one call reads many coins. */
function coinKeys(mint) {
  const pool = K.poolPda(mint);
  const pumpFees = K.pumpCreatorVault(mint);
  const vault = K.vaultPda(mint);
  return {
    mint,
    pool,
    vault,
    pumpFees,
    book: K.bookPda(mint),
    curve: K.curvePda(mint),
    split: K.sharingPda(mint),
    inbox: K.inboxPda(mint),
    poolBase: K.ata(pool, mint),
    poolQuote: K.ata(pool, K.WSOL, K.TOKEN),
    pumpFeesWsol: K.ata(pumpFees, K.WSOL, K.TOKEN),
    ammFeesWsol: K.ata(K.ammCreatorVault(mint), K.WSOL, K.TOKEN),
  };
}

/** Coins as they stand now, without the ones that have no keeper. */
export async function readCoins(mints) {
  const keys = mints.map(coinKeys);
  const all = await accounts(keys.flatMap((k) => Object.values(k)));
  const rent = await rent0();
  const out = [];
  for (const k of keys) {
    const at = (name) => all.get(String(k[name]));
    const over = (name) => {
      const l = BigInt(at(name)?.lamports ?? 0);
      return l > rent ? l - rent : 0n;
    };
    if (!at("book") || !at("curve")) continue;
    const curve = K.readCurve(at("curve").data);
    const pool = at("pool") ? K.readPool(at("pool").data) : null;
    let { base, quote } = curve;
    if (pool) {
      // the pool of a coin on the older token program keeps its coins at another address
      const coins = at("poolBase") ?? (await accounts([pool.baseAccount])).get(String(pool.baseAccount));
      [base, quote] = [K.tokenAmount(coins.data), K.tokenAmount(at("poolQuote").data) + pool.virtualQuote];
    }
    out.push({
      mint: k.mint,
      curve,
      pool,
      base,
      quote,
      tokenProgram: new PublicKey(at("mint").owner),
      book: K.readBook(at("book").data),
      split: at("split") ? K.readSplit(at("split").data) : null,
      /** fees that reached the keeper and wait to be taken in */
      inbox: over("inbox"),
      /** creator fees booked where the coin trades, and those already on their way to the split */
      booked: curve.creatorFees + (pool?.creatorFees ?? 0n),
      onTheWay: over("pumpFees") + K.tokenAmount(at("pumpFeesWsol")?.data) + K.tokenAmount(at("ammFeesWsol")?.data),
      /** pump.fun makes the pool side's fee account at the first trade in the pool, not when the coin moves there */
      poolSide: Boolean(at("ammFeesWsol")),
    });
  }
  return out;
}

// ---------------------------------------------------------------- instructions for a coin

/** The keeper's one instruction: take fees in, then buy, sell, burn or wait. The program decides which. */
export async function workIx({ mint, tokenProgram, pool }, caller) {
  const list = await buybacks();
  const buyback = list[Math.floor(Math.random() * list.length)];
  const user = K.vaultPda(mint);
  const trade = pool ? K.poolKeys({ user, mint, pool, buyback, tokenProgram }) : K.curveKeys({ user, mint, buyback, tokenProgram });
  return K.workIx({ caller, mint, trade });
}

/** Moves what pump.fun holds for the coin to everyone in its split. Anyone may do this. */
export function shareIxs({ mint, pool, curve, split, poolSide }, payer) {
  const out = [];
  if (curve.creatorFees > 0n) out.push(K.sweepCurveIx({ payer, mint }));
  if (pool?.creatorFees > 0n) out.push(K.sweepPoolIx({ payer, mint, pool }));
  if (pool && (poolSide || pool.creatorFees > 0n)) out.push(K.poolToPumpIx({ payer, mint }));
  return [...out, K.distributeIx({ payer, mint, rows: split.rows })];
}

// ---------------------------------------------------------------- transactions

export async function build(payer, ixs, units) {
  const { value } = await rpc("getLatestBlockhash", [{ commitment: "confirmed" }]);
  const budget = [
    ComputeBudgetProgram.setComputeUnitLimit({ units }),
    ComputeBudgetProgram.setComputeUnitPrice({ microLamports: PRIORITY }),
  ];
  const message = new TransactionMessage({ payerKey: payer, recentBlockhash: value.blockhash, instructions: [...budget, ...ixs] });
  return { tx: new VersionedTransaction(message.compileToV0Message(await shared())), until: value.lastValidBlockHeight };
}

/** Runs a transaction without sending it: { ok, why, units, events }. */
export async function simulate(tx) {
  const wire = Buffer.from(tx.serialize()).toString("base64");
  const { value: v } = await rpc("simulateTransaction", [
    wire,
    { encoding: "base64", sigVerify: false, replaceRecentBlockhash: true, commitment: "confirmed", innerInstructions: true },
  ]);
  if (v.err) {
    const logs = v.logs ?? [];
    const ours = logs.find((l) => l.includes("Error Message:"))?.split("Error Message: ")[1];
    return {
      ok: false,
      why: ours ?? logs.findLast((l) => l.includes("failed:")) ?? JSON.stringify(v.err),
      units: v.unitsConsumed ?? 0,
      events: [],
    };
  }
  const calls = (v.innerInstructions ?? []).flatMap((g) => g.instructions).filter((i) => i.data);
  return { ok: true, why: null, units: v.unitsConsumed, events: calls.map((i) => K.readEvent(unb58(i.data))).filter(Boolean) };
}

/** Sends a signed transaction and waits until it is confirmed, failed, or can no longer land. */
export async function deliver(tx, until) {
  const wire = Buffer.from(tx.serialize()).toString("base64");
  const sig = b58(tx.signatures[0]);
  const send = () => rpc("sendTransaction", [wire, { encoding: "base64", skipPreflight: true, maxRetries: 0 }]);
  await send();
  for (let i = 0; ; i++) {
    await sleep(500);
    const s = (await rpc("getSignatureStatuses", [[sig]])).value[0];
    if (s?.err) return { sig, ok: false, why: JSON.stringify(s.err) };
    if (s && s.confirmationStatus !== "processed") return { sig, ok: true };
    if (i % 4 === 3) {
      if ((await rpc("getBlockHeight", [{ commitment: "confirmed" }])) > until) return { sig, ok: false, why: "it did not land in time" };
      await send().catch(() => {});
    }
  }
}

// ---------------------------------------------------------------- base58

const B58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
function unb58(text) {
  let n = 0n;
  for (const c of text) n = n * 58n + BigInt(B58.indexOf(c));
  const out = [];
  for (; n > 0n; n >>= 8n) out.unshift(Number(n & 255n));
  return Buffer.from([...Array(text.match(/^1*/)[0].length).fill(0), ...out]);
}
function b58(bytes) {
  let n = 0n;
  let out = "";
  for (const b of bytes) n = (n << 8n) | BigInt(b);
  for (; n > 0n; n /= 58n) out = B58[Number(n % 58n)] + out;
  for (const b of bytes) {
    if (b) break;
    out = "1" + out;
  }
  return out;
}
