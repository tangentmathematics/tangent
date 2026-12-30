//! The market maker, with no chain in it.
//!
//! One maker works for one coin. It watches the coin's price and volume, keeps a mid price and a volatility, and
//! quotes a bid under the mid and an offer over it. When the price falls under the bid it buys; when the price rises
//! over the offer it sells just enough of what it holds to get its money back, and burns the rest.
//!
//! The quoting model is Avellaneda and Stoikov's (2008) with pool turnover in place of time. Clark (1973) counted a
//! market in volume long before us. What makes it safe to run on chain is ours: volume is read from the fees pump.fun has
//! booked for the coin, one fill is never larger than the fee schedule makes safe, and fills are paced.
//!
//! Units: money in lamports, coins in base units, prices as ln(lamports per base unit), volume in pool turns (one turn
//! is a volume equal to the money side of the pool).
#![cfg_attr(not(test), no_std)]

pub mod math;
use math::{exp, ln, sqrt};

/// The six choices, three options each: 729 makers.
/// window: turns the mid and volatility look back over.
pub const WINDOW: [f64; 3] = [1.0, 2.0, 4.0];
/// spread: half the gap between bid and offer, in volatilities.
pub const SPREAD: [f64; 3] = [0.75, 1.0, 1.5];
/// lean: how far the bid drops as the maker fills up with coins.
pub const LEAN: [f64; 3] = [0.5, 1.0, 2.0];
/// bite: the largest single fill, in hundredths of a percent of the pool.
pub const BITE_BPS: [u64; 3] = [10, 20, 30];
/// purse: the largest single fill, in hundredths of a percent of the maker's money.
pub const PURSE_BPS: [u64; 3] = [500, 1_000, 2_000];
/// patience: turns before coins that found no buyer are burned.
pub const PATIENCE: [f64; 3] = [8.0, 16.0, 32.0];

