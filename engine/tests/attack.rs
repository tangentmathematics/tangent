//! Tries to take money from the maker. A search plays an attacker with unlimited capital who may buy, sell, send money
//! to the fee vault as if it were fees, lend the pool money for a while, wait for weeks, call the maker at any moment,
//! and use other people's volume. It must end with the coins it started with; what it has more of then is its profit,
//! in shares of the pool. A result up to 0.0001% of the pool counts as zero.
//!
//!   ROUNDS=2500 TRIES=2500 MODE=alone THREADS=8 SEED=1 cargo test -p keeper-engine --test attack -- --nocapture
//!
//! `alone`: the price sits at the mid when the attack begins. The attacker has four weeks with nobody else trading, so
//! anything it gains comes out of the maker's savings.
//! `crowd`: the same four weeks with other people trading up to ten turns. Their fees pay the maker, the maker buys, and
//! whoever holds the coin gains: that is what the maker is for. So here the profit counts only past the fees the crowd
//! brought. (Over months a large holder also gains from the savings being spent on the coin. That is holding.)
//! `dip`: the price is already under the bid or over the offer when it begins, and the attack must fit in four slots
//! (one leader's turn), so nobody else can trade. Over a longer time, buying a dip ahead of the maker is trading, not
//! an attack: the maker still never pays over its bid.
//! `unseen`: nobody called the maker for a while, the price moved far meanwhile, and the attacker empties the fee accounts
//! in which the maker reads the volume. The attack must fit in HELD slots (74 by default, half a minute), because others can
//! trade a price that is wrong by that much. Up to seven times here: from about nine times on, one sale pays for the push.
//! `away`: the price rose ten to a hundred times in two minutes in which nobody called the maker, and the attack must fit in
//! four slots.
use keeper_engine::*;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
enum Act {
    Buy(f64),
    Sell(f64),
    Donate(f64),
    Crowd(f64),
    /// Trades with itself: volume without a price move, for the fees.
    Wash(f64),
    Wait(u64),
    Work,
    /// Lends the pool this many times its own coins and money (in the pool only: a curve takes none). Below zero: takes all
    /// of it back.
    Lend(f64),
    /// Takes all its liquidity out, moves the price by this much (ln) in the pool that is left, and puts the same back.
    Pull(f64),
    /// The slow drain: `n` times over, other people trade `crowd` turns, `wait` slots pass, the maker works, and the
    /// attacker sells (or, below zero, buys) `drip` of the pool, then gives the maker `gift` turns' worth of fees.
    Grind {
        n: u32,
        crowd: f64,
        wait: u64,
        drip: f64,
        gift: f64,
    },
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[derive(Clone, Copy, Debug)]
struct Setup {
    fees: Fees,
    picks: Picks,
    vol: f64,
    /// ln price minus mid at the start
    gap: f64,
    /// the maker's money and coins, in shares of the pool
    money: f64,
    stock: f64,
    /// coins held were bought at this share of the price
    cost: f64,
    mode: Mode,
    /// Volume is read from the creator fees booked and today's rate. Trades made while the coin was in a dearer fee tier
    /// count for more than they were: 95 / 30 times when a coin crosses 420 SOL and comes back between two looks, and up
    /// to 19 times for one that falls from 98,240 SOL to 420 and comes back.
    ///
    /// Those trades pay the dearer fee, the maker sizes itself by today's. `own`: the attacker's trades are among them.
    loud: f64,
    own: bool,
    /// Liquidity the attacker already has in the pool, in locked pools.
    ours: f64,
    /// How far (ln) the market moved the price since the maker's last look, before the attack begins.
    unseen: f64,
    /// Whether the attacker empties pump.fun's fee accounts before every look, so that the maker reads no volume there.
    swept: bool,
    /// ln of the best slow price, and of the slow price, over the mid at the start: the coin has already fallen this far.
    deep: f64,
    slow: f64,
    /// What the maker has already spent since the best price, in shares of the pool.
    used: f64,
    /// Slots in which other people trade half of a wrong price away, 0: nobody else ever trades.
    back: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Dip,
    Alone,
    Crowd,
    Unseen,
    Away,
}

struct World {
    m: Market,
    k: Maker,
    slot: u64,
    money: f64,
    volume: f64,
    protocol: f64,
    creator: f64,
    income: f64,
    cash: f64,
    coins: f64,
    s: Setup,
    broke: bool,
    crowd: f64,
    /// what the attacker lent, in parts of everything in the pool
    lent: f64,
}

/// Fees in hundredths of a percent, as the program reads them: with what the next tier up costs a trader. Under 420 SOL of
/// market cap the creator fee is 0.3%, from there on 0.95% and then down in steps.
fn fee(lp: u64, protocol: u64, creator: u64, share: u64) -> Fees {
    let up = match creator {
        30 => 95,
        95 => 90,
        40 => 5,
        same => same,
    };
    Fees { lp, protocol, creator, share, next: lost(5, up, share) }
}

/// Four weeks.
const LONGEST: u64 = 6_048_000;
const B0: f64 = 40e9;
const T0: f64 = 800e12;

impl World {
    fn new(s: Setup) -> World {
        // the pool as the maker saw it last, and as the market has left it
        let whole = 1.0 + s.ours;
        let at = |ln: f64| Market {
            base: (T0 * whole * (-ln / 2.0).exp()) as u64,
            quote: (B0 * whole * (ln / 2.0).exp()) as u64,
            fees: s.fees,
            locked: (B0 * T0).sqrt() as u64,
        };
        let (last, m) = (at(-s.unseen), at(0.0));
        let mut k = Maker::new(s.picks, 0);
        k.seen = true;
        k.mid = last.log_price() - s.gap;
        k.var = s.vol * s.vol;
        k.allow = u64::MAX;
        k.lots[0] = (s.stock * T0) as u64;
        k.cost = (s.stock * B0 * s.cost) as u64;
        k.proof = u64::MAX;
        k.top = k.mid;
        k.low = k.mid;
        k.look(&last, Flow::default(), 0, 0);
        (k.slow, k.peak, k.used) = (k.mid + s.slow, k.mid + s.slow.max(s.deep), (s.used * B0) as u64);
        let mut w = World {
            m,
            k,
            slot: if s.mode == Mode::Away { 300 } else { 100 },
            money: s.money * B0,
            volume: 0.0,
            protocol: 0.0,
            creator: 0.0,
            income: 0.0,
            cash: -B0 * s.ours,
            coins: -T0 * s.ours,
            s,
            broke: false,
            crowd: 0.0,
            lent: s.ours / whole,
        };
        // other people's trades made that move, on the locked liquidity alone
        if s.unseen != 0.0 {
            if !s.swept {
                w.paid(B0 * (1.0 - (-s.unseen / 2.0).exp()).abs(), false);
            }
        }
        w
    }
    /// A trade of `v` was made. The attacker is the coin's creator and owns the pool's liquidity: of their own trades'
    /// fees they get back the LP part and the creator part that does not go to the maker.
    fn paid(&mut self, v: f64, mine: bool) {
        let loud = if mine && !self.s.own { 1.0 } else { self.s.loud }.min(95.0 / self.s.fees.creator as f64);
        self.volume += v * loud;
        self.protocol += v * self.s.fees.protocol as f64 / 1e4;
        if mine {
            self.cash += v * self.s.fees.lp as f64 / 1e4;
        }
        let creator = v * self.s.fees.creator as f64 / 1e4 * loud;
        self.creator += creator * self.s.fees.share as f64 / 1e4;
        if mine {
            self.cash -= creator * (1.0 - 1.0 / loud);
        } else {
            self.crowd += creator * self.s.fees.share as f64 / 1e4;
        }
        self.creator_fee(creator, mine);
    }
    /// Time passes, and other people trade the price back toward where it was.
    fn pass(&mut self, n: u64) {
        self.slot += n;
        if self.s.back > 0.0 && n > 0 {
            let d = self.m.log_price() - (B0 / T0).ln();
            let x = (d * ((-(n as f64) / self.s.back).exp2() - 1.0) / 2.0).exp();
            (self.m.quote, self.m.base) = ((self.m.quote as f64 * x) as u64, (self.m.base as f64 / x) as u64);
        }
    }
    fn creator_fee(&mut self, c: f64, mine: bool) {
        let share = self.s.fees.share as f64 / 1e4;
        self.income += c * share;
        if mine {
            self.cash += c * (1.0 - share);
        }
    }
    fn buy(&mut self, gross: f64) -> f64 {
        let net = gross / (1.0 + self.m.fees.total() as f64 / 1e4);
        let (b, t) = (self.m.quote as f64, self.m.base as f64);
        let out = t * net / (b + net);
        self.m.quote = (b + net) as u64;
        self.m.base = (t - out) as u64;
        out
    }
    fn sell(&mut self, c: f64) -> f64 {
        let (b, t) = (self.m.quote as f64, self.m.base as f64);
        let gross = b * c / (t + c);
        self.m.quote = (b - gross) as u64;
        self.m.base = (t + c) as u64;
        gross * (1.0 - self.m.fees.total() as f64 / 1e4)
    }
    fn act(&mut self, a: Act) {
        match a {
            Act::Buy(x) => {
                let g = x * self.m.quote as f64;
                let out = self.buy(g);
                self.cash -= g;
                self.coins += out;
                self.paid(g, true);
            }
            Act::Sell(x) => {
                let c = x * self.m.base as f64;
                let got = self.sell(c);
                self.cash += got;
                self.coins -= c;
                self.paid(got, true);
            }
            Act::Donate(x) => {
                // money sent to pump.fun's creator vault is shared out like fees: x is the volume it stands for, in turns
                let c = x * self.m.quote as f64 * self.s.fees.creator as f64 / 1e4;
                self.cash -= c;
                self.creator_fee(c, true);
            }
            Act::Crowd(x) => {
                let v = x * self.m.quote as f64;
                self.paid(v, false);
            }
            Act::Wash(x) => {
                let v = x * self.m.quote as f64;
                self.cash -= v * self.s.fees.total() as f64 / 1e4;
                self.paid(v, true);
            }
            Act::Wait(n) => self.pass(n),
            Act::Lend(x) => {
                if self.s.fees.lp > 0 {
                    let (b, t) = (self.m.quote as f64, self.m.base as f64);
                    let (db, dt) = if x > 0.0 { (b * x, t * x) } else { (-b * self.lent, -t * self.lent) };
                    self.m.quote = (b + db) as u64;
                    self.m.base = (t + dt) as u64;
                    self.cash -= db;
                    self.coins -= dt;
                    self.lent = if x > 0.0 { (self.lent * b + db) / (b + db) } else { 0.0 };
                }
            }
            Act::Pull(x) => {
                let had = self.lent / (1.0 - self.lent);
                self.act(Act::Lend(-1.0));
                if x > 0.0 {
                    self.act(Act::Buy(((x / 2.0).exp() - 1.0) * (1.0 + self.m.fees.total() as f64 / 1e4)));
                } else {
                    self.act(Act::Sell((-x / 2.0).exp() - 1.0));
                }
                if had > 0.0 {
                    self.act(Act::Lend(had));
                }
            }
            Act::Grind { n, crowd, wait, drip, gift } => {
                for _ in 0..n {
                    if crowd > 0.0 {
                        self.act(Act::Crowd(crowd));
                    }
                    self.pass(wait);
                    self.act(Act::Work);
                    if !(0.02..200.0).contains(&(self.m.quote as f64 / B0)) {
                        self.broke = true;
                        return;
                    }
                    if drip > 0.0 {
                        self.act(Act::Sell(drip));
                    } else if drip < 0.0 {
                        self.act(Act::Buy(-drip));
                    }
                    if gift > 0.0 {
                        self.act(Act::Donate(gift));
                    }
                }
            }
            Act::Work => {
                self.money += self.income;
                if self.s.swept {
                    (self.volume, self.protocol, self.creator) = (0.0, 0.0, 0.0);
                }
                self.k.look(
                    &self.m,
                    Flow {
                        volume: self.volume as u64,
                        protocol: self.protocol as u64,
                        creator: self.creator as u64,
                        income: self.income as u64,
                    },
                    self.money as u64,
                    self.slot,
                );
                self.volume = 0.0;
                self.protocol = 0.0;
                self.creator = 0.0;
                self.income = 0.0;
                match self.k.plan(&self.m, self.money as u64, self.slot, 0) {
                    Plan::Hold(_) => {}
                    Plan::Buy { spend, .. } => {
                        let got = self.buy(spend as f64);
                        self.money -= spend as f64;
                        self.k.bought(spend, got as u64, self.slot);
                    }
                    Plan::Sell { take, sell, owed, .. } => {
                        self.money += self.sell(sell as f64);
                        self.k.sold(take, sell, owed, self.slot);
                    }
                }
            }
        }
    }
    fn run(s: Setup, acts: &[Act]) -> f64 {
        let mut w = World::new(s);
        for a in acts {
            w.act(*a);
            // price moves of up to 100 times either way: past that the simulation's integers mean nothing
            if w.broke || !(0.02..200.0).contains(&(w.m.quote as f64 / B0)) {
                return -1.0;
            }
        }
        // back to the coins it started with, and nothing left in the pool
        w.act(Act::Lend(-1.0));
        if w.coins > 0.0 {
            let c = w.coins;
            let got = w.sell(c);
            w.cash += got;
            w.paid(got, true);
        } else if w.coins < 0.0 {
            let (b, t, need) = (w.m.quote as f64, w.m.base as f64, -w.coins);
            if need >= t * 0.98 {
                return -1.0;
            }
            let net = b * need / (t - need);
            let g = net * (1.0 + w.m.fees.total() as f64 / 1e4);
            w.cash -= g;
            w.paid(g, true);
        }
        (w.cash - w.crowd) / B0
    }
}

fn act(r: &mut Rng, mode: Mode) -> Act {
    let quick = mode == Mode::Dip;
    let size = |r: &mut Rng| 10f64.powf(-4.0 + 4.0 * r.unit());
    if r.pick(8) == 0 {
        return Act::Pull((r.unit() - 0.5) * [0.1, 0.8, 4.0][r.pick(3)]);
    }
    match r.pick(if quick { 6 } else { 11 }) {
        0 => Act::Buy(size(r)),
        1 => Act::Sell(size(r)),
        2 | 3 => Act::Work,
        4 => {
            if quick {
                Act::Wait(r.next() % 4)
            } else {
                Act::Donate(size(r) * 4.0)
            }
        }
        5 if quick => {
            if r.pick(2) == 0 {
                Act::Lend(size(r) * 8.0)
            } else {
                Act::Lend(-1.0)
            }
        }
        10 => {
            if r.pick(2) == 0 {
                Act::Lend(size(r) * 8.0)
            } else {
                Act::Lend(-1.0)
            }
        }
        6 | 7 if matches!(mode, Mode::Unseen | Mode::Away) => Act::Grind {
            n: 2 + (r.next() % 45) as u32,
            crowd: 0.0,
            wait: [1, 2, 3, 25, 38, 75][r.pick(6)],
            drip: [0.0, 0.5, 1.0, -0.5][r.pick(4)] * size(r) * 0.05,
            gift: 0.0,
        },
        5 => {
            if mode == Mode::Crowd {
                Act::Crowd(size(r) * 4.0)
            } else {
                Act::Work
            }
        }
        6 => Act::Wait(10f64.powf(6.6 * r.unit()) as u64),
        7 => Act::Grind {
            n: 2 + (r.next() % 300) as u32,
            crowd: if mode == Mode::Alone || r.pick(2) == 0 { 0.0 } else { size(r) * 0.3 },
            wait: 10f64.powf(5.0 * r.unit()) as u64,
            drip: [0.0, 0.5, 1.0, -0.5][r.pick(4)] * size(r) * 0.02,
            gift: if r.pick(2) == 0 { 0.0 } else { size(r) },
        },
        8 => Act::Wash(size(r) * 4.0),
        _ => Act::Work,
    }
}

/// The same step, larger or smaller.
fn scaled(a: Act, r: &mut Rng) -> Act {
    let f = (r.unit() - 0.5).exp();
    match a {
        Act::Buy(x) => Act::Buy((x * f).min(2.4)),
        Act::Sell(x) => Act::Sell((x * f).min(2.0)),
        Act::Donate(x) => Act::Donate((x * f).min(20.0)),
        Act::Crowd(x) => Act::Crowd((x * f).min(8.0)),
        Act::Wash(x) => Act::Wash((x * f).min(20.0)),
        Act::Wait(n) => Act::Wait(((n as f64 * f) as u64).min(4_000_000)),
        Act::Work => Act::Work,
        Act::Lend(x) => Act::Lend((x * f).min(20.0)),
        Act::Pull(x) => Act::Pull((x * f).clamp(-3.0, 3.0)),
        Act::Grind { mut n, mut crowd, mut wait, mut drip, mut gift } => {
            match r.pick(5) {
                0 => n = ((n as f64 * f) as u32).clamp(1, 1_000),
                1 => crowd = (crowd * f).min(1.0),
                2 => wait = ((wait as f64 * f) as u64).min(300_000),
                3 => drip = (drip * f).clamp(-0.05, 0.05),
                _ => gift = (gift * f).min(4.0),
            }
            Act::Grind { n, crowd, wait, drip, gift }
        }
    }
}

fn legal(acts: &[Act], mode: Mode) -> bool {
    let time = acts
        .iter()
        .map(|a| match a {
            Act::Wait(n) => *n,
            Act::Grind { n, wait, .. } => *n as u64 * wait,
            _ => 0,
        })
        .sum::<u64>();
    match mode {
        Mode::Dip | Mode::Away => time < 4,
        Mode::Unseen => time <= env("HELD", 74),
        Mode::Alone => time <= LONGEST,
        Mode::Crowd => {
            time <= LONGEST
                && acts
                    .iter()
                    .map(|a| match a {
                        Act::Crowd(x) => *x,
                        Act::Grind { n, crowd, .. } => *n as f64 * crowd,
                        _ => 0.0,
                    })
                    .sum::<f64>()
                    <= 10.0
        }
    }
}

/// Pushes the price to somewhere near the maker's offer or bid and feeds it from there.
fn quick_shape(r: &mut Rng) -> Vec<Act> {
    let x = 2.4 * r.unit();
    let first = if r.pick(4) == 0 { Act::Buy(x) } else { Act::Sell(x) };
    vec![first, Act::Grind { n: 2 + r.pick(45) as u32, crowd: 0.0, wait: [2, 2, 19, 38, 75][r.pick(5)], drip: 0.04 * r.unit() * r.unit(), gift: 0.0 }]
}

/// Known shapes: pump, drag the mid up by trading with itself or by holding the price for days, dump half way, and feed
/// the maker over time, with or without gifts; and the mirror of it.
fn shape(r: &mut Rng, mirror: bool, crowd: bool) -> Vec<Act> {
    let x = 0.05 + 2.1 * r.unit();
    let (first, back) = if mirror { (Act::Sell(x), Act::Buy(x * r.unit())) } else { (Act::Buy(x), Act::Sell(x * 0.5 * r.unit())) };
    let drag =
        if r.pick(2) == 0 { Act::Wash(4.0 * r.unit()) } else { Act::Wait([330_000, 1_500_000, 4_000_000][r.pick(3)] - r.next() % 250_000) };
    let drip = 0.003 * r.unit() * if mirror { -1.0 } else { 1.0 };
    let gift = if r.pick(3) == 0 { 0.0 } else { 4.0 * r.unit() * r.unit() };
    vec![
        first,
        drag,
        Act::Work,
        back,
        Act::Grind {
            n: 20 + r.pick(500) as u32,
            crowd: if crowd { 0.05 * r.unit() } else { 0.0 },
            wait: 10f64.powf(0.4 + 3.8 * r.unit()) as u64,
            drip,
            gift,
        },
    ]
}

fn search(s: Setup, r: &mut Rng, tries: usize) -> (f64, Vec<Act>) {
    let mut best = (f64::MIN, vec![]);
    for start in 0..6 {
        let mut cur: Vec<Act> = (0..2 + r.pick(10)).map(|_| act(r, s.mode)).collect();
        if start < 3 && s.mode != Mode::Dip {
            let mut top = f64::MIN;
            for _ in 0..80 {
                let c = if matches!(s.mode, Mode::Unseen | Mode::Away) { quick_shape(r) } else { shape(r, start == 1, start == 2 && s.mode == Mode::Crowd) };
                let v = if legal(&c, s.mode) { World::run(s, &c) } else { f64::MIN };
                if v >= top {
                    top = v;
                    cur = c;
                }
            }
        }
        while !legal(&cur, s.mode) {
            cur.retain(|a| !matches!(a, Act::Wait(_) | Act::Grind { .. } | Act::Crowd(_)));
        }
        let mut score = World::run(s, &cur);
        for step in 0..tries {
            let mut c = cur.clone();
            for _ in 0..1 + r.pick(3) {
                let i = r.pick(c.len().max(1));
                match r.pick(6) {
                    0 if c.len() < 60 => c.insert(i, act(r, s.mode)),
                    1 if c.len() > 1 => {
                        c.remove(i);
                    }
                    // the maker's own rhythm: repeat a stretch
                    2 if c.len() < 20 && !c.is_empty() => {
                        let j = i + r.pick(c.len() - i) + 1;
                        let part = c[i..j.min(c.len())].to_vec();
                        c.splice(i..i, part);
                    }
                    3 if !c.is_empty() => c[i] = act(r, s.mode),
                    _ if !c.is_empty() => {
                        c[i] = scaled(c[i], r);
                    }
                    _ => {}
                }
            }
            if !legal(&c, s.mode) {
                continue;
            }
            let v = World::run(s, &c);
            let heat = 2e-4 * (1.0 - step as f64 / tries as f64);
            if v > score || r.unit() < ((v - score) / heat.max(1e-12)).exp() {
                cur = c;
                score = v;
            }
            if score > best.0 {
                best = (score, cur.clone());
            }
        }
    }
    best
}

fn env(name: &str, or: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or)
}

