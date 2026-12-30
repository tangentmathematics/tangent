//! The maker against the rules simpler buyback bots use, on the same real coins with the same creator fees coming in.
//!   node replay/fetch.mjs                                   the candles first
//!   cargo run --release --example replay                    24 coins, half of the creator fee to the maker
//!   cargo run --release --example replay -- replay/other    other coins
//!   cargo run --release --example replay -- replay/data 10000    all of the creator fee
//!
//! Each candle is walked open, low or high, high or low, close, with a quarter of its volume at each step. Fees are
//! pump.fun's schedule and reach the maker once a minute. A trade pays the pool's fees and moves the price it gets by its
//! own size, but it does not change the candles that follow. So this compares what each rule paid for its coins. It does
//! not say what the coin's price would have done.
use keeper_engine::*;
use std::collections::BTreeMap;

const MIN: f64 = MIN_FILL as f64;
const NAMES: [&str; 5] =
    ["tangent, keeper 365", "spends fees at once", "spends fees every hour", "spends fees at every 1 SOL", "buys every 10% drop"];

struct Coin {
    name: String,
    sol: f64,
    reserve: f64,
    cap: f64,
    rows: Vec<[f64; 6]>,
}

impl Coin {
    fn read(path: &std::path::Path) -> Coin {
        let text = std::fs::read_to_string(path).unwrap();
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().unwrap().split(',').collect();
        let rows = lines.map(|l| l.split(',').map(|x| x.parse().unwrap()).collect::<Vec<f64>>().try_into().unwrap());
        let number = |i: usize| head[i].parse().unwrap();
        Coin {
            name: head[0].into(),
            sol: number(1),
            reserve: number(2),
            cap: number(3),
            rows: rows.filter(|r: &[f64; 6]| r[4] > 0.0).collect(),
        }
    }
}

/// pump.fun's fees in hundredths of a percent, by market cap in SOL.
fn fees(cap: f64, share: u64) -> Fees {
    const CREATOR: [(f64, u64); 9] = [
        (420.0, 30),
        (1_470.0, 95),
        (2_460.0, 90),
        (3_440.0, 85),
        (4_420.0, 80),
        (9_820.0, 75),
        (14_740.0, 70),
        (98_240.0, 40),
        (f64::INFINITY, 5),
    ];
    let tier = CREATOR.iter().position(|(to, _)| cap < *to).unwrap();
    let creator = CREATOR[tier].1;
    let (lp, protocol) = if cap < 420.0 { (2, 93) } else { (20, 5) };
    let next = CREATOR.get(tier + 1).map_or(u64::MAX, |(_, creator)| lost(5, *creator, share));
    Fees { lp, protocol, creator, share, next }
}

enum Rule {
    Tangent(Maker),
    AtOnce,
    EveryHour { last: Option<u64> },
    EverySol,
    EveryDrop { top: f64 },
}

enum Did {
    Bought { spent: f64 },
    Sold { got: f64 },
}

impl Rule {
    fn new(i: usize, picks: Picks) -> Rule {
        match i {
            0 => Rule::Tangent(Maker::new(picks, 0)),
            1 => Rule::AtOnce,
            2 => Rule::EveryHour { last: None },
            3 => Rule::EverySol,
            _ => Rule::EveryDrop { top: f64::MIN },
        }
    }

    fn step(&mut self, m: &Market, flow: Flow, money: f64, slot: u64) -> Option<Did> {
        let price = (m.quote as f64 / m.base as f64).ln();
        let buys = match self {
            Rule::Tangent(maker) => {
                maker.look(m, flow, money as u64, slot);
                return match maker.plan(m, money as u64, slot, 0) {
                    Plan::Hold(_) => None,
                    Plan::Buy { spend, min_out } => {
                        maker.bought(spend, min_out, slot);
                        Some(Did::Bought { spent: spend as f64 })
                    }
                    Plan::Sell { take, sell, owed, .. } => {
                        maker.sold(take, sell, owed, slot);
                        Some(Did::Sold { got: owed as f64 })
                    }
                };
            }
            Rule::AtOnce => money > MIN,
            Rule::EveryHour { last } => {
                let hour = slot / 9_000;
                let go = *last != Some(hour) && money >= MIN;
                if go {
                    *last = Some(hour);
                }
                go
            }
            Rule::EverySol => money >= 1e9,
            Rule::EveryDrop { top } => {
                *top = top.max(price);
                let go = price <= *top + 0.9f64.ln() && money >= MIN;
                if go {
                    *top = price;
                }
                go
            }
        };
        buys.then(|| Did::Bought { spent: money.floor() })
    }
}

