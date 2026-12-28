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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Dip,
    Alone,
    Crowd,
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

/// Four weeks.
const LONGEST: u64 = 6_048_000;
const B0: f64 = 40e9;
const T0: f64 = 800e12;

impl World {
    fn new(s: Setup) -> World {
        let m = Market { base: T0 as u64, quote: B0 as u64, fees: s.fees };
        let mut k = Maker::new(s.picks, 0);
        k.seen = true;
        k.mid = m.log_price() - s.gap;
        k.var = s.vol * s.vol;
        k.allow = u64::MAX;
        k.lots[0] = (s.stock * T0) as u64;
        k.cost = (s.stock * B0 * s.cost) as u64;
        k.proof = u64::MAX;
        k.top = k.mid;
        k.low = k.mid;
        k.depth = m.quote;
        k.look(&m, Flow::default(), 0);
        World {
            m,
            k,
            slot: 100,
            money: s.money * B0,
            volume: 0.0,
            protocol: 0.0,
            creator: 0.0,
            income: 0.0,
            cash: 0.0,
            coins: 0.0,
            s,
            broke: false,
            crowd: 0.0,
            lent: 0.0,
        }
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
            Act::Wait(n) => self.slot += n,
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
            Act::Grind { n, crowd, wait, drip, gift } => {
                for _ in 0..n {
                    if crowd > 0.0 {
                        self.act(Act::Crowd(crowd));
                    }
                    self.slot += wait;
                    self.act(Act::Work);
                    if !(0.1..10.0).contains(&(self.m.quote as f64 / B0)) {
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
                self.k.look(
                    &self.m,
                    Flow {
                        volume: self.volume as u64,
                        protocol: self.protocol as u64,
                        creator: self.creator as u64,
                        income: self.income as u64,
                    },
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
            if w.broke || !(0.1..10.0).contains(&(w.m.quote as f64 / B0)) {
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
        Mode::Dip => time < 4,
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
                let c = shape(r, start == 1, start == 2 && s.mode == Mode::Crowd);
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
                        let f = (r.unit() - 0.5).exp();
                        c[i] = match c[i] {
                            Act::Buy(x) => Act::Buy((x * f).min(2.4)),
                            Act::Sell(x) => Act::Sell((x * f).min(2.0)),
                            Act::Donate(x) => Act::Donate((x * f).min(20.0)),
                            Act::Crowd(x) => Act::Crowd((x * f).min(8.0)),
                            Act::Wash(x) => Act::Wash((x * f).min(20.0)),
                            Act::Wait(n) => Act::Wait(((n as f64 * f) as u64).min(4_000_000)),
                            Act::Work => Act::Work,
                            Act::Lend(x) => Act::Lend((x * f).min(20.0)),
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
                        _ => [Mode::Dip, Mode::Alone, Mode::Crowd][r.pick(3)],
                    };
                    let (lp, protocol, creator) = tiers[r.pick(tiers.len())];
                    let s = Setup {
                        fees: Fees { lp, protocol, creator, share: [10_000, 5_000, 2_500][r.pick(3)] },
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
                        money: [0.001, 0.005, 0.02, 0.05, 0.5, 2.0][r.pick(6)],
                        stock: [0.0, 0.01, 0.1][r.pick(3)],
                        cost: [0.3, 0.8, 1.2][r.pick(3)],
                        mode,
                        loud: [1.0, 95.0 / 30.0, 19.0][r.pick(3)],
                        own: r.pick(2) == 0,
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
    for (mode, name) in
        [(Mode::Dip, "dip, within four slots"), (Mode::Alone, "alone, four weeks"), (Mode::Crowd, "with a crowd, four weeks")]
    {
        let group: Vec<_> = w.iter().filter(|x| x.1.mode == mode).collect();
        let wins = group.iter().filter(|x| x.0 > 1e-6).count();
        if group.is_empty() {
            continue;
        }
        println!("{name}: {} setups, {wins} with a profit, best {:.6}% of the pool", group.len(), group[0].0 * 100.0);
        for x in group.iter().take(2).filter(|x| x.0 > 1e-6) {
            println!("  {:.5}% {:?}\n     {:?}", x.0 * 100.0, x.1, x.2);
        }
    }
    assert!(w[0].0 <= 1e-6, "an attacker made {}% of the pool", w[0].0 * 100.0);
}