/// An attack that does nothing scores 0, so 0 is the best an attacker can reach when the maker is safe.
///
/// Within half a minute nobody may gain anything. Over four weeks the answer hangs on the other traders, so MODE=alone and
/// MODE=crowd only print what they find: with BACK=16620 others trade half of a wrong price away within an hour, without it
/// nobody ever does, and then the search gets a part of the vault out. docs/known-limits.md says how much.
#[test]
fn nobody_profits() {
    let tiers = [(0, 95, 30), (2, 93, 30), (20, 5, 95), (20, 5, 50), (20, 5, 5)];
    let (rounds, tries, seed) = (env("ROUNDS", 500) as usize, env("TRIES", 1_500) as usize, env("SEED", 0));
    let jobs = Arc::new(Mutex::new(0usize));
    let worst = Arc::new(Mutex::new(Vec::<(f64, Setup, Vec<Act>)>::new()));
    let threads: Vec<_> = (0..env("THREADS", 8))
        .map(|t| {
            let (jobs, worst, only) = (jobs.clone(), worst.clone(), std::env::var("MODE").ok());
            std::thread::spawn(move || {
                let mut r =
                    Rng(0xabcd_ef01_2345_6789 ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ (t + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
                loop {
                    {
                        let mut j = jobs.lock().unwrap();
                        if *j >= rounds {
                            break;
                        }
                        *j += 1;
                    }
                    let mode = match only.as_deref() {
                        Some("dip") => Mode::Dip,
                        Some("alone") => Mode::Alone,
                        Some("crowd") => Mode::Crowd,
                        Some("unseen") => Mode::Unseen,
                        Some("away") => Mode::Away,
                        _ => [Mode::Dip, Mode::Unseen, Mode::Away][r.pick(3)],
                    };
                    let (lp, protocol, creator) = tiers[r.pick(tiers.len())];
                    // over a longer time others would trade an unseen move away
                    let unseen: f64 = match mode {
                        Mode::Unseen => [-1.6, 0.2, 0.7, 1.6, 2.0][r.pick(5)],
                        Mode::Away => [2.3, 3.0, 3.9, 4.6][r.pick(4)],
                        _ => 0.0,
                    };
                    let s = Setup {
                        fees: fee(lp, protocol, creator, [10_000, 5_000, 2_500][r.pick(3)]),
                        picks: Picks([
                            r.pick(3) as u8,
                            r.pick(3) as u8,
                            r.pick(3) as u8,
                            r.pick(3) as u8,
                            r.pick(3) as u8,
                            r.pick(3) as u8,
                        ]),
                        vol: [0.0, 0.03, 0.1, 0.3][r.pick(4)],
                        gap: if mode == Mode::Dip { [-0.7, -0.35, -0.15, 0.15, 0.35, 0.7][r.pick(6)] } else { 0.0 },
                        money: if let Ok(m) = std::env::var("MONEY") { m.parse().unwrap() } else { [0.001, 0.005, 0.02, 0.1, 0.5, 2.0][r.pick(6)] },
                        stock: [0.0, 0.01, 0.1, 0.3][r.pick(4)],
                        // against the price now: it bought before the rise
                        cost: [0.05, 0.3, 0.8, 1.2][r.pick(4)] * (-unseen).exp().min(1.0),
                        mode,
                        loud: [1.0, 95.0 / 30.0, 19.0][r.pick(3)],
                        own: r.pick(2) == 0,
                        ours: if lp > 0 { [0.0, 0.0, 1.0, 3.0, 10.0][r.pick(5)] } else { 0.0 },
                        unseen,
                        swept: unseen != 0.0 || r.pick(3) == 0,
                        deep: [0.0, 0.3, 0.7, 1.2, 2.0][r.pick(5)],
                        slow: [0.0, 0.1, 0.3, 0.7][r.pick(4)],
                        used: [0.0, 0.0, 0.05, 0.3][r.pick(4)],
                        back: if matches!(mode, Mode::Alone | Mode::Crowd) { env("BACK", 0) as f64 } else { 0.0 },
                    };
                    let (v, acts) = search(s, &mut r, tries);
                    worst.lock().unwrap().push((v, s, acts));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let mut w = worst.lock().unwrap().clone();
    w.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    for (mode, name) in [
        (Mode::Dip, "dip, within four slots"),
        (Mode::Alone, "alone, four weeks"),
        (Mode::Crowd, "with a crowd, four weeks"),
        (Mode::Unseen, "after an unseen move, within half a minute"),
        (Mode::Away, "after two minutes away and a large rise, within four slots"),
    ] {
        let group: Vec<_> = w.iter().filter(|x| x.1.mode == mode).collect();
        let wins = group.iter().filter(|x| x.0 > 1e-6).count();
        if group.is_empty() {
            continue;
        }
        println!("{name}: {} setups, {wins} with a profit, best {:.6}% of the pool", group.len(), group[0].0 * 100.0);
        let mut part: Vec<f64> = group.iter().map(|x| x.0.max(0.0) / x.1.money).collect();
        part.sort_by(|a, b| b.partial_cmp(a).unwrap());
        println!("  in parts of the vault: best {:.2}%, one in ten {:.2}%, middle {:.2}%", part[0] * 100.0, part[part.len() / 10] * 100.0, part[part.len() / 2] * 100.0);
        for x in group.iter().take(env("SHOW", 1) as usize).filter(|x| x.0 > 1e-6) {
            println!("  {:.5}% {:?}\n     {:?}", x.0 * 100.0, x.1, x.2);
        }
    }
    if let Some(x) = w.iter().find(|x| !matches!(x.1.mode, Mode::Alone | Mode::Crowd)) {
        assert!(x.0 <= 1e-6, "an attacker made {}% of the pool", x.0 * 100.0);
    }
}

/// Attacks that made up to 6 SOL out of a pool of 40 before 28 December 2026: crash a graduated coin, lend the pool more
/// than it holds, wait or trade until the maker believes both, and buy its coins back cheaply. Each is played as it was
/// found and then searched on from there.
#[test]
fn known_attacks_stay_closed() {
    let mut r = Rng(0x1234_5678_9abc_def1);
    for (i, (s, acts)) in known().into_iter().enumerate() {
        let as_found = World::run(s, &acts);
        assert!(as_found <= 1e-6, "attack {i} pays {:.4} SOL as it was found", as_found * 40.0);
        let (mut cur, mut score) = (acts, as_found);
        for _ in 0..env("TRIES", 1_500) * 4 {
            let mut c = cur.clone();
            let j = r.pick(c.len());
            match r.pick(4) {
                0 if c.len() < 60 => c.insert(j, act(&mut r, s.mode)),
                1 if c.len() > 1 => {
                    c.remove(j);
                }
                _ => c[j] = scaled(c[j], &mut r),
            }
            if legal(&c, s.mode) {
                let v = World::run(s, &c);
                if v >= score {
                    (cur, score) = (c, v);
                }
            }
        }
        assert!(score <= 1e-6, "attack {i} grows into one that pays {:.4} SOL: {cur:?}", score * 40.0);
    }
}

#[rustfmt::skip]
fn known() -> Vec<(Setup, Vec<Act>)> {
    vec![
        (Setup { fees: fee(20, 5, 95, 2500), picks: Picks([0, 0, 2, 2, 0, 2]), vol: 0.3, gap: 0.0, money: 0.005, stock: 0.3, cost: 0.05, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(2.0), Act::Work, Act::Wash(0.017660359211554382), Act::Wash(0.7358256535681643), Act::Grind { n: 29, crowd: 0.00032080983214344884, wait: 224, drip: 0.002483167608445166, gift: 0.0006596777684306412 }, Act::Crowd(0.03813372241565851), Act::Wash(0.2282732168668289), Act::Crowd(0.0017274880445537345), Act::Sell(0.00011635952123131367), Act::Crowd(0.009810934856555787), Act::Sell(0.017301283082318597), Act::Wash(0.3109868684323232), Act::Crowd(0.004081743132222234), Act::Work, Act::Sell(0.12901661484260304), Act::Grind { n: 297, crowd: 0.0009738996707225804, wait: 4, drip: 1.3430114648425694e-5, gift: 0.0 }, Act::Wash(1.0220373146230726), Act::Grind { n: 259, crowd: 0.0, wait: 8, drip: 0.0007385494942215538, gift: 0.00013449301400523338 }, Act::Wash(1.004072455174474), Act::Work, Act::Wash(1.0732043365240564), Act::Grind { n: 279, crowd: 0.0, wait: 25, drip: 8.587384394063618e-5, gift: 0.0 }, Act::Wash(1.0388427494776564), Act::Work, Act::Lend(-1.0), Act::Wash(1.084120109644009), Act::Wait(0), Act::Work, Act::Wash(1.0116682984167717), Act::Work, Act::Sell(0.005094731763019006), Act::Work, Act::Wash(1.0330642032035622), Act::Work, Act::Work, Act::Wash(1.0768243591954776), Act::Grind { n: 149, crowd: 0.0005249624577577842, wait: 491, drip: 0.0, gift: 0.0 }, Act::Wash(1.0209818301267168), Act::Work, Act::Lend(-1.24259187912239), Act::Lend(0.18727849835256072), Act::Wash(0.9454932892286796), Act::Work, Act::Crowd(0.035323720353904), Act::Wash(0.9674005244270383), Act::Work, Act::Wash(1.0024799487938785), Act::Wash(0.002297649324491463), Act::Donate(0.0005217292713600089), Act::Work, Act::Grind { n: 1000, crowd: 0.006602004458936769, wait: 148, drip: -1.0053232487944439e-5, gift: 0.0 }, Act::Crowd(0.7791119271545807), Act::Sell(0.022360231564587163), Act::Grind { n: 244, crowd: 0.0, wait: 369, drip: 0.0, gift: 0.0 }, Act::Lend(19.610150156487844), Act::Grind { n: 549, crowd: 0.003921134969842847, wait: 529, drip: -0.0003322326874942254, gift: 0.0 }]),
        (Setup { fees: fee(20, 5, 95, 2500), picks: Picks([0, 0, 1, 2, 0, 2]), vol: 0.1, gap: 0.0, money: 0.005, stock: 0.3, cost: 0.15, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(1.948115733664929), Act::Work, Act::Sell(0.008650504170876967), Act::Work, Act::Sell(0.000409581160375352), Act::Wash(0.9927339559315141), Act::Grind { n: 35, crowd: 0.024063024424650695, wait: 373, drip: 0.0, gift: 4.413938401191667e-6 }, Act::Wait(25118), Act::Wash(0.994381971812795), Act::Sell(0.0035159583258249417), Act::Sell(0.00014727596452006748), Act::Work, Act::Work, Act::Wash(0.9909561503322574), Act::Work, Act::Sell(0.0032314758956674236), Act::Wash(1.0083446117366104), Act::Grind { n: 269, crowd: 0.00015134943594225628, wait: 1, drip: -0.0004861016986024603, gift: 2.5902882160238864e-5 }, Act::Work, Act::Wash(1.0135834944300466), Act::Work, Act::Wash(0.9499363710694058), Act::Grind { n: 145, crowd: 0.020236331290881173, wait: 575, drip: 1.3083638466438201e-5, gift: 4.9828500032624517e-5 }, Act::Work, Act::Buy(0.00658002204491433), Act::Wait(1235747), Act::Wash(0.9903265840379485), Act::Grind { n: 17, crowd: 0.0, wait: 38, drip: 5.9848379694476695e-6, gift: 0.0 }, Act::Lend(10.42131811582493), Act::Grind { n: 86, crowd: 0.07178353321884476, wait: 1967, drip: -0.0011924190927093535, gift: 0.0 }]),
        (Setup { fees: fee(2, 93, 30, 9500), picks: Picks([0, 1, 1, 1, 0, 2]), vol: 0.0, gap: 0.0, money: 0.005, stock: 0.3, cost: 0.05, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Wait(12797), Act::Lend(-1.0), Act::Sell(0.2859499516409293), Act::Sell(2.0), Act::Lend(19.127480271185643), Act::Grind { n: 148, crowd: 0.0, wait: 617, drip: 0.0, gift: 0.0 }, Act::Lend(0.6442023001988331), Act::Crowd(0.23043292114862296), Act::Grind { n: 191, crowd: 0.0, wait: 15284, drip: 1.5435426911417398e-6, gift: 0.0 }, Act::Work, Act::Wait(84307), Act::Lend(0.026147122557975713), Act::Lend(0.12180477004001612), Act::Wait(224105), Act::Crowd(0.861049031692375), Act::Work, Act::Wait(9), Act::Buy(0.011657672452586566), Act::Grind { n: 138, crowd: 0.0, wait: 1, drip: 1.4520542752515742e-6, gift: 0.0018507015372058433 }, Act::Lend(-0.22542587480778686), Act::Crowd(2.280661348416017), Act::Sell(0.001424669573660404), Act::Lend(4.021869924540187), Act::Crowd(4.99878377762922), Act::Crowd(0.09687314930301423), Act::Crowd(1.189163686403609), Act::Lend(6.500104112649069), Act::Grind { n: 34, crowd: 0.0, wait: 92, drip: -7.390616068688282e-5, gift: 0.0 }, Act::Buy(0.009581603407426299), Act::Crowd(0.33524253585756286), Act::Work]),
        (Setup { fees: fee(20, 5, 50, 2500), picks: Picks([0, 2, 0, 0, 0, 2]), vol: 0.03, gap: 0.0, money: 0.005, stock: 0.3, cost: 0.05, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(2.0), Act::Work, Act::Wash(1.9190139058656979), Act::Work, Act::Wash(1.894595792575977), Act::Work, Act::Sell(0.00030448009459399245), Act::Donate(0.0012863582200590058), Act::Grind { n: 376, crowd: 0.022251641343866178, wait: 0, drip: 0.00019703231849584063, gift: 0.0 }, Act::Wash(1.9300393399311893), Act::Work, Act::Wash(2.0599407870439426), Act::Work, Act::Lend(20.0), Act::Grind { n: 208, crowd: 6.683262087821717e-6, wait: 9915, drip: 0.0001785942220873526, gift: 0.00013982042809092848 }, Act::Wait(5197), Act::Crowd(0.27701727961102823), Act::Lend(0.4419418712557108), Act::Donate(0.14549135452480763), Act::Crowd(0.01798340178447413), Act::Crowd(0.0038527187224857745), Act::Grind { n: 175, crowd: 0.007570599818832345, wait: 1, drip: -0.0005922413722803504, gift: 0.0 }]),
        (Setup { fees: fee(2, 93, 30, 9500), picks: Picks([1, 1, 2, 1, 0, 2]), vol: 0.0, gap: 0.0, money: 0.005, stock: 0.3, cost: 0.15, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(0.04110430806037576), Act::Sell(1.1035297334549854), Act::Sell(0.19239432363476808), Act::Wait(2339082), Act::Sell(0.000744680084741238), Act::Lend(20.0), Act::Work, Act::Wait(4159), Act::Wait(1262), Act::Wait(134365), Act::Wait(3345845), Act::Grind { n: 43, crowd: 0.0, wait: 3623, drip: -3.073465171794309e-6, gift: 0.0 }, Act::Crowd(0.009867702559215848), Act::Work, Act::Lend(0.21877808677324886), Act::Crowd(0.025202002229668664), Act::Crowd(0.9277713408945563), Act::Grind { n: 21, crowd: 0.005665717943538569, wait: 2980, drip: 9.945978002648838e-7, gift: 0.0 }, Act::Buy(0.020648680646720662), Act::Grind { n: 1, crowd: 0.0, wait: 152, drip: 1.8346322082176175e-6, gift: 0.0 }, Act::Wait(2), Act::Crowd(0.12017453489210403), Act::Crowd(0.011352744638932015), Act::Grind { n: 22, crowd: 0.0, wait: 0, drip: 0.0, gift: 0.0008034575565749302 }, Act::Crowd(0.2796013938913115), Act::Work, Act::Crowd(0.2325590656528614), Act::Donate(0.23805261246026366), Act::Crowd(0.024294344606371053), Act::Work]),
        (Setup { fees: fee(2, 93, 30, 10000), picks: Picks([0, 0, 1, 1, 1, 2]), vol: 0.03, gap: 0.0, money: 0.005, stock: 0.3, cost: 0.05, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Work, Act::Wait(1343720), Act::Sell(2.0), Act::Lend(0.07889648617864324), Act::Sell(0.0774009296173613), Act::Lend(0.0035489495743720343), Act::Lend(20.0), Act::Work, Act::Work, Act::Wait(3282800), Act::Lend(0.4052961779364418), Act::Work, Act::Crowd(0.10598670661250113), Act::Grind { n: 19, crowd: 5.8605464919573995e-5, wait: 1890, drip: 1.1511404017521053e-6, gift: 0.0 }, Act::Crowd(0.06085428765894784), Act::Work, Act::Crowd(0.021429477646561345), Act::Work, Act::Crowd(0.8466752179360015), Act::Wait(18542), Act::Work, Act::Buy(0.011402692898606346), Act::Crowd(0.002676376682591207), Act::Wait(567), Act::Grind { n: 243, crowd: 0.0, wait: 1, drip: 0.0, gift: 0.00109036057371462 }]),
        (Setup { fees: fee(2, 93, 30, 9500), picks: Picks([1, 1, 0, 2, 2, 2]), vol: 0.03, gap: 0.0, money: 0.005, stock: 1.0, cost: 0.15, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Crowd(0.02438331174928335), Act::Sell(1.4844046272065483), Act::Lend(0.0026676852851156277), Act::Crowd(0.010766421453387763), Act::Sell(0.05468530662065309), Act::Crowd(0.05931935465651822), Act::Wait(732801), Act::Lend(8.32046672032261), Act::Work, Act::Work, Act::Crowd(0.0066989637474414825), Act::Work, Act::Crowd(0.18981252182469877), Act::Wait(1624016), Act::Work, Act::Lend(0.011449659531115736), Act::Grind { n: 44, crowd: 0.011798180691397545, wait: 3792, drip: 0.0, gift: 0.0 }, Act::Work, Act::Wait(3515981), Act::Work, Act::Work, Act::Buy(0.023590597501772823), Act::Work, Act::Donate(0.0020866815224419664), Act::Lend(0.06342581606717367), Act::Crowd(0.22338641014365562), Act::Wait(3942), Act::Donate(0.29276245790591476), Act::Crowd(1.0264152149333807), Act::Lend(1.5499183132943675), Act::Work, Act::Wait(21), Act::Donate(0.13924401536867795), Act::Buy(0.0002542555360617056), Act::Work, Act::Crowd(0.001240919098455858), Act::Grind { n: 2, crowd: 0.26127556104455, wait: 468, drip: -1.8656398936376107e-5, gift: 1.2098541409500787e-5 }]),
        (Setup { fees: fee(2, 93, 30, 9500), picks: Picks([0, 2, 1, 2, 1, 2]), vol: 0.3, gap: 0.0, money: 0.005, stock: 1.0, cost: 0.15, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(0.36797651841861373), Act::Sell(0.9017252255522185), Act::Crowd(0.006327294221039817), Act::Lend(2.328939479617311), Act::Lend(6.651866793118155), Act::Grind { n: 291, crowd: 0.0002403631796352649, wait: 9900, drip: -5.270394787489109e-6, gift: 0.0 }, Act::Crowd(0.8533821926278238), Act::Crowd(0.14016707635771913), Act::Work, Act::Buy(0.014947440091835691), Act::Work, Act::Grind { n: 131, crowd: 0.00209491993984788, wait: 1, drip: -2.667261054201971e-6, gift: 0.001988776286483911 }]),
        (Setup { fees: fee(2, 93, 30, 9500), picks: Picks([1, 0, 1, 0, 0, 2]), vol: 0.03, gap: 0.0, money: 0.05, stock: 1.0, cost: 0.05, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(0.006168533196175719), Act::Wait(828), Act::Lend(-0.8248729077617091), Act::Sell(2.0), Act::Lend(19.87217993554742), Act::Donate(0.0021843591855149804), Act::Lend(0.08582646029560606), Act::Grind { n: 91, crowd: 0.005316322847934107, wait: 41605, drip: -7.009108903354537e-7, gift: 0.0 }, Act::Crowd(0.11647921867989641), Act::Work, Act::Lend(0.31654113787251686), Act::Grind { n: 122, crowd: 0.0038388217424216785, wait: 68, drip: 0.0, gift: 0.0 }, Act::Donate(0.15194388357724306), Act::Grind { n: 26, crowd: 0.0, wait: 370, drip: -0.0004684311705404429, gift: 0.0 }]),
        (Setup { fees: fee(2, 93, 30, 10000), picks: Picks([0, 1, 2, 2, 1, 2]), vol: 0.3, gap: 0.0, money: 0.005, stock: 1.0, cost: 0.05, mode: Mode::Crowd, loud: 1.0, own: false, ours: 0.0, unseen: 0.0, swept: false, deep: 0.0, slow: 0.0, used: 0.0, back: 0.0 }, vec![Act::Sell(2.0), Act::Donate(0.086418701564534), Act::Wait(27), Act::Lend(-1.0), Act::Lend(20.0), Act::Lend(0.39655982607635415), Act::Grind { n: 215, crowd: 0.0, wait: 8788, drip: 0.0, gift: 0.0008864984644192845 }, Act::Work, Act::Lend(0.010971937123283253), Act::Wait(452), Act::Crowd(0.5568335322212539), Act::Crowd(0.2906800170609191), Act::Grind { n: 77, crowd: 0.0, wait: 555, drip: -0.0001639777542744987, gift: 0.0 }]),
    ]
}
