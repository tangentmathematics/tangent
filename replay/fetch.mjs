// Fetches the minute candles the replay runs on, from GeckoTerminal's public API.
//   node replay/fetch.mjs                  the 24 coins of coins.csv, the same minutes we used, into replay/data
//   node replay/fetch.mjs POOL [POOL ...]  the last 1,000 minutes of any other pump.fun pool, into replay/other
// The public API is slow on purpose, so 24 coins take about four minutes. Files that are there already are kept.
//
// How coins.csv was made, on 27 December 2026: pools from GeckoTerminal's trending list and PumpSwap's most traded list,
// with $8,000 to $1,000,000 in the pool, a market cap of $20,000 to $60,000,000, and a market cap under 400 times the
// pool (above that it is mostly wash trading). So these are coins people traded that day, not a random sample.
import fs from "node:fs";
import path from "node:path";

const API = "https://api.geckoterminal.com/api/v2/networks/solana/pools";
const PAUSE_MS = 9_000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function get(url) {
  for (let i = 0; i < 6; i++) {
    const r = await fetch(API + url, { headers: { accept: "application/json" } });
    if (r.ok) return (await r.json()).data;
    if (r.status !== 429) throw new Error(`${r.status} ${url}`);
    await sleep(20_000);
  }
  throw new Error(`rate limited: ${url}`);
}

const others = process.argv.slice(2);
const DIR = path.join(import.meta.dirname, others.length ? "other" : "data");
const [, ...list] = fs
  .readFileSync(path.join(import.meta.dirname, "coins.csv"), "utf8")
  .trim()
  .split("\n");
const coins = others.length
  ? others.map((pool) => ({ pool }))
  : list
      .map((l) => l.split(","))
      .map(([pool, name, sol, reserve, cap, first, last, candles]) => ({ pool, name, sol, reserve, cap, first, last, candles }));

fs.mkdirSync(DIR, { recursive: true });
for (const c of coins) {
  const file = path.join(DIR, `${c.pool}.csv`);
  if (fs.existsSync(file)) continue;
  if (!c.name) {
    const a = (await get(`/${c.pool}`)).attributes;
    Object.assign(c, { name: a.name.replaceAll(",", " "), sol: a.quote_token_price_usd, reserve: a.reserve_in_usd, cap: a.fdv_usd });
    await sleep(PAUSE_MS);
  }
  const until = c.last ? `&before_timestamp=${Number(c.last) + 1}` : "";
  const rows = (await get(`/${c.pool}/ohlcv/minute?aggregate=1&limit=1000&currency=usd${until}`)).attributes.ohlcv_list.reverse();
  const same = c.last ? rows.filter(([t]) => t >= Number(c.first) && t <= Number(c.last)) : rows;
  // the first line: name, dollars for a SOL, dollars in the pool, market cap in dollars, all at the last candle
  fs.writeFileSync(file, [[c.name, c.sol, c.reserve, c.cap].join(","), ...same.map((r) => r.join(","))].join("\n"));
  console.log(`${c.name}: ${same.length} candles${c.candles && Number(c.candles) !== same.length ? `, ${c.candles} expected` : ""}`);
  await sleep(PAUSE_MS);
}
