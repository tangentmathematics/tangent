// The crank: calls every coin's keeper when there is something to do. Anyone may run one. The program decides what
// happens; the crank only decides when a call is worth its network fee. For each coin, in this order:
//   1. creator fees are waiting: one transaction that has the keeper look first (so it sees the volume before the fees
//      are moved), moves the fees to everyone in the split, and has the keeper work again with its part;
//   2. the price moved: a call run without sending it, and sent when the keeper would trade;
//   3. enough volume or time went by, or the price moved far: a call that only moves the keeper's prices along;
//   4. the price is over the offer and nobody called for a while: a call that starts the wait a sale then needs.
//
//   node crank/crank.mjs                         only watches: says where each keeper bids, and what it would send
//   CRANK_KEY=wallet.json node crank/crank.mjs   sends; use a wallet that holds a little SOL and nothing else
//
// A keeper pays its caller 10,000 lamports for a call that traded, which is about the network fee. Calls that move fees
// or only look are paid by the caller, so running a crank keeps keepers alive and does not earn money.
import fs from "node:fs";
import { Keypair } from "@solana/web3.js";
import * as K from "../sdk/keeper.mjs";
import { accounts, allMints, build, deliver, readCoins, rent0, rpc, say, shareIxs, simulate, sleep, workIx } from "./chain.mjs";

const env = (name, or) => Number(process.env[name] ?? or);
const ROUND_MS = env("ROUND_MS", 2_000); // between two rounds over all coins
const LIST_EVERY = 15; // rounds between two looks for new coins
const SHARE_MIN = BigInt(env("SHARE_MIN", 10_000_000)); // lamports of fees worth moving
const SHARE_MS = env("SHARE_MS", 20_000); // between two payouts of one coin
const LOOK_TURNS = env("LOOK_TURNS", 0.1); // volume worth a look, in turns of the pool
const LOOK_MOVE = env("LOOK_MOVE", 0.1); // or a price this far (ln) from the one at the last call
const LOOK_MS = env("LOOK_MS", 30 * 60_000); // or this long since the last call
const ASK_MS = env("ASK_MS", 60_000); // between two tries for a coin that did not move
const HOUSE_MIN = BigInt(env("HOUSE_MIN", 50_000_000)); // lamports in the house pot worth moving
const MIN_SOL = env("MIN_SOL", 0.01); // the crank stops sending under this
const AT_ONCE = 8;
const [TRADED, RESTING] = [0, 2]; // the event's `why`
const AWAY = 225n; // engine/src/lib.rs: slots without a look after which a sale waits as it does after a fill
const WAIT_MS = 32_000; // a little more than that wait, 140 slots

const log = (what, more = {}) => console.log(JSON.stringify({ t: new Date().toISOString(), what, ...more }));
const wallet = process.env.CRANK_KEY
  ? Keypair.fromSecretKey(Uint8Array.from(JSON.parse(fs.readFileSync(process.env.CRANK_KEY, "utf8"))))
  : null;
const memory = new Map(); // what the crank remembers of a coin between rounds; nothing is lost when it restarts

/** Volume since the keeper last looked, in turns of the pool, as the program will count it. */
function turnsSince({ pool, curve, book, quote }) {
  const now = (pool ?? curve).creatorFees;
  const before = book.place === (pool ? 2 : 1) ? book.markCreator : 0n;
  const grown = now >= before ? now - before : now;
  return book.creatorBps ? (Number(grown) * 10_000) / book.creatorBps / Number(quote) : 0;
}

/** How far a quote is from the price. Both are natural logs. */
const away = (quote, price) => (quote - price > 5 ? "not selling" : `${((Math.exp(quote - price) - 1) * 100).toFixed(1)}%`);

async function send(what, mint, ixs, units) {
  if (!wallet) return log(`would send: ${what}`, { mint });
  const { tx, until } = await build(wallet.publicKey, ixs, units);
  tx.sign([wallet]);
  const r = await deliver(tx, until);
  log(r.ok ? what : `${what} failed`, { mint, sig: r.sig, why: r.why });
  return r.ok;
}

