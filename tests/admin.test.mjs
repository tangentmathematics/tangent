// What the people behind the program can and cannot do.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Chain, SOL, transferIx } from "./harness.mjs";
import * as K from "../sdk/keeper.mjs";

test("init: once, by the upgrade authority, within bounds", () => {
  const c = new Chain({ init: false });
  const stranger = c.wallet();
  c.refused(c.send(K.initIx({ admin: stranger.publicKey, houseBps: 1_000, minShareBps: 2_500 }), [stranger]), "NotAdmin");
  c.refused(c.send(K.initIx({ admin: c.admin.publicKey, houseBps: 2_001, minShareBps: 2_500 }), [c.admin]), "BadSetting");
  c.refused(c.send(K.initIx({ admin: c.admin.publicKey, houseBps: 1_000, minShareBps: 999 }), [c.admin]), "BadSetting");
  c.ok(c.send(K.initIx({ admin: c.admin.publicKey, houseBps: 1_000, minShareBps: 2_500 }), [c.admin]));
  c.refused(c.send(K.initIx({ admin: c.admin.publicKey, houseBps: 0, minShareBps: 2_500 }), [c.admin]), "already in use");
});

test("the house share only goes down, for every coin at once", () => {
  const c = new Chain();
  const { mint, inbox } = c.launch();
  const stranger = c.wallet();
  c.refused(c.send(K.lowerHouseShareIx({ admin: stranger.publicKey, houseBps: 0 }), [stranger]), "NotAdmin");
  c.refused(c.send(K.lowerHouseShareIx({ admin: c.admin.publicKey, houseBps: 1_000 }), [c.admin]), "BadSetting");
  c.refused(c.send(K.lowerHouseShareIx({ admin: c.admin.publicKey, houseBps: 1_500 }), [c.admin]), "BadSetting");
  c.ok(c.send(K.lowerHouseShareIx({ admin: c.admin.publicKey, houseBps: 200 }), [c.admin]));
  c.ok(c.send(transferIx(c.bot.publicKey, inbox, SOL), [c.bot]));
  const d = c.ok(c.work(mint)).did;
  assert.deepEqual([d.house, d.income], [SOL / 50n, SOL - SOL / 50n]);
});

test("pausing stops trades and nothing else, and takes nothing out", () => {
  const c = new Chain();
  const { mint, inbox } = c.launch();
  const w = c.wallet();
  const stranger = c.wallet();
  c.ok(c.buy(w, mint, 8n * SOL));
  c.ok(c.work(mint));
  c.ok(c.send(transferIx(c.bot.publicKey, inbox, SOL), [c.bot]));
  c.refused(c.send(K.setPausedIx({ admin: stranger.publicKey, paused: true }), [stranger]), "NotAdmin");
  c.ok(c.send(K.setPausedIx({ admin: c.admin.publicKey, paused: true }), [c.admin]));
  c.wait();
  c.ok(c.sell(w, mint, c.coins(w.publicKey, mint)));
  const m0 = c.money(mint);
  const d = c.ok(c.work(mint)).did;
  assert.deepEqual([d.why, d.spent, d.income], [6, 0n, (SOL * 9n) / 10n]);
  assert.equal(c.money(mint), m0 + d.income);
  c.ok(c.send(K.setPausedIx({ admin: c.admin.publicKey, paused: false }), [c.admin]));
  c.wait();
  assert.equal(c.ok(c.work(mint)).did.why, 0);
});

test("the admin role moves only with both signatures, and can be given up for good", () => {
  const c = new Chain();
  const next = c.wallet();
  const stranger = c.wallet();
  c.refused(c.send(K.setAdminIx({ admin: stranger.publicKey, newAdmin: stranger.publicKey }), [stranger]), "NotAdmin");
  c.ok(c.send(K.setAdminIx({ admin: c.admin.publicKey, newAdmin: next.publicKey }), [c.admin, next]));
  c.refused(c.send(K.setPausedIx({ admin: c.admin.publicKey, paused: true }), [c.admin]), "NotAdmin", "the old admin");
  c.ok(c.send(K.setHouseMintIx({ admin: next.publicKey, mint: c.launch().mint }), [next]));
  c.ok(c.send(K.setAdminIx({ admin: next.publicKey }), [next]));
  c.refused(c.send(K.setPausedIx({ admin: next.publicKey, paused: true }), [next]), "NotAdmin", "nobody is left");
  assert.equal(c.config().admin.toBase58(), "11111111111111111111111111111111");
});

test("the house coin: named once, fed by everyone, cut by nobody", () => {
  const c = new Chain();
  const house = c.launch();
  const other = c.launch();
  c.refused(c.send(K.feedHouseIx({ houseMint: house.mint }), [c.bot]), "NothingThere", "no house coin yet");
  c.ok(c.send(K.setHouseMintIx({ admin: c.admin.publicKey, mint: house.mint }), [c.admin]));
  c.refused(c.send(K.setHouseMintIx({ admin: c.admin.publicKey, mint: other.mint }), [c.admin]), "HouseMintSet");
  c.refused(c.send(K.feedHouseIx({ houseMint: house.mint }), [c.bot]), "NothingThere", "an empty pot");
  c.ok(c.send(transferIx(c.bot.publicKey, other.inbox, 5n * SOL), [c.bot]));
  c.ok(c.work(other.mint));
  c.refused(c.send(K.feedHouseIx({ houseMint: other.mint }), [c.bot]), "ConstraintSeeds", "to another coin's inbox");
  const r = c.ok(c.send(K.feedHouseIx({ houseMint: house.mint }), [c.bot]));
  assert.equal(r.events[0].amount, SOL / 2n);
  const d = c.ok(c.work(house.mint)).did;
  assert.deepEqual([d.income, d.house], [SOL / 2n, 0n], "the house pays itself nothing");
});
