//! The maker's rules on a simulated coin: conservation, limits, and the order of things.
use keeper_engine::*;

pub const CURVE: Fees = Fees { lp: 0, protocol: 95, creator: 30, share: 10_000, next: u64::MAX };
pub const POOL: Fees = Fees { lp: 20, protocol: 5, creator: 95, share: 2_500, next: u64::MAX };

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn pick(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn buy(m: &mut Market, gross: u64) -> u64 {
    let net = gross as u128 * 10_000 / (10_000 + m.fees.total() as u128);
    let out = m.base as u128 * net / (m.quote as u128 + net);
    m.quote += net as u64;
    m.base -= out as u64;
    out as u64
}
fn sell(m: &mut Market, coins: u64) -> u64 {
    let gross = m.quote as u128 * coins as u128 / (m.base as u128 + coins as u128);
    m.quote -= gross as u64;
    m.base += coins;
    (gross - (gross * m.fees.total() as u128 + 9_999) / 10_000) as u64
}

/// 200 coins, 2,000 trades each, every kind of maker: money and coins always add up, and every fill keeps its promise.
#[test]
fn every_fill_keeps_its_promise() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut buys, mut sells, mut aged_out) = (0u64, 0u64, 0u64);
    for coin in 0..200u64 {
        let picks =
            Picks([rng.pick(3) as u8, rng.pick(3) as u8, rng.pick(3) as u8, rng.pick(3) as u8, rng.pick(3) as u8, rng.pick(3) as u8]);
        assert!(picks.valid() && (1..=729).contains(&picks.number()));
        let fees = if coin % 2 == 0 { CURVE } else { POOL };
        let mut m = Market { base: 1_073_000_000_000_000 / (1 + coin % 4), quote: 30_000_000_000 * (1 + coin % 4), fees, locked: u64::MAX };
        let mut k = Maker::new(picks, 0);
        let (mut money, mut held, mut slot) = (0u64, 0u64, 0u64);
        let (mut fees_in, mut spent, mut back) = (0u64, 0u64, 0u64);
        let size = 0.002 + rng.unit() * 0.05;
        for _ in 0..2_000 {
            slot += 1 + rng.next() % 40;
            // somebody trades
            let x = (m.quote as f64 * size * rng.unit() * rng.unit()) as u64 + 1_000;
            let volume = if rng.unit() < 0.5 {
                buy(&mut m, x);
                x
            } else {
                let c = (m.base as f64 * size * rng.unit() * rng.unit()) as u64 + 1_000;
                sell(&mut m, c)
            };
            let income = volume * fees.creator * fees.share / 100_000_000;
            let protocol = volume * fees.protocol / 10_000;
            money += income;
            fees_in += income;
            let before = k;
            let gone = k.look(&m, Flow { volume, protocol, creator: income, income }, money, slot);
            held -= gone;
            aged_out += gone;
            assert_eq!(held, k.coins());
            assert!(k.var >= 0.0 && k.mid.is_finite());
            let full = m.quote as u128 * bite_bps(&picks, &fees) as u128 / 100_000;
            assert!(k.depth <= m.quote && k.low <= m.log_price() && k.top >= m.log_price());
            assert!(
                k.allow.max(k.proof) as u128 <= m.quote as u128 * fees.lost() as u128 / 10_000,
                "a burst stays under what an attacker loses"
            );
            let most = saved_of(k.depth, &fees);
            let slots = slot.saturating_sub(before.fed_slot).min(FEED as u64);
            let fed = (most as f64 * slots as f64 / CALM) as u64;
            assert!(
                k.allow <= before.allow + income + income.min(before.proof + protocol.min(income)) + fed + 1,
                "more than fees only as fast as the savings open"
            );
            if m.log_price() > k.low + LOCKED {
                assert!(k.allow <= before.allow + income, "savings are locked");
            }
            if m.log_price() > k.low + REACH || m.log_price() > k.slow {
                assert!(k.allow <= before.allow + income + income.min(before.proof + protocol.min(income)), "too far over the low");
            }
            assert!(k.peak >= k.slow && k.allow <= before.allow.max(most));
            // what the depth equation asks for is never passed, but for what was allowed before
            let part = (k.used as f64 + k.allow as f64) / (money as f64 + k.used as f64).max(1.0);
            assert!(k.allow <= before.allow || part <= LAST + 1e-6, "a tenth stays in the vault: {part}");
            let q = k.quotes(&m, money);
            assert!(
                q.bid <= q.mid - HALF_MIN
                    && q.offer >= q.mid + HALF_MIN
                    && q.half >= HALF_MIN
                    && q.half <= HALF_MAX
                    && (0.0..=1.0).contains(&q.rich)
            );
            if q.rich == 1.0 {
                assert!(q.offer == q.mid + NOT_SELLING, "a rich maker does not sell");
            }
            let p0 = m.log_price();
            match k.plan(&m, money, slot, 50) {
                Plan::Hold(_) => {}
                Plan::Buy { spend, min_out } => {
                    assert!(p0 < q.bid, "buys only under the bid");
                    assert!(spend <= k.allow, "every buy is earned by fees");
                    assert!(spend >= MIN_FILL && spend <= money && spend <= k.allow && spend as u128 <= full);
                    assert!(slot >= before.fill_slot + FILL_GAP);
                    let got = buy(&mut m, spend);
                    assert!(got >= min_out && got > 0);
                    assert!(m.log_price() <= q.bid + 1e-9, "never lifts the price over its bid");
                    money -= spend;
                    spent += spend;
                    held += got;
                    k.bought(spend, got, slot);
                    buys += 1;
                }
                Plan::Sell { take, sell: z, owed, min_out } => {
                    assert!(p0 > q.offer, "sells only over the offer");
                    assert!(z < take && take <= held, "always burns some");
                    let cost0 = k.cost;
                    let got = sell(&mut m, z);
                    assert!(got >= owed && got >= min_out, "gets back what the coins cost: {got} {owed}");
                    assert!(m.log_price() >= q.offer - 1e-9, "never pushes the price under its offer");
                    money += got;
                    back += got;
                    held -= take;
                    let allow0 = k.allow;
                    k.sold(take, z, owed, slot);
                    let best = k.top.exp();
                    assert!(
                        (allow0 - k.allow) as f64 >= (z as f64 * best * 0.999).min(allow0 as f64) - 2.0
                            && z as f64 * best <= allow0 as f64 * 1.001 + 2.0,
                        "a sale is paid for at the best price remembered"
                    );
                    assert!(k.cost <= cost0);
                    sells += 1;
                }
            }
            assert_eq!(held, k.coins());
            assert_eq!(money, fees_in + back - spent, "money only comes from fees and sales, and only leaves in buys");
            if held == 0 {
                assert_eq!(k.cost, 0);
            }
        }
    }
    println!("{buys} buys, {sells} sales, {aged_out} coins aged out");
    assert!(buys > 10_000 && sells > 1_000 && aged_out > 0);
}