/// The half spread stays between 2% and 60% whatever the volatility.
pub const HALF_MIN: f64 = 0.02;
pub const HALF_MAX: f64 = 0.60;
/// Lots are kept in this many age groups.
pub const LOTS: usize = 16;
/// No fill smaller than this: the network fee would eat it.
pub const MIN_FILL: u64 = 2_000_000;
/// A maker that sells nothing quotes its offer this far over the mid (22,000 times the price).
pub const NOT_SELLING: f64 = 10.0;
/// At least this many slots between a fill and the next buy.
pub const FILL_GAP: u64 = 2;
/// At least this many slots between a fill and the next sale (30 seconds, a slot is 0.217 s). The maker does not know what the price did while
/// nobody called it. Whoever knows that it rose far and pushes it back down can buy the maker's coins cheaply. One sale pays
/// for the push only after a rise of 17 times or more, on the pool fees of December 2026. After less they have to hold the
/// wrong price against everyone for as long as several sales take.
pub const SALE_GAP: u64 = 140;
/// After this many slots without a look (49 seconds) the next sale waits as it does after a fill, so that nobody can push the
/// price down and take a sale in one transaction. Pushing it down twice, once to start the wait and once to take the sale,
/// pays only after a rise of 24 times. A buy does not wait.
pub const AWAY: u64 = 225;
/// Slots that count as one turn of volume for the mid and for the age of coins (about a day), so that neither stands
/// still on a quiet coin.
pub const TURN_SLOTS: u64 = 216_000;
/// The best and the worst price it remembers move toward the market by this much a turn of volume (ln 2 in 8 turns), and
/// by one turn at most between two looks. Time alone moves neither: whoever holds a price up on a quiet coin gains
/// nothing by waiting. Turns are counted here as if every trade had paid pump.fun's dearest creator fee, 0.95%, so they
/// are never overstated, and a coin at 0.3% takes three times as long.
pub const FADE: f64 = core::f64::consts::LN_2 / 8.0;
const DEAREST: f64 = 95.0;
/// The depth equation. Of everything the maker has had since the best slow price, the part
///     w = FIRST + (LAST - FIRST) * (1 - exp(-(depth / DEEP)^2))
/// should have been spent, where depth is ln of the best slow price over the price now: 50% near the top, 62% after a fall
/// of 30%, 79% after 50%, 89% after 70%, and never more than 90%. What is missing comes out of new fees at once, and out of
/// the savings a little with every slot that passes.
pub const FIRST: f64 = 0.5;
pub const LAST: f64 = 0.9;
pub const DEEP: f64 = 0.6;
/// Slots in which 1 - 1/e of what is missing comes out of the savings (an hour).
pub const FEED: f64 = 16_620.0;
/// The most that comes out of the savings at once, and the least: smaller steps are not worth a call.
pub const STEP: u64 = 20_000_000;
/// The savings open only this close to the worst price remembered (ln): up to 1.49 times it. Whoever pushes the price up to
/// sell to the maker reaches at most 33% of what comes out, and only if nobody else sells to them meanwhile.
pub const REACH: f64 = 0.4;
/// Slots in which a full allowance may come out of the savings (under two minutes), so that no more of it can be
/// had within one leader's turn, or within half a minute, than trading costs.
pub const CALM: f64 = 500.0;
/// Memory of the slow price, in turns, and the turns in which the best of it and what was spent count half.
pub const SLOW: f64 = 8.0;
pub const FORGET: f64 = 32.0;
/// How far under the mid the bid goes when the allowance is used up, in half spreads, and the part of the distance between
/// the mid and the slow price that the bid goes lower while the mid is above it. Both together take at most BELOW (ln)
/// off the bid the vault alone would allow: 26% of the price. On 334 coins that did as well as no limit, and without one a
/// coin that has just multiplied would fall by half and see no buy.
pub const EMPTY: f64 = 1.5;
pub const SLOW_PART: f64 = 0.5;
pub const BELOW: f64 = 0.3;
/// ln of the price every pump.fun coin starts at (30 SOL against 1,073,000,000 coins). The worst price starts here, so
/// that nobody can push a coin up before its maker first looks at it.
pub const START: f64 = -10.484_835_6;
/// A little under the liquidity (the root of lamports times coins) pump.fun puts into a coin's pool when it graduates, and
/// whose tokens it burns, so that nobody can ever take it out: 4.19e12 today, 4.04e12 when graduating cost 6 SOL. The
/// maker sizes itself by no more than this. Whatever others lend the pool may be gone at the next trade and back at the
/// one after, and the maker sees neither.
pub const GRADUATED: u64 = 4_000_000_000_000;
/// Savings stay locked while the price is over twice the worst one remembered (ln 2). Whoever pushes the price up r times
/// ends up with f = 1 - 1/sqrt(r) of the pool's coins, and f(2 - f) of what the maker then spends reaches them. That is
/// half at r = 2: up to there, a lamport of fees that releases two lamports of buying gives them back one at most.
pub const LOCKED: f64 = core::f64::consts::LN_2;
const BPS: u128 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picks(pub [u8; 6]);

impl Picks {
    pub fn valid(&self) -> bool {
        self.0.iter().all(|p| *p < 3)
    }
    /// 1 to 729: the picks read as a base 3 number. The middle of everything is 365.
    pub fn number(&self) -> u16 {
        1 + self.0.iter().fold(0u16, |n, p| n * 3 + *p as u16)
    }
    fn window(&self) -> f64 { WINDOW[self.0[0] as usize] }
    fn spread(&self) -> f64 { SPREAD[self.0[1] as usize] }
    fn lean(&self) -> f64 { LEAN[self.0[2] as usize] }
    fn bite(&self) -> u64 { BITE_BPS[self.0[3] as usize] }
    fn purse(&self) -> u64 { PURSE_BPS[self.0[4] as usize] }
    fn patience(&self) -> f64 { PATIENCE[self.0[5] as usize] }
}

/// What a trade pays, in hundredths of a percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fees {
    pub lp: u64,
    pub protocol: u64,
    pub creator: u64,
    /// The maker's part of the creator fee, out of 10,000.
    pub share: u64,
    /// `lost` one market cap tier up, where trades may cost less than here.
    pub next: u64,
}
impl Fees {
    pub fn total(&self) -> u64 { self.lp + self.protocol + self.creator }
    /// What a trader never sees again even if they are the coin's creator and own the pool's liquidity too.
    pub fn lost(&self) -> u64 { lost(self.protocol, self.creator, self.share) }
}

pub fn lost(protocol: u64, creator: u64, share: u64) -> u64 { protocol + creator * share / 10_000 }

/// What happened on the market since the last look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flow {
    /// Lamports traded.
    pub volume: u64,
    /// Lamports of protocol fees those trades paid, as pump.fun booked them (or less, never more).
    pub protocol: u64,
    /// The maker's part of the creator fees those trades paid, as booked: it may arrive later. A gift is never in here.
    pub creator: u64,
    /// Lamports of creator fees that reached the maker, or that anybody sent it.
    pub income: u64,
}

