// Copies from mainnet what the tests run against: pump.fun's real programs and every pump.fun account the tests touch.
// Reads only, sends nothing. Takes about 25 MB.
//   node fixtures/fetch.mjs            into fixtures/pump; RPC_URL picks another RPC than the public one
// Every address comes from pump.fun's own SDKs, by building one of each instruction and noting its accounts.
import fs from "node:fs";
import path from "node:path";
import { zstdDecompressSync } from "node:zlib";
import { createRequire } from "node:module";
// the SDK's ESM build does not load in Node 24, so everything here comes from the CommonJS side
const require = createRequire(import.meta.url);
const { Connection, Keypair, PublicKey } = require("@solana/web3.js");
const {
  ASSOCIATED_TOKEN_PROGRAM_ID,
  NATIVE_MINT,
  TOKEN_2022_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  getAssociatedTokenAddressSync,
} = require("@solana/spl-token");
const pump = require("@pump-fun/pump-sdk");
const amm = require("@pump-fun/pump-swap-sdk");
const BN = require("bn.js");

const RPC = process.env.RPC_URL ?? "https://api.mainnet-beta.solana.com";
const OUT = path.join(import.meta.dirname, "pump");
const LOADER_V3 = "BPFLoaderUpgradeab1e11111111111111111111111";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** One account, whatever its size: { owner, data }. */
async function account(address) {
  for (let i = 0; ; i++) {
    const body = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "getAccountInfo", params: [address, { encoding: "base64+zstd" }] });
    const r = await fetch(RPC, { method: "POST", headers: { "content-type": "application/json" }, body });
    if (r.ok) {
      const { value } = (await r.json()).result;
      return { owner: value.owner, data: zstdDecompressSync(Buffer.from(value.data[0], "base64")) };
    }
    if (i === 5) throw new Error(`${address}: the RPC answers ${r.status}`);
    await sleep(3_000);
  }
}
/** The program's file: behind the upgradeable loader it sits in a second account, after 45 bytes. */
async function programFile(address) {
  const { owner, data } = await account(address);
  if (owner !== LOADER_V3) return data;
  return (await account(new PublicKey(data.subarray(4, 36)).toBase58())).data.subarray(45);
}

const conn = new Connection(RPC, "confirmed");
const global = await new pump.OnlinePumpSdk(conn).fetchGlobal();
const mint = Keypair.generate().publicKey;
const user = Keypair.generate().publicKey;
const P = pump.PUMP_SDK;
const sol = { quoteMint: NATIVE_MINT, quoteTokenProgram: TOKEN_PROGRAM_ID };
const coin = { mint, user, tokenProgram: TOKEN_2022_PROGRAM_ID, ...sol };

// one of each instruction the tests lead to
const split = { authority: user, mint, currentShareholders: [user], newShareholders: [{ address: user, shareBps: 10_000 }], ...sol };
const ixs = [
  await P.createV2Instruction({ mint, name: "x", symbol: "x", uri: "x", creator: user, user, mayhemMode: false }),
  await P.createFeeSharingConfig({ creator: user, mint, pool: null }),
  await P.updateFeeSharesV2({ ...split, bondingCurveComplete: false }),
  await P.updateFeeSharesV2({ ...split, bondingCurveComplete: true }),
  await P.getSellV3InstructionRaw({ ...coin, amount: new BN(1), quoteAmount: new BN(1) }),
  await P.migrateV2Instruction({
    withdrawAuthority: global.withdrawAuthority,
    mint,
    user,
    baseTokenProgram: TOKEN_2022_PROGRAM_ID,
    ...sol,
  }),
  await P.sweepCreatorFeeInstruction({ payer: user, mint, creator: pump.feeSharingConfigPda(mint), ...sol }),
];
for (const buybackFeeRecipient of global.buybackFeeRecipients ?? []) {
  ixs.push(
    await P.getBuyExactQuoteInV3InstructionRaw({ ...coin, spendableQuoteIn: new BN(1), minTokensOut: new BN(1), buybackFeeRecipient }),
  );
}