#[derive(Default, Clone, Copy)]
struct Out {
    buys: u32,
    sales: u32,
    robbable: u32,
    income: f64,
    spent: f64,
    back: f64,
    coins: f64,
    volume: f64,
    traded: f64,
}

impl Out {
    fn paid(&self) -> f64 {
        self.spent / self.coins
    }
    /// How far under the coin's average price (volume over coins traded) it bought.
    fn under(&self) -> f64 {
        1.0 - self.paid() / (self.volume / self.traded)
    }
}

/// The most somebody gains, in parts of the pool, who buys before a fill of `k` of the pool and sells after it, losing
/// `lost` of each trade.
fn robbed(k: f64, lost: f64) -> f64 {
    (1..=400)
        .map(|i| {
            let put_in = (i as f64 / 400.0).powi(2) * 3.0;
            let quote = 1.0 + put_in * (1.0 - lost);
            let (got, then) = (1.0 - 1.0 / quote, quote + k);
            (then - 1.0 / (1.0 / then + got)) * (1.0 - lost) - put_in
        })
        .fold(0.0, f64::max)
}

fn run(c: &Coin, mut rule: Rule, share: u64) -> Out {
    let last = c.rows.last().unwrap()[4];
    let supply = c.cap / last * 1e6; // base units, 6 decimals
    let pool = c.reserve / 2.0 / c.sol * 1e9;
    let k = pool * pool / (last / c.sol * 1e3); // quote x base, from the last reserves and price
    let (mut o, mut money, mut late) = (Out::default(), 0.0f64, 0.0f64);
    for r in &c.rows {
        let path = if r[4] >= r[1] { [r[1], r[3], r[2], r[4]] } else { [r[1], r[2], r[3], r[4]] };
        let mut income = late as u64;
        money += late;
        late = 0.0;
        for (i, usd) in path.iter().enumerate() {
            let price = usd / c.sol * 1e3; // lamports per base unit
            let fees = fees(usd * supply / 1e6 / c.sol, share);
            let m = Market { base: (k / price).sqrt() as u64, quote: (k * price).sqrt() as u64, fees, locked: if fees.lp > 0 { GRADUATED } else { u64::MAX } };
            let volume = r[5] / 4.0 / c.sol * 1e9;
            let mine = volume * fees.creator as f64 / 1e4 * share as f64 / 1e4;
            late += mine;
            o.income += mine;
            o.volume += volume;
            o.traded += volume / price;
            // half of the protocol fee: a pool may pay part of it out before the keeper can see it
            let flow = Flow { volume: volume as u64, protocol: (volume * fees.protocol as f64 / 2e4) as u64, creator: mine as u64, income };
            income = 0;
            let slot = ((r[0] - c.rows[0][0]) / 0.4) as u64 + i as u64 * 37;
            match rule.step(&m, flow, money, slot) {
                None => {}
                Some(Did::Sold { got }) => {
                    money += got;
                    o.back += got;
                    o.sales += 1;
                }
                Some(Did::Bought { spent }) => {
                    let (base, quote) = (m.base as f64, m.quote as f64);
                    let net = spent / (1.0 + fees.total() as f64 / 1e4);
                    money -= spent;
                    o.spent += spent;
                    o.coins += base * net / (quote + net);
                    o.buys += 1;
                    o.robbable += (robbed(spent / quote, fees.lost() as f64 / 1e4) > 1e-9) as u32;
                }
            }
        }
    }
    o
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        f64::NAN
    } else {
        (v[(n - 1) / 2] + v[n / 2]) / 2.0
    }
}
fn percent(x: f64) -> String {
    format!("{:+.1}%", x * 100.0)
}
fn picks(number: usize) -> Picks {
    Picks(std::array::from_fn(|i| ((number - 1) / 3usize.pow(5 - i as u32) % 3) as u8))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().map_or("replay/data", |s| s);
    let share: u64 = args.get(1).map_or(5_000, |s| s.parse().expect("a share out of 10,000"));
    let files: BTreeMap<_, _> = std::fs::read_dir(dir)
        .expect("no candles: run node replay/fetch.mjs first")
        .map(|f| f.unwrap().path())
        .map(|p| (p.file_name().unwrap().to_owned(), p))
        .collect();
    let coins: Vec<Coin> = files.values().map(|p| Coin::read(p)).collect();
    println!(
        "{} coins, {} candles, {}% of the creator fee to the buyer\n",
        coins.len(),
        coins.iter().map(|c| c.rows.len()).sum::<usize>(),
        share as f64 / 100.0
    );

    let all: Vec<Vec<Out>> = (0..NAMES.len()).map(|i| coins.iter().map(|c| run(c, Rule::new(i, picks(365)), share)).collect()).collect();
    let under = |outs: &[Out]| median(outs.iter().filter(|o| o.buys > 0).map(Out::under).collect());

    println!(
        "{:<27} {:>6} {:>6} {:>10}   {:>18}   {:>16}   {}",
        "rule", "buys", "sales", "fees used", "paid, median coin", "can be robbed", "coins where tangent paid less"
    );
    for (name, outs) in NAMES.iter().zip(&all) {
        let sum = |f: fn(&Out) -> f64| outs.iter().map(f).sum::<f64>();
        let (buys, robbable) = (sum(|o| o.buys as f64), sum(|o| o.robbable as f64));
        let pairs: Vec<bool> =
            all[0].iter().zip(outs).filter(|(a, b)| a.buys > 0 && b.buys > 0).map(|(a, b)| a.paid() < b.paid()).collect();
        let less = if *name == NAMES[0] { String::new() } else { format!("{} of {}", pairs.iter().filter(|w| **w).count(), pairs.len()) };
        println!(
            "{:<27} {:>6} {:>6} {:>9.0}%   {:>18}   {:>6} ({:>5.1}%)   {}",
            name,
            buys,
            sum(|o| o.sales as f64),
            sum(|o| o.spent - o.back) / sum(|o| o.income) * 100.0,
            percent(-under(outs)),
            robbable,
            robbable / buys * 100.0,
            less
        );
    }
    println!("paid: against the coin's average price, volume over coins traded. can be robbed: a buy large enough that somebody\nwho buys before it and sells after it makes a profit.\n");

    let settings: Vec<usize> = (1..=729).collect();
    let mut every: Vec<(f64, u32, u32)> = std::thread::scope(|s| {
        let parts: Vec<_> = settings
            .chunks(92)
            .map(|part| {
                let coins = &coins;
                s.spawn(move || {
                    part.iter()
                        .map(|n| {
                            let outs: Vec<Out> = coins.iter().map(|c| run(c, Rule::new(0, picks(*n)), share)).collect();
                            (
                                median(outs.iter().filter(|o| o.buys > 0).map(Out::under).collect()),
                                outs.iter().map(|o| o.robbable).sum(),
                                outs.iter().map(|o| o.buys).sum(),
                            )
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    });
    every.sort_by(|a, b| a.0.total_cmp(&b.0));
    let best = all[1..].iter().map(|o| under(o)).fold(f64::MIN, f64::max);
    println!(
        "all 729 settings: median from {} to {}, {} of {} buys can be robbed, {} settings paid less than every other rule\n",
        percent(-every[728].0),
        percent(-every[0].0),
        every.iter().map(|e| e.1).sum::<u32>(),
        every.iter().map(|e| e.2).sum::<u32>(),
        every.iter().filter(|e| e.0 > best).count()
    );

    println!(
        "{:<14} {:>12} {:>6} {:>6} {:>10}   {}",
        "keeper 365", "coin's price", "buys", "sales", "fees used", "paid against the average"
    );
    for (c, o) in coins.iter().zip(&all[0]) {
        let name: String = c.name.trim_end_matches(" / SOL").chars().take(14).collect();
        println!(
            "{:<14} {:>12} {:>6} {:>6} {:>9.0}%   {}",
            name,
            percent(c.rows.last().unwrap()[4] / c.rows[0][1] - 1.0),
            o.buys,
            o.sales,
            (o.spent - o.back) / o.income * 100.0,
            if o.buys > 0 { percent(-o.under()) } else { "never bought".into() }
        );
    }
}