/// The curve or the pool as it stands: `quote` lamports against `base` coins on a constant product.
#[derive(Clone, Copy, Debug)]
pub struct Market {
    pub base: u64,
    pub quote: u64,
    pub fees: Fees,
    /// Liquidity that nobody can take out: `GRADUATED` for a pool, no limit on the curve, where nobody can add any.
    pub locked: u64,
}
impl Market {
    pub fn log_price(&self) -> f64 { ln(self.quote as f64 / self.base as f64) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Maker {
    pub picks: Picks,
    /// False until the first look at the market.
    pub seen: bool,
    /// ln of the mid price.
    pub mid: f64,
    /// Variance of ln price around the mid.
    pub var: f64,
    /// Turns of volume seen since the maker started.
    pub clock: f64,
    /// Lamports paid for the coins held now.
    pub cost: u64,
    /// Coins held, by age group; `epoch` is the newest group's number.
    pub lots: [u64; LOTS],
    pub epoch: u64,
    /// Lamports of fills earned by fees and not used yet: never more than `saved_of`.
    pub allow: u64,
    /// Fees seen being paid, to pump.fun and to the maker alike, and not yet matched with income: never more than
    /// `saved_of`.
    pub proof: u64,
    /// ln of the best and of the worst price remembered.
    pub top: f64,
    pub low: f64,
    /// The pool's money side as fills are sized by it: the part of it that belongs to the locked liquidity.
    pub depth: u64,
    pub fill_slot: u64,
    pub look_slot: u64,
    /// ln of the slow price and of the best it was, both 0 in a maker from before they existed.
    pub slow: f64,
    pub peak: f64,
    /// Lamports spent since then and not returned by sales.
    pub used: u64,
    /// When the savings were last asked.
    pub fed_slot: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quotes {
    pub mid: f64,
    /// Volatility: the root of the variance.
    pub vol: f64,
    /// Inventory in full fills.
    pub load: f64,
    /// 0 to 1: how much more money it has than it can use one fill at a time.
    pub rich: f64,
    pub half: f64,
    pub bid: f64,
    pub offer: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// The price is between the bid and the offer.
    Between,
    /// Too soon after the last fill, or no fill earned yet.
    Resting,
    /// Under the bid, with too little money for a fill.
    NoMoney,
    /// Over the offer, with nothing to sell.
    NoCoins,
    /// Over the offer, and a sale would not yet return what the coins cost.
    NoGain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Hold(Hold),
    /// Spend `spend` lamports, fees included, for at least `min_out` coins.
    Buy { spend: u64, min_out: u64 },
    /// Take `take` coins out of the inventory: sell `sell` of them for at least `min_out` lamports, burn the rest.
    /// `owed` is what those coins cost.
    Sell { take: u64, sell: u64, owed: u64, min_out: u64 },
}

/// The largest fill as a share of the pool, in hundredths of a percent.
///
/// Somebody who buys before a fill and sells after it gains at most 2k on what they put in, and pays the trading fee
/// twice. What they cannot get back is `lost`. Half of that leaves the attack a loss at any size.
pub fn bite_bps(picks: &Picks, fees: &Fees) -> u64 {
    // kept in tenths so that a 0.25% fee gives 0.125%, not 0.12%
    (picks.bite() * 10).min(fees.lost() * 10 / 2)
}
/// The most a maker can save up to spend at once, six tenths of `lost` of the pool.
///
/// Somebody who pushes the price up r times pays `lost` on 2(sqrt(r) - 1) pools, there and back, and 1 - 1/r of what the
/// maker then spends reaches them. The maker spends what it had saved and what those same fees release: all of `lost`
/// while the savings are open, up to r = 2, and at most 0.95 of it past that. The sum stays a loss at every r while the
/// savings are under 0.69 of `lost`. The next tier's `lost` counts when it is less: savings filled where trades are dear
/// must not be more than trades cost right across the line.
pub fn saved_of(depth: u64, fees: &Fees) -> u64 { (depth as u128 * fees.lost().min(fees.next) as u128 * 6 / (BPS * 10)) as u64 }
fn bite_of(amount: u64, picks: &Picks, fees: &Fees) -> u64 {
    (amount as u128 * bite_bps(picks, fees) as u128 / (BPS * 10)) as u64
}
/// The largest sale: a quarter of `lost` of the pool, half of what a buy may be. A buy can only be robbed of what it moves.
/// A sale at a price that somebody pushed down r times gives away r times its size.
fn sale_of(amount: u64, picks: &Picks, fees: &Fees) -> u64 {
    (amount as u128 * (picks.bite() * 10).min(fees.lost() * 10 / 4) as u128 / (BPS * 10)) as u64
}

impl Maker {
    pub fn new(picks: Picks, slot: u64) -> Maker {
        Maker { picks, seen: false, mid: 0.0, var: 0.0, clock: 0.0, cost: 0, lots: [0; LOTS], epoch: 0, allow: 0, proof: 0, top: f64::MIN, low: START, depth: 0, fill_slot: 0, look_slot: slot, slow: 0.0, peak: 0.0, used: 0, fed_slot: slot }
    }

    pub fn coins(&self) -> u64 { self.lots.iter().fold(0u64, |a, l| a.saturating_add(*l)) }

    /// Looks at the market: moves the mid and the volatility, earns fills, and returns the coins too old to keep, which
    /// must be burned.
    ///
    /// Pace: a lamport of income lets the maker spend one, and a second one out of its savings if the coin's trades
    /// were booked as paying the maker that lamport and pump.fun another. So whoever makes trades to move the mid, or
    /// sends money to look like trades, and then sells to the maker, has always given up at least as much as the maker
    /// may spend because of it. A gift lets the maker spend the gift and no savings.
    pub fn look(&mut self, market: &Market, flow: Flow, money: u64, slot: u64) -> u64 {
        let p = market.log_price();
        let slots = slot.saturating_sub(self.look_slot);
        let traded = flow.volume as f64 / market.quote as f64;
        let turns = traded + slots as f64 / TURN_SLOTS as f64;
        let old = self.seen;
        if !self.seen {
            self.seen = true;
            self.mid = p;
            self.top = p;
        } else if turns > 0.0 {
            let a = 1.0 - exp(-turns / self.picks.window());
            let d = p - self.mid;
            self.mid += a * d;
            self.var = (1.0 - a) * self.var + a * d * d;
        }
        self.clock += turns;

        let pool = sqrt(market.quote as f64 * market.base as f64);
        self.depth = (market.quote as f64 * (market.locked as f64 / pool).min(1.0)) as u64;
        let most = saved_of(self.depth, &market.fees);
        let paid = (traded * (market.fees.creator as f64 / DEAREST).min(1.0)).min(1.0);
        self.low = p.min(self.low + FADE * paid);
        let proof = self.proof.saturating_add(flow.protocol.min(flow.creator));
        let second = if p <= self.low + LOCKED { flow.income.min(proof) } else { 0 };
        self.proof = (proof - second).min(most);
        let allow = self.allow.saturating_add(flow.income).saturating_add(second);
        let had = self.allow.min(most);
        self.allow = allow.min(most);

        // The best price fades with volume, and only as far as fees pay for it: what the coins held lose in worth comes out
        // of the lamports that found the savings full.
        let held = self.coins();
        let mut fade = FADE * paid;
        if held > 0 {
            fade = fade.min((allow - self.allow) as f64 / (held as f64 * exp(self.top)));
        }
        self.top = p.max(self.top - fade);

        let gone = core::f64::consts::LN_2 / FORGET * turns;
        if self.slow == 0.0 {
            // a maker from before this equation: what it paid for the coins it still holds counts as spent
            (self.slow, self.peak, self.used, self.fed_slot) = (self.mid, self.mid.max(self.top), self.cost, slot);
            if old {
                // Its worst price still hangs on the first price of the curve. Once, on the day of the change, its own mid is
                // taken as fair, so the savings open under the mid and not only after another long fall.
                self.low = self.low.max((self.mid - REACH).min(p));
            }
        } else {
            self.slow += (1.0 - exp(-turns / SLOW)) * (p - self.slow);
            self.peak = self.slow.max(self.peak - gone);
            self.used = (self.used as f64 * exp(-gone)) as u64;
        }
        self.feed(had, most, money, p, slot);
        if slots > AWAY {
            self.fill_slot = slot.saturating_sub(FILL_GAP);
        }
        self.look_slot = self.look_slot.max(slot);
        self.expire()
    }

    /// Lets fees and savings into the allowance, as far as the depth equation asks for them. `had` is the allowance before the
    /// new fees. Time that passes while the allowance is full, or while the price is over the slow price, does not count.
    fn feed(&mut self, had: u64, most: u64, money: u64, p: f64, slot: u64) {
        let deep = (self.peak - p).max(0.0) / DEEP;
        let part = FIRST + (LAST - FIRST) * (1.0 - exp(-deep * deep));
        let need = (part * (money as f64 + self.used as f64) - self.used as f64 - had as f64).max(0.0) as u64;
        let quick = (self.allow - had).min(need);
        self.allow = had + quick;
        let (need, room, step) = (need - quick, most - self.allow, STEP.min(most / 2));
        if p > self.slow || p > self.low + REACH || need == 0 || room < step {
            self.fed_slot = slot;
            return;
        }
        let slots = (slot.saturating_sub(self.fed_slot) as f64).min(FEED);
        let give = room.min((need as f64 * (1.0 - exp(-slots / FEED))) as u64).min((most as f64 * slots / CALM) as u64);
        if give >= step {
            self.allow += give;
            self.fed_slot = slot;
        }
    }

    /// Moves to the current age group and lets go of the groups that are too old.
    fn expire(&mut self) -> u64 {
        let width = self.picks.patience() / LOTS as f64;
        let now = (self.clock / width) as u64;
        let steps = now.saturating_sub(self.epoch);
        if steps == 0 {
            return 0;
        }
        let before = self.coins();
        for i in 0..steps.min(LOTS as u64) {
            self.lots[((self.epoch + 1 + i) % LOTS as u64) as usize] = 0;
        }
        self.epoch = now;
        let left = self.coins();
        let gone = before - left;
        self.cost = if left == 0 { 0 } else { (self.cost as u128 * left as u128 / before as u128) as u64 };
        gone
    }

    /// The more the maker holds, the lower it bids. The offer never leans: in the published model it does, so that a
    /// full maker sells sooner, even under the mid. Here coins that find no buyer are burned, so there is no reason to
    /// sell into weakness, and the attack search found one not to.
    ///
    /// Money moves the quotes too. From the point where the purse no longer limits a fill, to twice that, the bid comes up
    /// to the smallest half spread and the offer goes away: a maker with more than it needs buys small dips and sells
    /// nothing, so what it holds is burned. One that is short of money sells to buy again.
    pub fn quotes(&self, market: &Market, money: u64) -> Quotes {
        let vol = sqrt(self.var);
        let load = self.coins() as f64 / (self.picks.bite() as f64 / 10_000.0 * market.base as f64);
        let half = (self.picks.spread() * vol).max(HALF_MIN).min(HALF_MAX);
        let full = bite_of(self.depth, &self.picks, &market.fees).max(1);
        let rich = (money as f64 * self.picks.purse() as f64 / 10_000.0 / full as f64 - 1.0).max(0.0).min(1.0);
        // The bid the vault alone would allow. Money that may not be spent yet does not make the maker eager, so the bid
        // also looks at how full the allowance is, and at the slow price: above it the maker waits for a lower price.
        // It is never higher than the vault's own bid, and never far under it.
        let bid = |under: f64, full: f64| self.mid - under.max(HALF_MIN) - self.picks.lean() * load * self.var * (1.0 - full);
        let free = rich * (self.allow as f64 / saved_of(self.depth, &market.fees).max(1) as f64).min(1.0);
        let slow = if self.slow == 0.0 { self.mid } else { self.slow };
        let high = bid(half * (1.0 - rich), rich);
        let low = bid(EMPTY * half * (1.0 - free) + SLOW_PART * (self.mid - slow), free);
        let over = if rich < 1.0 { (half / (1.0 - rich)).min(NOT_SELLING) } else { NOT_SELLING };
        Quotes { mid: self.mid, vol, load, rich, half, bid: low.min(high).max(high - BELOW), offer: self.mid + over }
    }

    /// What selling `coins` uses up of `allow`: their worth at the best price it remembers. Somebody
    /// who crashes the price to buy the maker's coins cheaply has to give up what the coins are really worth first.
    fn worth(&self, coins: u64) -> u64 { (coins as f64 * exp(self.top)) as u64 }

    /// What to do now with `money` lamports ready to spend. `slack_bps` is how far under its own quote the maker takes.
    pub fn plan(&self, market: &Market, money: u64, slot: u64, slack_bps: u64) -> Plan {
        let q = self.quotes(market, money);
        let p = market.log_price();
        let resting = slot < self.fill_slot.saturating_add(FILL_GAP);
        let (b, t) = (market.quote as u128, market.base as u128);
        let fee = market.fees.total() as u128;
        if p < q.bid {
            if resting {
                return Plan::Hold(Hold::Resting);
            }
            // the money that lifts the price exactly to the bid
            let room = (market.quote as f64 * (exp((q.bid - p) / 2.0) - 1.0)) as u64;
            let purse = (money as u128 * self.picks.purse() as u128 / BPS) as u64;
            let size = room.min(bite_of(self.depth.min(market.quote), &self.picks, &market.fees)).min(purse);
            let spend = size.min(self.allow);
            if spend < MIN_FILL {
                return Plan::Hold(if size < MIN_FILL { if purse < MIN_FILL { Hold::NoMoney } else { Hold::Between } } else { Hold::Resting });
            }
            let net = spend as u128 * BPS / (BPS + fee);
            let out = t * net.saturating_sub(2) / (b + net);
            Plan::Buy { spend, min_out: (out * (BPS - slack_bps as u128) / BPS) as u64 }
        } else if p > q.offer {
            let held = self.coins();
            if held == 0 {
                return Plan::Hold(Hold::NoCoins);
            }
            if slot < self.fill_slot.saturating_add(SALE_GAP) {
                return Plan::Hold(Hold::Resting);
            }
            // the coins that bring the price exactly down to the offer
            let room = (market.base as f64 * (exp((p - q.offer) / 2.0) - 1.0)) as u64;
            let part = (t * self.depth.min(market.quote) as u128 / b) as u64;
            let size = room.min(sale_of(part, &self.picks, &market.fees)).min(held);
            let value = |coins: u64| (coins as u128 * b / t) as u64;
            if value(size) < MIN_FILL {
                return Plan::Hold(Hold::Between);
            }
            // of `take` coins, sell exactly enough to have their cost left after the fee
            let split = |take: u64| -> Option<(u64, u64)> {
                let owed = (self.cost as u128 * take as u128 + held as u128 - 1) / held as u128;
                let gross = (owed * BPS + (BPS - fee) - 1) / (BPS - fee) + 3;
                if gross >= b {
                    return None;
                }
                let sell = (t * gross + (b - gross) - 1) / (b - gross) + 1;
                if sell < take as u128 { Some((owed as u64, sell as u64)) } else { None }
            };
            let Some((mut owed, mut sell)) = split(size) else { return Plan::Hold(Hold::NoGain) };
            let mut take = size;
            let worth = self.worth(sell);
            if worth > self.allow {
                take = (size as f64 * (self.allow as f64 / worth as f64)) as u64;
                if value(take) < MIN_FILL {
                    return Plan::Hold(Hold::Resting);
                }
                let Some(less) = split(take) else { return Plan::Hold(Hold::NoGain) };
                (owed, sell) = less;
            }
            Plan::Sell { take, sell, owed, min_out: (owed as u128 * (BPS - slack_bps as u128) / BPS) as u64 }
        } else {
            Plan::Hold(Hold::Between)
        }
    }

    pub fn bought(&mut self, spent: u64, coins: u64, slot: u64) {
        let i = (self.epoch % LOTS as u64) as usize;
        self.lots[i] = self.lots[i].saturating_add(coins);
        self.cost = self.cost.saturating_add(spent);
        self.allow = self.allow.saturating_sub(spent);
        self.used = self.used.saturating_add(spent);
        self.fill_slot = slot;
    }

    /// `take` coins left the inventory, oldest first, and `owed` lamports of its cost with them; `sell` of them were sold.
    pub fn sold(&mut self, take: u64, sell: u64, owed: u64, slot: u64) {
        let mut left = take;
        for i in 1..=LOTS as u64 {
            let l = &mut self.lots[((self.epoch + i) % LOTS as u64) as usize];
            let n = left.min(*l);
            *l -= n;
            left -= n;
        }
        self.cost = if self.coins() == 0 { 0 } else { self.cost.saturating_sub(owed) };
        self.allow = self.allow.saturating_sub(self.worth(sell));
        self.used = self.used.saturating_sub(owed);
        self.fill_slot = slot;
    }
}
