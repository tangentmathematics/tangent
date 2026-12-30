// The keeper's client: addresses, instructions, and readers for its accounts and events. Written by hand, no IDL, so the
// server, the crank, the page and the tests share one file. Runs in Node and in a browser bundle (Buffer comes with
// web3.js).
import { PublicKey, SystemProgram, TransactionInstruction } from "@solana/web3.js";
import { sha256 } from "@noble/hashes/sha256";

const key = (k) => new PublicKey(k);
export const PROGRAM_ID = key(globalThis.process?.env?.KEEPER_PROGRAM_ID ?? "2rELCnaKTb6HirYFNCqjaeC7ryJPUzYnLrTfCnZR58NW");
export const PUMP = key("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");
export const PUMP_AMM = key("pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA");
export const PUMP_FEES = key("pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ");
export const MAYHEM = key("MAyhSmzXzV1pTf7LsNkrNwkWKTo4ougAJ1PPg47MD4e");
export const TOKEN_2022 = key("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
export const TOKEN = key("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const ATA_PROGRAM = key("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
export const WSOL = key("So11111111111111111111111111111111111111112");
export const LOADER_V3 = key("BPFLoaderUpgradeab1e11111111111111111111111");
export const SYSTEM = SystemProgram.programId;
export const SOL = 1_000_000_000n;
export const TIP = 10_000n;
export const INTAKE_MIN = 100_000n;

/** The six picks, in order: what each option means. The engine's constants (engine/src/lib.rs); a test compares them. */
export const PICKS = [
  { id: "window", values: [1, 2, 4] },
  { id: "spread", values: [0.75, 1, 1.5] },
  { id: "lean", values: [0.5, 1, 2] },
  { id: "bite", values: [10, 20, 30] },
  { id: "purse", values: [500, 1000, 2000] },
  { id: "patience", values: [8, 16, 32] },
];
export const picksNumber = (p) => 1 + p.reduce((n, x) => n * 3 + x, 0);
export const picksFrom = (number) => {
  let n = number - 1;
  const p = [];
  for (let i = 0; i < 6; i++) {
    p.unshift(n % 3);
    n = Math.floor(n / 3);
  }
  return p;
};

export const WHY = ["", "between", "resting", "no money", "no coins", "no gain", "paused", "graduating"];

// ---------------------------------------------------------------- addresses

const text = (s) => Buffer.from(s, "utf8");
const pda = (seeds, program = PROGRAM_ID) => PublicKey.findProgramAddressSync(seeds, program)[0];
export const configPda = () => pda([text("config")]);
export const housePda = () => pda([text("house")]);
export const eventsPda = () => pda([text("__event_authority")]);
export const bookPda = (mint) => pda([text("book"), key(mint).toBuffer()]);
export const inboxPda = (mint) => pda([text("inbox"), key(mint).toBuffer()]);
export const vaultPda = (mint) => pda([text("vault"), key(mint).toBuffer()]);
export const programDataPda = () => pda([PROGRAM_ID.toBuffer()], LOADER_V3);
export const ata = (owner, mint, tokenProgram = TOKEN_2022) =>
  pda([key(owner).toBuffer(), key(tokenProgram).toBuffer(), key(mint).toBuffer()], ATA_PROGRAM);

export const pumpGlobal = pda([text("global")], PUMP);
export const pumpEvents = pda([text("__event_authority")], PUMP);
export const ammGlobal = pda([text("global_config")], PUMP_AMM);
export const ammEvents = pda([text("__event_authority")], PUMP_AMM);
export const feesEvents = pda([text("__event_authority")], PUMP_FEES);
export const curveFees = pda([text("fee_config"), PUMP.toBuffer()], PUMP_FEES);
export const poolFees = pda([text("fee_config"), PUMP_AMM.toBuffer()], PUMP_FEES);
export const curvePda = (mint) => pda([text("bonding-curve"), key(mint).toBuffer()], PUMP);
export const sharingPda = (mint) => pda([text("sharing-config"), key(mint).toBuffer()], PUMP_FEES);
export const poolPda = (mint) =>
  pda(
    [
      text("pool"),
      Buffer.alloc(2),
      pda([text("pool-authority"), key(mint).toBuffer()], PUMP).toBuffer(),
      key(mint).toBuffer(),
      WSOL.toBuffer(),
    ],
    PUMP_AMM,
  );
export const curveVolumePda = (user) => pda([text("user_volume_accumulator"), key(user).toBuffer()], PUMP);
export const poolVolumePda = (user) => pda([text("user_volume_accumulator"), key(user).toBuffer()], PUMP_AMM);
/** Where a split's fees gather before they are shared out: pump.fun's vault, and PumpSwap's with its wrapped SOL. */
export const pumpCreatorVaultOf = (creator) => pda([text("creator-vault"), key(creator).toBuffer()], PUMP);
export const pumpCreatorVault = (mint) => pumpCreatorVaultOf(sharingPda(mint));
export const ammCreatorVaultOf = (creator) => pda([text("creator_vault"), key(creator).toBuffer()], PUMP_AMM);
export const ammCreatorVault = (mint) => ammCreatorVaultOf(sharingPda(mint));

// ---------------------------------------------------------------- bytes

export const disc = (kind, name) => Buffer.from(sha256(text(`${kind}:${name}`)).subarray(0, 8));
const EVENT_TAG = Buffer.from("e445a52e51cb9a1d", "hex");
const u16 = (n) => {
  const b = Buffer.alloc(2);
  b.writeUInt16LE(Number(n));
  return b;
};
const u32 = (n) => {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(Number(n));
  return b;
};
export const u64 = (n) => {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(BigInt(n));
  return b;
};
const str = (s) => {
  const b = text(s);
  return Buffer.concat([u32(b.length), b]);
};

const READ = {
  bool: (d, o) => [d[o] !== 0, 1],
  u8: (d, o) => [d[o], 1],
  u16: (d, o) => [d.readUInt16LE(o), 2],
  u32: (d, o) => [d.readUInt32LE(o), 4],
  u64: (d, o) => [d.readBigUInt64LE(o), 8],
  i64: (d, o) => [d.readBigInt64LE(o), 8],
  f64: (d, o) => [d.readDoubleLE(o), 8],
  key: (d, o) => [key(d.subarray(o, o + 32)), 32],
  picks: (d, o) => [[...d.subarray(o, o + 6)], 6],
  lots: (d, o) => [Array.from({ length: 16 }, (_, i) => d.readBigUInt64LE(o + 8 * i)), 128],
};
/** `fields`: "name:type name:type ...". */
const read = (data, o, fields) => {
  const d = Buffer.from(data);
  const out = {};
  for (const f of fields.split(/\s+/)) {
    const [name, type] = f.split(":");
    const [v, n] = READ[type](d, o);
    out[name] = v;
    o += n;
  }
  return out;
};
const CONFIG = "admin:key houseMint:key houseBps:u16 minShareBps:u16 paused:bool bump:u8 houseBump:u8 opened:u32";
const BOOK =
  "mint:key creator:key number:u32 picks:picks bump:u8 inboxBump:u8 vaultBump:u8 openedAt:i64 " +
  "seen:bool mid:f64 var:f64 clock:f64 cost:u64 lots:lots epoch:u64 allow:u64 proof:u64 top:f64 low:f64 depth:u64 fillSlot:u64 lookSlot:u64 " +
  "place:u8 markCreator:u64 markProtocol:u64 creatorBps:u16 waiting:u64 " +
  "feesIn:u64 housePaid:u64 volume:u64 spent:u64 returned:u64 bought:u64 sold:u64 burned:u64 buys:u32 sales:u32 works:u32 "
  + "slow:f64 peak:f64 used:u64 fedSlot:u64";
const EVENTS = {
  Opened: "mint:key creator:key number:u32 picks:picks shareBps:u16 slot:u64",
  Worked:
    "mint:key slot:u64 place:u8 why:u8 income:u64 house:u64 volume:u64 price:f64 mid:f64 vol:f64 bid:f64 offer:f64 spent:u64 bought:u64 sold:u64 returned:u64 burned:u64 money:u64 coins:u64 cost:u64",
  HouseFed: "mint:key amount:u64",
};
export const BOOK_DISC = disc("account", "Book");
export const readConfig = (data) => read(data, 8, CONFIG);
export const readBook = (data) => {
  const b = read(data, 8, BOOK);
  b.coins = b.lots.reduce((a, l) => a + l, 0n);
  return b;
};

/** One event from the data of a call our program made to itself, or null. */
export function readEvent(data) {
  const d = Buffer.from(data);
  if (d.length < 16 || !d.subarray(0, 8).equals(EVENT_TAG)) return null;
  for (const [name, fields] of Object.entries(EVENTS))
    if (d.subarray(8, 16).equals(disc("event", name))) return { name, ...read(d, 16, fields) };
  return null;
}

// pump.fun's accounts, as far as we use them
export function readCurve(data) {
  const d = Buffer.from(data);
  return {
    base: d.readBigUInt64LE(8),
    quote: d.readBigUInt64LE(16),
    realBase: d.readBigUInt64LE(24),
    realQuote: d.readBigUInt64LE(32),
    supply: d.readBigUInt64LE(40),
    complete: d[48] !== 0,
    creator: key(d.subarray(49, 81)),
    mayhem: d[81] !== 0,
    cashback: d[82] !== 0,
    creatorFees: d.length >= 141 ? d.readBigUInt64LE(125) : 0n,
    protocolFees: d.length >= 141 ? d.readBigUInt64LE(133) : 0n,
    length: d.length,
  };
}
export function readPool(data) {
  const d = Buffer.from(data);
  return {
    baseAccount: key(d.subarray(139, 171)),
    quoteAccount: key(d.subarray(171, 203)),
    creator: key(d.subarray(211, 243)),
    virtualQuote: d.readBigInt64LE(245),
    protocolFees: d.readBigUInt64LE(271),
    creatorFees: d.readBigUInt64LE(279),
    length: d.length,
  };
}
export function readSplit(data) {
  const d = Buffer.from(data);
  const n = d.readUInt32LE(76);
  return {
    version: d[9],
    active: d[10] === 1,
    mint: key(d.subarray(11, 43)),
    admin: key(d.subarray(43, 75)),
    locked: d[9] === 1 || d[75] !== 0,
    rows: Array.from({ length: n }, (_, i) => ({ address: key(d.subarray(80 + i * 34, 112 + i * 34)), bps: d.readUInt16LE(112 + i * 34) })),
  };
}
export const tokenAmount = (data) => (data && data.length >= 72 ? Buffer.from(data).readBigUInt64LE(64) : 0n);
export const mintSupply = (data) => Buffer.from(data).readBigUInt64LE(36);
/** pump.fun's eight buyback fee recipients; a trade may name any of them. */
export const buybackRecipients = (globalData) =>
  Array.from({ length: 8 }, (_, i) => key(Buffer.from(globalData).subarray(741 + 32 * i, 773 + 32 * i)));

// ---------------------------------------------------------------- instructions

const m = (pubkey, isWritable = false, isSigner = false) => ({ pubkey: key(pubkey), isWritable, isSigner });
const events = () => [m(eventsPda()), m(PROGRAM_ID)];
const ix = (name, keys, ...data) =>
  new TransactionInstruction({ programId: PROGRAM_ID, keys, data: Buffer.concat([disc("global", name), ...data]) });
const pumpIx = (programId, name, keys, ...data) =>
  new TransactionInstruction({ programId, keys, data: Buffer.concat([disc("global", name), ...data]) });

export const initIx = ({ admin, houseBps, minShareBps }) =>
  ix(
    "init",
    [m(admin, true, true), m(configPda(), true), m(housePda(), true), m(PROGRAM_ID), m(programDataPda()), m(SYSTEM)],
    u16(houseBps),
    u16(minShareBps),
  );
export const setHouseMintIx = ({ admin, mint }) => ix("set_house_mint", [m(admin, false, true), m(configPda(), true), m(bookPda(mint))]);
export const setPausedIx = ({ admin, paused }) =>
  ix("set_paused", [m(admin, false, true), m(configPda(), true)], Buffer.from([paused ? 1 : 0]));
export const lowerHouseShareIx = ({ admin, houseBps }) =>
  ix("lower_house_share", [m(admin, false, true), m(configPda(), true)], u16(houseBps));
export const setAdminIx = ({ admin, newAdmin = null }) =>
  ix("set_admin", [m(admin, false, true), m(configPda(), true), newAdmin ? m(newAdmin, false, true) : m(PROGRAM_ID)]);
export const openIx = ({ creator, mint, picks }) =>
  ix(
    "open",
    [
      m(creator, true, true),
      m(configPda(), true),
      m(bookPda(mint), true),
      m(mint),
      m(curvePda(mint)),
      m(poolPda(mint)),
      m(sharingPda(mint)),
      m(inboxPda(mint), true),
      m(vaultPda(mint), true),
      m(SYSTEM),
      ...events(),
    ],
    Buffer.from(picks),
  );
export const feedHouseIx = ({ houseMint }) =>
  ix("feed_house", [m(configPda()), m(housePda(), true), m(inboxPda(houseMint), true), m(SYSTEM), ...events()]);

/** pump.fun's 17 accounts for a trade by `user` on the coin's curve (buy_exact_quote_in_v3 and sell_v3). */
export function curveKeys({ user, mint, buyback, tokenProgram = TOKEN_2022 }) {
  const curve = curvePda(mint);
  return [
    m(pumpGlobal),
    m(mint),
    m(WSOL),
    m(tokenProgram),
    m(TOKEN),
    m(curve, true),
    m(ata(curve, mint, tokenProgram), true),
    m(ata(curve, WSOL, TOKEN), true),
    m(user, true),
    m(ata(user, mint, tokenProgram), true),
    m(ata(user, WSOL, TOKEN), true),
    m(curveVolumePda(user), true),
    m(curveFees),
    m(buyback, true),
    m(SYSTEM),
    m(pumpEvents),
    m(PUMP),
  ];
}
/** The same for the coin's pool (buy_exact_quote_in_v2 and sell_v2). `pool`: from readPool; `buyback`: a wallet, whose wrapped SOL account is paid. */
export function poolKeys({ user, mint, pool, buyback, tokenProgram = TOKEN_2022 }) {
  return [
    m(poolPda(mint), true),
    m(user, true),
    m(ammGlobal),
    m(mint),
    m(WSOL),
    m(ata(user, mint, tokenProgram), true),
    m(ata(user, WSOL, TOKEN), true),
    m(pool.baseAccount, true),
    m(pool.quoteAccount, true),
    m(tokenProgram),
    m(TOKEN),
    m(SYSTEM),
    m(poolVolumePda(user), true),
    m(poolFees),
    m(ata(buyback, WSOL, TOKEN), true),
    m(ammEvents),
    m(PUMP_AMM),
  ];
}
const signed = (keys, user) => keys.map((k) => (k.pubkey.equals(key(user)) ? { ...k, isSigner: true } : k));
export const curveBuyIx = ({ user, spend, minOut = 1n, partial = false, ...rest }) =>
  new TransactionInstruction({
    programId: PUMP,
    keys: signed(curveKeys({ user, ...rest }), user),
    data: Buffer.concat([disc("global", "buy_exact_quote_in_v3"), u64(spend), u64(minOut), Buffer.from([partial ? 1 : 0])]),
  });
export const curveSellIx = ({ user, amount, minOut = 0n, ...rest }) =>
  new TransactionInstruction({
    programId: PUMP,
    keys: signed(curveKeys({ user, ...rest }), user),
    data: Buffer.concat([disc("global", "sell_v3"), u64(amount), u64(minOut)]),
  });
export const poolBuyIx = ({ user, spend, minOut = 1n, ...rest }) =>
  new TransactionInstruction({
    programId: PUMP_AMM,
    keys: signed(poolKeys({ user, ...rest }), user),
    data: Buffer.concat([disc("global", "buy_exact_quote_in_v2"), u64(spend), u64(minOut)]),
  });
export const poolSellIx = ({ user, amount, minOut = 0n, ...rest }) =>
  new TransactionInstruction({
    programId: PUMP_AMM,
    keys: signed(poolKeys({ user, ...rest }), user),
    data: Buffer.concat([disc("global", "sell_v2"), u64(amount), u64(minOut)]),
  });

/** `trade`: curveKeys or poolKeys with the coin's vault as the user. */
export const workIx = ({ caller, mint, trade }) => {
  const own = [
    m(caller, true, true),
    m(configPda()),
    m(bookPda(mint), true),
    m(inboxPda(mint), true),
    m(vaultPda(mint), true),
    m(housePda(), true),
    m(sharingPda(mint)),
    m(ATA_PROGRAM),
    m(SYSTEM),
    ...events(),
  ];
  // burning changes the coin's supply, so the mint is writable in the whole transaction
  return ix("work", [...own, ...trade.map((k) => (k.pubkey.equals(key(mint)) ? { ...k, isWritable: true } : k))]);
};

export const makeAtaIx = ({ payer, owner, mint, tokenProgram = TOKEN_2022 }) =>
  new TransactionInstruction({
    programId: ATA_PROGRAM,
    keys: [m(payer, true, true), m(ata(owner, mint, tokenProgram), true), m(owner), m(mint), m(SYSTEM), m(tokenProgram)],
    data: Buffer.from([1]),
  });

// ---------------------------------------------------------------- moving creator fees to the split

/** Fees booked in the curve, to pump.fun's creator vault. */
export const sweepCurveIx = ({ payer, mint }) => {
  const curve = curvePda(mint);
  const to = pumpCreatorVault(mint);
  return pumpIx(PUMP, "sweep_creator_fee", [
    m(payer, true, true),
    m(pumpGlobal),
    m(mint),
    m(WSOL),
    m(TOKEN),
    m(ATA_PROGRAM),
    m(SYSTEM),
    m(curve, true),
    m(ata(curve, WSOL, TOKEN), true),
    m(to, true),
    m(ata(to, WSOL, TOKEN), true),
    m(pumpEvents),
    m(PUMP),
  ]);
};
/** Fees booked in the pool, to PumpSwap's creator vault. */
export const sweepPoolIx = ({ payer, mint, pool }) => {
  const to = ammCreatorVault(mint);
  return pumpIx(PUMP_AMM, "sweep_creator_fee", [
    m(payer, true, true),
    m(ammGlobal),
    m(poolPda(mint), true),
    m(WSOL),
    m(TOKEN),
    m(pool.quoteAccount, true),
    m(to),
    m(ata(to, WSOL, TOKEN), true),
    m(SYSTEM),
    m(ATA_PROGRAM),
    m(ammEvents),
    m(PUMP_AMM),
  ]);
};
/** From PumpSwap's creator vault to pump.fun's. */
export const poolToPumpIx = ({ payer, mint }) => {
  const from = ammCreatorVault(mint);
  const to = pumpCreatorVault(mint);
  return pumpIx(PUMP_AMM, "transfer_creator_fees_to_pump_v2", [
    m(payer, true, true),
    m(WSOL),
    m(TOKEN),
    m(SYSTEM),
    m(ATA_PROGRAM),
    m(sharingPda(mint)),
    m(from, true),
    m(ata(from, WSOL, TOKEN), true),
    m(to, true),
    m(ata(to, WSOL, TOKEN), true),
    m(ammEvents),
    m(PUMP_AMM),
  ]);
};
/** From pump.fun's creator vault to everyone in the split. `rows`: readSplit(...).rows. */
export const distributeIx = ({ payer, mint, rows }) => {
  const from = pumpCreatorVault(mint);
  return pumpIx(
    PUMP,
    "distribute_creator_fees_v2",
    [
      m(payer, true, true),
      m(mint),
      m(curvePda(mint)),
      m(sharingPda(mint)),
      m(from, true),
      m(SYSTEM),
      m(pumpEvents),
      m(PUMP),
      m(ata(from, WSOL, TOKEN), true),
      m(WSOL),
      m(TOKEN),
      m(ATA_PROGRAM),
      ...rows.map((r) => m(r.address, true)),
    ],
    Buffer.from([0]),
  );
};

// ---------------------------------------------------------------- a launch

const mintAuthority = pda([text("mint-authority")], PUMP);
const mayhemParams = pda([text("global-params")], MAYHEM);
const mayhemSol = pda([text("sol-vault")], MAYHEM);
/** A coin with its keeper, and the creator's first buy, in one instruction. The mint signs too. */
export function launchIx({ creator, mint, name, symbol, uri, picks, keeperBps, buy = 0n, minOut = 1n, buyback }) {
  const curve = curvePda(mint);
  const pv = pumpCreatorVault(mint);
  const av = ammCreatorVault(mint);
  const w = (k) => m(k, true);
  return ix(
    "launch",
    [
      m(creator, true, true),
      m(mint, true, true),
      w(configPda()),
      w(bookPda(mint)),
      w(inboxPda(mint)),
      w(vaultPda(mint)),
      w(curve),
      w(sharingPda(mint)),
      w(ata(curve, mint)),
      w(ata(curve, WSOL, TOKEN)),
      w(pda([text("mayhem-state"), key(mint).toBuffer()], MAYHEM)),
      w(ata(mayhemSol, mint)),
      w(pv),
      w(ata(pv, WSOL, TOKEN)),
      w(av),
      w(ata(av, WSOL, TOKEN)),
      w(ata(creator, mint)),
      w(ata(creator, WSOL, TOKEN)),
      w(curveVolumePda(creator)),
      w(buyback),
      w(mayhemSol),
      w(MAYHEM),
      m(mayhemParams),
      m(mintAuthority),
      m(pumpGlobal),
      m(curveFees),
      m(pumpEvents),
      m(ammEvents),
      m(feesEvents),
      m(PUMP),
      m(PUMP_AMM),
      m(PUMP_FEES),
      m(WSOL),
      m(TOKEN_2022),
      m(TOKEN),
      m(ATA_PROGRAM),
      m(SYSTEM),
      ...events(),
    ],
    str(name),
    str(symbol),
    str(uri),
    Buffer.from(picks),
    u16(keeperBps),
    u64(buy),
    u64(minOut),
  );
}
/** Everything a launch uses that is the same for every coin: what the shared lookup table holds. */
export const sharedKeys = (buybacks) => [
  configPda(),
  housePda(),
  eventsPda(),
  PROGRAM_ID,
  PUMP,
  PUMP_AMM,
  PUMP_FEES,
  MAYHEM,
  TOKEN_2022,
  TOKEN,
  ATA_PROGRAM,
  WSOL,
  SYSTEM,
  pumpGlobal,
  pumpEvents,
  ammGlobal,
  ammEvents,
  feesEvents,
  curveFees,
  poolFees,
  mintAuthority,
  mayhemParams,
  mayhemSol,
  ...buybacks,
  ...buybacks.map((b) => ata(b, WSOL, TOKEN)),
];

// a coin that already exists: its creator makes the split, gives the keeper its part, locks it, and opens the keeper

export const createSplitIx = ({ user, mint, pool = null }) =>
  pumpIx(PUMP_FEES, "create_fee_sharing_config", [
    m(feesEvents),
    m(PUMP_FEES),
    m(user, true, true),
    m(pumpGlobal),
    m(mint),
    m(sharingPda(mint), true),
    m(SYSTEM),
    m(curvePda(mint), true),
    m(PUMP),
    m(pumpEvents),
    pool ? m(pool, true) : m(PUMP_FEES),
    m(PUMP_AMM),
    m(ammEvents),
  ]);
/** Sets the split's rows and locks it for good. `current`: who is in the split now (after createSplitIx, the creator alone).
 * `pool`: the coin's pool once it has one; pump.fun wants it last. */
export const lockSplitIx = ({ user, mint, rows, current = [user], pool = null }) => {
  const pv = pumpCreatorVault(mint);
  const av = ammCreatorVault(mint);
  return pumpIx(
    PUMP_FEES,
    "update_fee_shares_v2",
    [
      m(feesEvents),
      m(PUMP_FEES),
      m(user, true, true),
      m(pumpGlobal),
      m(mint),
      m(sharingPda(mint), true),
      m(curvePda(mint)),
      m(pv, true),
      m(ata(pv, WSOL, TOKEN), true),
      m(SYSTEM),
      m(PUMP),
      m(pumpEvents),
      m(PUMP_AMM),
      m(ammEvents),
      m(WSOL),
      m(TOKEN),
      m(ATA_PROGRAM),
      m(av, true),
      m(ata(av, WSOL, TOKEN), true),
      ...current.map((c) => m(c, true)),
      ...(pool ? [m(pool)] : []),
    ],
    u32(rows.length),
    ...rows.flatMap((r) => [key(r.address).toBuffer(), u16(r.bps)]),
  );
};
/** pump.fun's create_v2 for a coin paired with SOL, without a keeper. The mint signs. `flags`: mayhem, cashback, holder rewards. */
export const createIx = ({ user, mint, name, symbol, uri, flags = [0, 0, 0] }) => {
  const curve = curvePda(mint);
  return pumpIx(
    PUMP,
    "create_v2",
    [
      m(mint, true, true),
      m(mintAuthority),
      m(curve, true),
      m(ata(curve, mint), true),
      m(pumpGlobal),
      m(user, true, true),
      m(SYSTEM),
      m(TOKEN_2022),
      m(ATA_PROGRAM),
      m(MAYHEM, true),
      m(mayhemParams),
      m(mayhemSol, true),
      m(pda([text("mayhem-state"), key(mint).toBuffer()], MAYHEM), true),
      m(ata(mayhemSol, mint), true),
      m(pumpEvents),
      m(PUMP),
    ],
    str(name),
    str(symbol),
    str(uri),
    key(user).toBuffer(),
    Buffer.from([flags[0], flags[1]]),
    u64(0),
    Buffer.from([flags[2]]),
  );
};