const keys = new Map();
const note = (k) => k && !k.equals(PublicKey.default) && keys.set(k.toBase58(), k);
const noteWithWsol = (k) => {
  note(k);
  note(getAssociatedTokenAddressSync(NATIVE_MINT, k, true, TOKEN_PROGRAM_ID));
};
for (const ix of ixs) {
  note(ix.programId);
  ix.keys.forEach((k) => note(k.pubkey));
}
// pump.fun's fixed accounts, and everyone a fee is paid to on the curve and in PumpSwap
[
  pump.PUMP_PROGRAM_ID,
  pump.PUMP_AMM_PROGRAM_ID,
  pump.PUMP_FEE_PROGRAM_ID,
  pump.MAYHEM_PROGRAM_ID,
  pump.GLOBAL_PDA,
  pump.PUMP_FEE_CONFIG_PDA,
  pump.PUMP_EVENT_AUTHORITY_PDA,
  pump.PUMP_AMM_EVENT_AUTHORITY_PDA,
  pump.PUMP_FEE_EVENT_AUTHORITY_PDA,
  pump.FEE_PROGRAM_GLOBAL_PDA,
  pump.GLOBAL_VOLUME_ACCUMULATOR_PDA,
  pump.AMM_GLOBAL_PDA,
  pump.AMM_GLOBAL_VOLUME_ACCUMULATOR_PDA,
  pump.QUOTE_CONTROL_PDA,
  pump.getGlobalParamsPda(),
  pump.getSolVaultPda(),
  amm.GLOBAL_CONFIG_PDA,
  amm.PUMP_AMM_FEE_CONFIG_PDA,
  amm.GLOBAL_VOLUME_ACCUMULATOR_PDA,
  global.withdrawAuthority,
  global.feeRecipient,
  global.reservedFeeRecipient,
  NATIVE_MINT,
  TOKEN_2022_PROGRAM_ID,
  TOKEN_PROGRAM_ID,
  ASSOCIATED_TOKEN_PROGRAM_ID,
].forEach(note);
[...(global.feeRecipients ?? []), ...(global.reservedFeeRecipients ?? []), ...(global.buybackFeeRecipients ?? [])].forEach(noteWithWsol);
const swap = amm.PUMP_AMM_SDK.decodeGlobalConfig(await conn.getAccountInfo(amm.GLOBAL_CONFIG_PDA));
[...swap.protocolFeeRecipients, ...(swap.buybackFeeRecipients ?? [])].forEach(noteWithWsol);

fs.mkdirSync(OUT, { recursive: true });
const all = [...keys.values()];
const programs = [];
let saved = 0;
for (let i = 0; i < all.length; i += 100) {
  const part = all.slice(i, i + 100);
  const infos = await conn.getMultipleAccountsInfo(part);
  part.forEach((k, j) => {
    const a = infos[j];
    const pubkey = k.toBase58();
    if (!a || pubkey.startsWith("Sysvar")) return; // the test chain has sysvars of its own
    if (a.executable) return programs.push(pubkey);
    const saw = {
      lamports: a.lamports,
      data: [a.data.toString("base64"), "base64"],
      owner: a.owner.toBase58(),
      executable: false,
      rentEpoch: 0,
      space: a.data.length,
    };
    fs.writeFileSync(path.join(OUT, `${pubkey}.json`), JSON.stringify({ pubkey, account: saw }));
    saved++;
  });
}
const BUILT_IN = ["11111111111111111111111111111111", "ComputeBudget111111111111111111111111111111"];
for (const p of programs.filter((p) => !BUILT_IN.includes(p))) {
  const file = await programFile(p);
  fs.writeFileSync(path.join(OUT, `${p}.so`), file);
  console.log(`${p}.so  ${file.length} bytes`);
}
console.log(`${saved} accounts, at slot ${await conn.getSlot()}`);