async function tend(coin) {
  const mint = String(coin.mint);
  const now = Date.now();
  const caller = wallet?.publicKey ?? coin.book.creator;
  if (!memory.has(mint)) memory.set(mint, { shared: 0, asked: 0, sent: now, price: "", woke: "", again: Infinity, at: null, why: null });
  const m = memory.get(mint);
  const work = await workIx(coin, caller);
  const ask = async (ixs) => {
    const r = await simulate((await build(caller, ixs, 1_400_000)).tx);
    if (!r.ok && r.why !== m.why) log("refused", { mint, why: r.why });
    m.why = r.why;
    return r;
  };
  // the price may move before the call lands, and a trade costs more than a look
  const units = (r) => Math.min(1_400_000, Math.ceil(r.units * 1.2) + (r.events.some((e) => e.why === TRADED) ? 20_000 : 200_000));

  if (coin.split?.active && coin.booked + coin.onTheWay >= SHARE_MIN && now - m.shared >= SHARE_MS) {
    m.shared = now;
    const all = [work, ...shareIxs(coin, caller), work];
    const r = await ask(all);
    if (r.ok) {
      m.sent = now;
      return send("fees shared", mint, all, units(r));
    }
  }

  const price = `${coin.base} ${coin.quote}`;
  if (m.price === price && coin.inbox < K.INTAKE_MIN && now - m.asked < ASK_MS && now < m.again) return;
  m.asked = now;
  m.again = Infinity;
  m.price = price;
  const r = await ask([work]);
  if (!r.ok) return;
  const did = r.events.findLast((e) => e.name === "Worked");
  const trades = did?.why === TRADED;
  if (!wallet && did && !trades)
    log("would wait", { mint, why: K.WHY[did.why], bid: away(did.bid, did.price), offer: away(did.offer, did.price) });
  m.at ??= did?.price;
  // the book's own best price as well, because this script forgets when it restarts
  const far =
    did && (Math.abs(did.price - m.at) >= LOOK_MOVE || (coin.book.coins > 0n && did.price - coin.book.top >= LOOK_MOVE));
  // once for each price: a keeper that still rests after the wait has no sale earned
  const wakes =
    did?.why === RESTING && did.price > did.offer && did.slot - coin.book.lookSlot > AWAY && m.woke !== price;
  // a keeper from before 30 December 2026 starts its slow price at the first call, and what it may spend grows from there
  const starts = coin.book.seen && coin.book.slow === 0;
  if (!trades && !far && !wakes && !starts && turnsSince(coin) < LOOK_TURNS && now - m.sent < LOOK_MS) return;
  m.sent = now;
  if (!(await send(trades ? "traded" : "looked", mint, [work], units(r)))) return;
  m.at = did?.price;
  if (wakes) {
    m.woke = price;
    m.again = now + WAIT_MS;
  }
}

/** The house's part of all fees can go to one place only: the keeper of the house coin. */
async function feedHouse() {
  const got = await accounts([K.configPda(), K.housePda()]);
  const config = got.get(String(K.configPda()));
  const pot = got.get(String(K.housePda()));
  if (!config || !pot) return;
  const { houseMint } = K.readConfig(config.data);
  if (houseMint.equals(K.SYSTEM) || BigInt(pot.lamports) - (await rent0()) < HOUSE_MIN) return;
  await send("house fed", String(houseMint), [K.feedHouseIx({ houseMint })], 60_000);
}

async function round(mints) {
  const queue = await readCoins(mints);
  const worker = async () => {
    for (let coin; (coin = queue.shift());) await tend(coin).catch((e) => log("error", { mint: String(coin.mint), why: say(e) }));
  };
  await Promise.all(Array.from({ length: AT_ONCE }, worker));
}

log(wallet ? "started" : "watching, nothing is sent (set CRANK_KEY to send)", {
  wallet: wallet && String(wallet.publicKey),
  program: String(K.PROGRAM_ID),
});
let mints = [];
for (let n = 0; ; n++) {
  const began = Date.now();
  try {
    if (n % LIST_EVERY === 0) {
      mints = await allMints();
      if (n === 0) log("coins with a keeper", { count: mints.length });
      const sol = wallet ? (await rpc("getBalance", [String(wallet.publicKey)])).value / 1e9 : Infinity;
      if (sol < MIN_SOL) {
        log("the crank's wallet needs SOL", { sol });
        await sleep(30_000);
        n = -1;
        continue;
      }
      await feedHouse();
    }
    await round(mints);
  } catch (e) {
    log("round failed", { why: say(e) });
  }
  await sleep(Math.max(100, ROUND_MS - (Date.now() - began)));
}