fn traded(volume: u64) -> Flow {
    Flow { volume, ..Flow::default() }
}

/// Money sent to the maker without a trade behind it lets it spend that much and no more.
#[test]
fn a_donation_earns_only_itself() {
    let m = Market { base: 14_300_000_000_000_000, quote: 400_000_000_000, fees: CURVE, locked: u64::MAX };
    let mut k = Maker::new(Picks([1; 6]), 0);
    k.look(&m, Flow { volume: 0, protocol: 0, creator: 0, income: 5_000_000 }, 1_000_000_000_000, 0);
    assert_eq!(k.allow, 5_000_000);
    k.look(&m, Flow { volume: 0, protocol: 9_000_000, creator: 0, income: 0 }, 1_000_000_000_000, 0);
    assert_eq!((k.allow, k.proof), (5_000_000, 0), "nor are they matched if the maker got no part");
    k.look(&m, Flow { volume: 0, protocol: 9_000_000, creator: 3_000_000, income: 0 }, 1_000_000_000_000, 0);
    assert_eq!((k.allow, k.proof), (5_000_000, 3_000_000), "fees paid to pump.fun alone earn nothing");
    k.look(&m, Flow { volume: 0, protocol: 0, creator: 0, income: 5_000_000 }, 1_000_000_000_000, 0);
    assert_eq!((k.allow, k.proof), (13_000_000, 0), "3 of the 5 are matched");
    // at three times the price it started from, savings stay where they are however long somebody waits
    let up = Market { base: m.base / 3, ..m };
    k.look(&up, Flow { volume: 0, protocol: 3_000_000, creator: 3_000_000, income: 3_000_000 }, 1_000_000_000_000, 50_000_000);
    assert_eq!((k.allow, k.proof), (16_000_000, 3_000_000));
}

#[test]
fn the_first_look_sets_the_mid() {
    let m = Market { base: 1_000_000_000_000_000, quote: 30_000_000_000, fees: CURVE, locked: u64::MAX };
    let mut k = Maker::new(Picks([1; 6]), 5);
    assert_eq!(k.look(&m, Flow::default(), 1_000_000_000_000, 5), 0);
    assert_eq!(k.mid, m.log_price());
    assert_eq!(k.plan(&m, 10_000_000_000, 5, 50), Plan::Hold(Hold::Between));
    assert_eq!(Picks([1; 6]).number(), 365);
    assert_eq!(Picks([0; 6]).number(), 1);
    assert_eq!(Picks([2; 6]).number(), 729);
}

#[test]
fn bites_shrink_with_the_fee() {
    let wide = Picks([1, 1, 1, 2, 1, 1]);
    assert_eq!(bite_bps(&wide, &CURVE), 300); // tenths: 0.30%, the pick
    assert_eq!(bite_bps(&wide, &POOL), 140); // 0.14%: half of the 0.05% for pump.fun and the maker's 0.23%
    assert_eq!(bite_bps(&wide, &Fees { lp: 25, protocol: 5, creator: 0, share: 10_000, next: u64::MAX }), 25);
    // no creator fee at all
}

#[test]
fn old_coins_are_burned_with_their_cost() {
    let mut m = Market { base: 1_000_000_000_000_000, quote: 40_000_000_000, fees: CURVE, locked: u64::MAX };
    let mut k = Maker::new(Picks([1, 1, 1, 1, 1, 0]), 0); // patience 8 turns
    k.look(&m, Flow::default(), 1_000_000_000_000, 0);
    k.bought(1_000_000_000, 5_000_000, 0);
    m.quote -= 1;
    assert_eq!(k.look(&m, traded(m.quote * 7), 1_000_000_000_000, 10), 0, "kept for 7 turns");
    k.bought(500_000_000, 5_000_000, 20);
    assert_eq!(k.look(&m, traded(m.quote), 1_000_000_000_000, 30), 5_000_000, "the first lot goes at 8 turns");
    assert_eq!((k.coins(), k.cost), (5_000_000, 750_000_000), "with its share of the cost");
    assert_eq!(k.look(&m, traded(m.quote * 100), 1_000_000_000_000, 40), 5_000_000);
    assert_eq!((k.coins(), k.cost), (0, 0));
}
