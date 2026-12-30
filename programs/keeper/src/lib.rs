//! The keeper: a market maker for one pump.fun coin, paid by that coin's creator fees.
//!
//! `launch` makes a coin with its keeper in one go. For a coin that exists, its creator puts the coin's inbox (an address
//! of this program) in the coin's pump.fun fee split, locks the split and calls `open`. Six picks choose the keeper's
//! character and never change. From then on anybody may call `work`, and each call does everything there is to do:
//!   * takes the fees that arrived in the inbox (a small part goes to the house pot, the rest to the coin's vault);
//!   * reads the coin's curve or pool, and how much was traded there since the last call from the fees pump.fun booked;
//!   * moves the mid price and the volatility, and buys a dip or sells into a rise when the quotes say so;
//!   * burns every coin that is not kept for sale.
//! The rules are in `keeper-engine`. The caller chooses the moment, and the engine is built for a caller who first moves
//! the price or the pool.
//!
//! What leaves a vault: SOL for this coin on pump.fun, the rent of the vault's own accounts, and a fixed tip to whoever
//! sent a call that traded. There is no withdraw instruction, and no key this program knows can move a vault's money. Whoever
//! holds the program's upgrade authority could change all of this; giving that up also gives up following pump.fun when it
//! changes the accounts of its trades, which stops every keeper.
use anchor_lang::prelude::*;
use keeper_engine::{Flow, Hold, Maker, Picks, Plan, LOTS};

mod pump;
use pump::{Place, Reading, Side};

declare_id!("2rELCnaKTb6HirYFNCqjaeC7ryJPUzYnLrTfCnZR58NW");

/// How far under the engine's own price a trade may land. Nothing can trade in between, so this only covers rounding.
pub const SLACK_BPS: u64 = 50;
/// Paid by the vault to whoever sent a call that traded: twice the network's base fee.
pub const TIP: u64 = 10_000;
/// Fees under this wait in the inbox for more.
pub const INTAKE_MIN: u64 = 100_000;
/// The house can never take more than this part of a coin's fees.
pub const MAX_HOUSE_BPS: u16 = 2_000;

/// Why a call did not trade. The first five are the engine's.
pub mod why {
    pub const BETWEEN: u8 = 1;
    pub const RESTING: u8 = 2;
    pub const NO_MONEY: u8 = 3;
    pub const NO_COINS: u8 = 4;
    pub const NO_GAIN: u8 = 5;
    pub const PAUSED: u8 = 6;
    /// The curve sold out and pump.fun has not opened the pool yet.
    pub const GRADUATING: u8 = 7;
}

#[program]
pub mod keeper {
    use super::*;

    /// Once, by the program's upgrade authority.
    pub fn init(ctx: Context<Init>, house_bps: u16, min_share_bps: u16) -> Result<()> {
        require!(house_bps <= MAX_HOUSE_BPS, KeeperError::BadSetting);
        require!(min_share_bps >= 1_000 && min_share_bps <= 10_000, KeeperError::BadSetting);
        let a = &ctx.accounts;
        top_up(&a.admin, &a.house, &a.system_program)?;
        let c = &mut ctx.accounts.config;
        c.admin = ctx.accounts.admin.key();
        c.house_mint = Pubkey::default();
        c.house_bps = house_bps;
        c.min_share_bps = min_share_bps;
        c.paused = false;
        c.bump = ctx.bumps.config;
        c.house_bump = ctx.bumps.house;
        c.opened = 0;
        c.reserved = [0; 64];
        Ok(())
    }

    /// Names the house coin, once: a coin that already has a keeper. The pot feeds that keeper from then on.
    pub fn set_house_mint(ctx: Context<SetHouseMint>) -> Result<()> {
        let c = &mut ctx.accounts.config;
        require!(c.house_mint == Pubkey::default(), KeeperError::HouseMintSet);
        c.house_mint = ctx.accounts.book.mint;
        Ok(())
    }

    /// Stops or starts trading for every keeper. Fees still come in, coins still age, and nothing can be taken out.
    pub fn set_paused(ctx: Context<Admin>, paused: bool) -> Result<()> {
        ctx.accounts.config.paused = paused;
        Ok(())
    }

    /// Lowers the house's part, for every coin at once. It can never go up.
    pub fn lower_house_share(ctx: Context<Admin>, house_bps: u16) -> Result<()> {
        let c = &mut ctx.accounts.config;
        require!(house_bps < c.house_bps, KeeperError::BadSetting);
        c.house_bps = house_bps;
        Ok(())
    }

    /// Passes the admin role on (the new admin signs too), or with no new admin gives it up for good. That needs every
    /// keeper running and the pot spoken for, since nobody could change either afterwards.
    pub fn set_admin(ctx: Context<SetAdmin>) -> Result<()> {
        let c = &ctx.accounts.config;
        require!(ctx.accounts.new_admin.is_some() || (!c.paused && (c.house_bps == 0 || c.house_mint != Pubkey::default())), KeeperError::NotFinished);
        ctx.accounts.config.admin = ctx.accounts.new_admin.as_ref().map(|a| a.key()).unwrap_or_default();
        Ok(())
    }

    /// Opens a keeper with six picks, fixed for good, for a coin that already exists. Signed by the wallet that set up
    /// the coin's fee split.
    pub fn open(ctx: Context<Open>, picks: [u8; 6]) -> Result<()> {
        let a = &mut *ctx.accounts;
        let opened = open_book(&mut a.config, &mut a.book, [ctx.bumps.book, ctx.bumps.inbox, ctx.bumps.vault], &a.creator, &a.mint, &a.curve, &a.pool, &a.sharing_config, &a.inbox, &a.vault, &a.system_program, picks)?;
        emit_cpi!(opened);
        Ok(())
    }

    /// A new coin with its keeper, in one instruction: creates the coin on pump.fun, splits its creator fee between the
    /// keeper (`keeper_bps`) and the creator, locks that split, opens the keeper, and makes the creator's first buy.
    pub fn launch(ctx: Context<Launch>, name: String, symbol: String, uri: String, picks: [u8; 6], keeper_bps: u16, buy: u64, min_out: u64) -> Result<()> {
        require!(keeper_bps <= 10_000, KeeperError::BadSetting);
        pump::create_coin(&ctx.accounts, &name, &symbol, &uri)?;
        pump::split_and_lock(&ctx.accounts, keeper_bps)?;
        let a = &mut *ctx.accounts;
        // no pool yet, and a new curve is never complete: any account stands in for it
        let opened = open_book(&mut a.config, &mut a.book, [ctx.bumps.book, ctx.bumps.inbox, ctx.bumps.vault], &a.creator, &a.mint, &a.curve, &a.system_program, &a.sharing_config, &a.inbox, &a.vault, &a.system_program, picks)?;
        if buy > 0 {
            pump::first_buy(&ctx.accounts, buy, min_out)?;
        }
        emit_cpi!(opened);
        Ok(())
    }

    /// Everything a keeper does, in one call. Remaining accounts: pump.fun's 17 for a trade by the vault, on the curve
    /// (`buy_exact_quote_in_v3`) or in the pool (`buy_exact_quote_in_v2`).
    pub fn work<'info>(ctx: Context<'_, '_, 'info, 'info, Work<'info>>) -> Result<()> {
        let ra = ctx.remaining_accounts;
        let mint = ctx.accounts.book.mint;
        let mut done = Box::new(Worked { mint, slot: Clock::get()?.slot, ..Default::default() });
        take_fees(&ctx.accounts.book, &ctx.accounts.config, &ctx.accounts.inbox, &ctx.accounts.vault, &ctx.accounts.house, &ctx.accounts.system_program, &mut done)?;
        let place = pump::check_place(ra, &ctx.accounts.vault.key(), &mint)?;
        do_work(&mut ctx.accounts.book, &ctx.accounts.config, &ctx.accounts.caller, &ctx.accounts.sharing_config, &ctx.accounts.ata_program, ra, place, &mut done)?;
        emit_cpi!(*done);
        Ok(())
    }

    /// Sends the house pot to the house coin's inbox, where its keeper takes it as income.
    pub fn feed_house(ctx: Context<FeedHouse>) -> Result<()> {
        let a = &ctx.accounts;
        let amount = a.house.lamports().saturating_sub(Rent::get()?.minimum_balance(0));
        require!(amount > 0, KeeperError::NothingThere);
        pump::send(&a.house, &a.inbox, &a.system_program, amount, Some(&[b"house", &[a.config.house_bump]]))?;
        emit_cpi!(HouseFed { mint: a.config.house_mint, amount });
        Ok(())
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn open_book<'info>(
    config: &mut Account<'info, Config>,
    book: &mut Account<'info, Book>,
    bumps: [u8; 3],
    creator: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    curve: &AccountInfo<'info>,
    pool: &AccountInfo<'info>,
    sharing_config: &AccountInfo<'info>,
    inbox: &AccountInfo<'info>,
    vault: &AccountInfo<'info>,
    system: &AccountInfo<'info>,
    picks: [u8; 6],
) -> Result<Opened> {
    require!(Picks(picks).valid(), KeeperError::BadPicks);
    pump::check_mint(mint)?;
    let facts = pump::curve_facts(curve, mint.key)?;
    let split = pump::read_split(sharing_config, mint.key, inbox.key)?;
    require!(split.active && split.locked, KeeperError::SplitNotLocked);
    require_keys_eq!(split.admin, *creator.key, KeeperError::NotCreator);
    require!(split.share >= config.min_share_bps as u64, KeeperError::ShareTooLow);
    // pump.fun pays everyone in a split or nobody, and refuses to pay a program: the creator, who signs, is a wallet
    require!(!split.others, KeeperError::OthersInSplit);
    // the fees really go to that split
    require_keys_eq!(facts.creator, *sharing_config.key, KeeperError::BadSplit);
    if facts.complete {
        require_keys_eq!(pump::pool_creator(pool, mint.key)?, *sharing_config.key, KeeperError::BadSplit);
    }
    // both exist from now on, so that a small transfer into them always lands
    top_up(creator, inbox, system)?;
    top_up(creator, vault, system)?;

    let clock = Clock::get()?;
    config.opened += 1;
    book.mint = *mint.key;
    book.creator = *creator.key;
    book.number = config.opened;
    book.picks = picks;
    [book.bump, book.inbox_bump, book.vault_bump] = bumps;
    book.opened_at = clock.unix_timestamp;
    let maker = Maker::new(Picks(picks), clock.slot);
    (book.mind, book.deep) = (Mind::from(&maker), Deep::from(&maker));
    Ok(Opened { mint: book.mint, creator: book.creator, number: book.number, picks, share_bps: split.share as u16, slot: clock.slot })
}

/// Brings one of our plain addresses up to an empty account's rent.
fn top_up<'info>(payer: &AccountInfo<'info>, to: &AccountInfo<'info>, system: &AccountInfo<'info>) -> Result<()> {
    pump::send(payer, to, system, Rent::get()?.minimum_balance(0).saturating_sub(to.lamports()), None)
}

/// Empties the inbox: the house's part to the pot, the rest to the vault. The inbox has no other exit.
#[inline(never)]
fn take_fees<'info>(book: &Book, config: &Config, inbox: &AccountInfo<'info>, vault: &AccountInfo<'info>, house: &AccountInfo<'info>, system: &AccountInfo<'info>, done: &mut Worked) -> Result<()> {
    let fees = inbox.lamports().saturating_sub(Rent::get()?.minimum_balance(0));
    if fees < INTAKE_MIN {
        return Ok(());
    }
    let seeds: &[&[u8]] = &[b"inbox", book.mint.as_ref(), &[book.inbox_bump]];
    done.house = (fees as u128 * config.part_of(&book.mint) as u128 / 10_000) as u64;
    done.income = fees - done.house;
    pump::send(inbox, house, system, done.house, Some(seeds))?;
    pump::send(inbox, vault, system, done.income, Some(seeds))
}

/// How much a bucket grew since we last looked. When somebody swept it in between, what is in it now came after the
/// sweep, and what came before it is not counted.
fn grown(now: u64, seen: u64) -> u64 { if now >= seen { now - seen } else { now } }

#[inline(never)]
fn do_work<'info>(
    book: &mut Account<'info, Book>,
    config: &Config,
    caller: &AccountInfo<'info>,
    sharing_config: &AccountInfo<'info>,
    ata_program: &AccountInfo<'info>,
    ra: &[AccountInfo<'info>],
    place: Place,
    done: &mut Worked,
) -> Result<()> {
    let s = place.slots();
    let (vault, wsol, tokens) = (&ra[s.user], &ra[s.user_quote], &ra[s.user_base]);
    let mint = book.mint;
    let seeds: &[&[u8]] = &[b"vault", mint.as_ref(), &[book.vault_bump]];
    let rent0 = Rent::get()?.minimum_balance(0);
    // wrapped SOL counts only where it can be spent
    let money = || -> Result<u64> { Ok(vault.lamports().saturating_sub(rent0) + if place == Place::Pool { pump::token_amount(wsol)? } else { 0 }) };

    book.fees_in = book.fees_in.saturating_add(done.income + done.house);
    book.house_paid = book.house_paid.saturating_add(done.house);
    book.waiting = book.waiting.saturating_add(done.income);
    done.place = place.code();

    let now = pump::read_place(ra, place)?;
    if now.complete {
        done.why = why::GRADUATING;
        done.money = money()?;
        done.coins = book.mind.lots.iter().sum();
        return Ok(());
    }

    // the split can only change if pump.fun hands the coin to somebody else; the keeper then works on with what it has
    require_keys_eq!(*sharing_config.key, pump::sharing_address(&mint), KeeperError::BadAccounts);
    let inbox = Pubkey::create_program_address(&[b"inbox", mint.as_ref(), &[book.inbox_bump]], &crate::ID).map_err(|_| KeeperError::BadAccounts)?;
    let split = pump::read_split(sharing_config, &mint, &inbox);
    let share = split.map(|x| if x.active { x.share } else { 0 }).unwrap_or(0) * (10_000 - config.part_of(&mint) as u64) / 10_000;
    let market = pump::market(ra, place, &now, share)?;

    let mut maker = book.mind.maker(&book.deep, book.picks);
    let income = core::mem::take(&mut book.waiting);
    let flow = book.marks.flow(place, &now, &market.fees, maker.seen, income);
    maker.look(&market, flow, money()?.saturating_sub(TIP), done.slot);
    done.price = market.log_price();
    done.volume = flow.volume;

    if place == Place::Pool {
        pump::sync(ra)?; // SOL somebody sent to the wrapped account counts from now, not from the middle of a trade
    }
    let setup = pump::setup_cost(ra, place)?;
    let before = money()?;
    let short = vault.lamports() < rent0 + setup; // the accounts are paid for in plain SOL
    let free = before.saturating_sub(setup + TIP);
    let q = maker.quotes(&market, free);
    (done.mid, done.vol, done.bid, done.offer) = (q.mid, q.vol, q.bid, q.offer);
    match if config.paused { Err(why::PAUSED) } else { Ok(maker.plan(&market, free, done.slot, SLACK_BPS)) } {
        Err(w) => done.why = w,
        Ok(Plan::Hold(h)) => done.why = match h { Hold::Between => why::BETWEEN, Hold::Resting => why::RESTING, Hold::NoMoney => why::NO_MONEY, Hold::NoCoins => why::NO_COINS, Hold::NoGain => why::NO_GAIN },
        Ok(Plan::Buy { .. } | Plan::Sell { .. }) if short => done.why = why::NO_MONEY,
        Ok(plan) => {
            if setup > 0 {
                pump::setup(ra, place, ata_program, seeds)?;
            }
            let (money0, coins0) = (money()?, pump::token_amount(tokens)?);
            match plan {
                Plan::Buy { spend, min_out } => {
                    if place == Place::Pool {
                        pump::wrap(ra, spend.saturating_sub(pump::token_amount(wsol)?), seeds)?;
                    }
                    pump::trade(ra, place, Side::Buy, spend, min_out, seeds)?;
                    done.spent = money0.checked_sub(money()?).ok_or(KeeperError::BadTrade)?;
                    done.bought = pump::token_amount(tokens)?.checked_sub(coins0).ok_or(KeeperError::BadTrade)?;
                    require!(done.spent <= spend && done.bought >= min_out, KeeperError::BadTrade);
                    maker.bought(done.spent, done.bought, done.slot);
                }
                Plan::Sell { take, sell, owed, min_out } => {
                    pump::trade(ra, place, Side::Sell, sell, min_out, seeds)?;
                    done.returned = money()?.checked_sub(money0).ok_or(KeeperError::BadTrade)?;
                    done.sold = coins0.checked_sub(pump::token_amount(tokens)?).ok_or(KeeperError::BadTrade)?;
                    require!(done.sold == sell && done.returned >= min_out, KeeperError::BadTrade);
                    maker.sold(take, sell, owed, done.slot);
                }
                Plan::Hold(_) => {}
            }
            // our own fees are not the market's
            book.marks.set(&pump::read_place(ra, place)?);
            if vault.lamports() >= rent0 + TIP {
                pump::send(vault, caller, &ra[s.system], TIP, Some(seeds))?;
            }
        }
    }

    // everything the maker does not hold for sale is burned: what a sale left over, coins that grew too old, and coins
    // anybody sent here
    done.coins = maker.coins();
    done.burned = pump::token_amount(tokens)?.checked_sub(done.coins).ok_or(KeeperError::BadTrade)?;
    if done.burned > 0 {
        pump::burn(ra, place, done.burned, seeds)?;
    }
    done.cost = maker.cost;
    done.money = money()?;

    (book.mind, book.deep) = (Mind::from(&maker), Deep::from(&maker));
    let b = &mut **book;
    for (total, part) in [(&mut b.volume, done.volume), (&mut b.spent, done.spent), (&mut b.returned, done.returned), (&mut b.bought, done.bought), (&mut b.sold, done.sold), (&mut b.burned, done.burned)] {
        *total = total.saturating_add(part);
    }
    b.buys += (done.spent > 0) as u32;
    b.sales += (done.sold > 0) as u32;
    b.works += 1;
    Ok(())
}

#[account]
#[derive(InitSpace)]
pub struct Config {
    pub admin: Pubkey,
    pub house_mint: Pubkey,
    /// The house's part of every coin's income, out of 10,000.
    pub house_bps: u16,
    /// The least a coin's split must give its keeper, out of 10,000.
    pub min_share_bps: u16,
    pub paused: bool,
    pub bump: u8,
    pub house_bump: u8,
    pub opened: u32,
    pub reserved: [u8; 64],
}
impl Config {
    /// The house takes nothing from its own coin.
    fn part_of(&self, mint: &Pubkey) -> u16 { if *mint == self.house_mint { 0 } else { self.house_bps } }
}

#[account]
#[derive(InitSpace)]
pub struct Book {
    pub mint: Pubkey,
    pub creator: Pubkey,
    pub number: u32,
    pub picks: [u8; 6],
    pub bump: u8,
    pub inbox_bump: u8,
    pub vault_bump: u8,
    pub opened_at: i64,
    pub mind: Mind,
    pub marks: Marks,
    /// Income the maker has not looked at yet.
    pub waiting: u64,
    // totals, for reading only
    pub fees_in: u64,
    pub house_paid: u64,
    pub volume: u64,
    pub spent: u64,
    pub returned: u64,
    pub bought: u64,
    pub sold: u64,
    pub burned: u64,
    pub buys: u32,
    pub sales: u32,
    pub works: u32,
    /// What the depth equation remembers. All zero in a keeper from before 30 December 2026, until its next call.
    pub deep: Deep,
    pub reserved: [u8; 32],
}

/// The engine's `Maker`, stored.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, InitSpace)]
pub struct Mind {
    pub seen: bool,
    pub mid: f64,
    pub var: f64,
    pub clock: f64,
    pub cost: u64,
    pub lots: [u64; LOTS],
    pub epoch: u64,
    pub allow: u64,
    pub proof: u64,
    pub top: f64,
    pub low: f64,
    pub depth: u64,
    pub fill_slot: u64,
    pub look_slot: u64,
}
impl From<&Maker> for Mind {
    fn from(m: &Maker) -> Mind {
        Mind { seen: m.seen, mid: m.mid, var: m.var, clock: m.clock, cost: m.cost, lots: m.lots, epoch: m.epoch, allow: m.allow, proof: m.proof, top: m.top, low: m.low, depth: m.depth, fill_slot: m.fill_slot, look_slot: m.look_slot }
    }
}
impl Mind {
    fn maker(&self, deep: &Deep, picks: [u8; 6]) -> Maker {
        Maker { picks: Picks(picks), seen: self.seen, mid: self.mid, var: self.var, clock: self.clock, cost: self.cost, lots: self.lots, epoch: self.epoch, allow: self.allow, proof: self.proof, top: self.top, low: self.low, depth: self.depth, fill_slot: self.fill_slot, look_slot: self.look_slot, slow: deep.slow, peak: deep.peak, used: deep.used, fed_slot: deep.fed_slot }
    }
}

/// The rest of the engine's `Maker`, stored where the first keepers had empty bytes.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, InitSpace)]
pub struct Deep {
    pub slow: f64,
    pub peak: f64,
    pub used: u64,
    pub fed_slot: u64,
}
impl From<&Maker> for Deep {
    fn from(m: &Maker) -> Deep { Deep { slow: m.slow, peak: m.peak, used: m.used, fed_slot: m.fed_slot } }
}

/// Where pump.fun's fee buckets for this coin stood at the last look.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, InitSpace)]
pub struct Marks {
    pub place: u8,
    pub creator: u64,
    pub protocol: u64,
    pub creator_bps: u16,
}
impl Marks {
    fn set(&mut self, r: &Reading) {
        self.creator = r.creator_fees;
        self.protocol = r.protocol_fees;
    }
    /// What was traded since the last look, from the fees it paid. Where the rate changed, the higher one counts. A coin
    /// that went to a dearer tier and back between two looks still counts for more than it traded (3.2 times from one at
    /// 0.3%, up to 19 for the largest coins). The mid and the age of coins move by it. What the maker may spend, and how
    /// fast it forgets a price, never do.
    fn flow(&mut self, place: Place, now: &Reading, fees: &keeper_engine::Fees, seen: bool, income: u64) -> Flow {
        if self.place != place.code() {
            // a new pool starts with empty buckets
            (self.creator, self.protocol, self.creator_bps) = (0, 0, 0);
        }
        let (creator, protocol) = (grown(now.creator_fees, self.creator), grown(now.protocol_fees, self.protocol));
        let rate = fees.creator.max(self.creator_bps as u64);
        self.place = place.code();
        self.creator_bps = fees.creator as u16;
        self.set(now);
        if !seen {
            return Flow { volume: 0, protocol: 0, creator: 0, income };
        }
        let volume = if rate > 0 { (creator as u128 * 10_000 / rate as u128).min(u64::MAX as u128) as u64 } else { 0 };
        Flow { volume, protocol, creator: (creator as u128 * fees.share as u128 / 10_000) as u64, income }
    }
}

#[derive(Accounts)]
pub struct Init<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(init, payer = admin, space = 8 + Config::INIT_SPACE, seeds = [b"config"], bump)]
    pub config: Account<'info, Config>,
    /// CHECK: the house pot, a plain address of this program
    #[account(mut, seeds = [b"house"], bump)]
    pub house: UncheckedAccount<'info>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ KeeperError::NotAdmin)]
    pub program: Program<'info, crate::program::Keeper>,
    #[account(constraint = program_data.upgrade_authority_address == Some(admin.key()) @ KeeperError::NotAdmin)]
    pub program_data: Account<'info, ProgramData>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Admin<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [b"config"], bump = config.bump, has_one = admin @ KeeperError::NotAdmin)]
    pub config: Account<'info, Config>,
}

#[derive(Accounts)]
pub struct SetAdmin<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [b"config"], bump = config.bump, has_one = admin @ KeeperError::NotAdmin)]
    pub config: Account<'info, Config>,
    pub new_admin: Option<Signer<'info>>,
}

#[derive(Accounts)]
pub struct SetHouseMint<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [b"config"], bump = config.bump, has_one = admin @ KeeperError::NotAdmin)]
    pub config: Account<'info, Config>,
    pub book: Box<Account<'info, Book>>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Open<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,
    #[account(mut, seeds = [b"config"], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(init, payer = creator, space = 8 + Book::INIT_SPACE, seeds = [b"book", mint.key().as_ref()], bump)]
    pub book: Box<Account<'info, Book>>,
    /// CHECK: read by hand
    pub mint: UncheckedAccount<'info>,
    /// CHECK: the coin's bonding curve, checked by hand
    pub curve: UncheckedAccount<'info>,
    /// CHECK: the coin's pool, checked by hand; only read when the curve is complete
    pub pool: UncheckedAccount<'info>,
    /// CHECK: the coin's fee split, checked by hand
    pub sharing_config: UncheckedAccount<'info>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"inbox", mint.key().as_ref()], bump)]
    pub inbox: UncheckedAccount<'info>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"vault", mint.key().as_ref()], bump)]
    pub vault: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

/// A launch: ours first, then what pump.fun's four calls need. Only the program addresses are pinned here; pump.fun
/// checks its own accounts, and `open_book` reads back what it made.
#[event_cpi]
#[derive(Accounts)]
pub struct Launch<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,
    #[account(mut)]
    pub mint: Signer<'info>,
    #[account(mut, seeds = [b"config"], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(init, payer = creator, space = 8 + Book::INIT_SPACE, seeds = [b"book", mint.key().as_ref()], bump)]
    pub book: Box<Account<'info, Book>>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"inbox", mint.key().as_ref()], bump)]
    pub inbox: UncheckedAccount<'info>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"vault", mint.key().as_ref()], bump)]
    pub vault: UncheckedAccount<'info>,
    /// CHECK: checked in open_book
    #[account(mut)]
    pub curve: UncheckedAccount<'info>,
    /// CHECK: checked in open_book
    #[account(mut)]
    pub sharing_config: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub curve_tokens: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub curve_wsol: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub mayhem_state: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub mayhem_tokens: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub pump_vault: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub pump_vault_wsol: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub amm_vault: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub amm_vault_wsol: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub creator_tokens: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub creator_wsol: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub creator_volume: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub buyback: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub mayhem_sol: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    #[account(mut)]
    pub mayhem_program: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub mayhem_params: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub mint_authority: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub pump_global: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub curve_fees: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub pump_events: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub amm_events: UncheckedAccount<'info>,
    /// CHECK: pump.fun checks it
    pub fees_events: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::PUMP)]
    pub pump_program: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::PUMP_AMM)]
    pub amm_program: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::PUMP_FEES)]
    pub fees_program: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::WSOL)]
    pub wsol: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::TOKEN_2022)]
    pub token_2022: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::TOKEN_CLASSIC)]
    pub token_program: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::ATA_PROGRAM)]
    pub ata_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Work<'info> {
    #[account(mut)]
    pub caller: Signer<'info>,
    #[account(seeds = [b"config"], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(mut, seeds = [b"book", book.mint.as_ref()], bump = book.bump)]
    pub book: Box<Account<'info, Book>>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"inbox", book.mint.as_ref()], bump = book.inbox_bump)]
    pub inbox: UncheckedAccount<'info>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"vault", book.mint.as_ref()], bump = book.vault_bump)]
    pub vault: UncheckedAccount<'info>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"house"], bump = config.house_bump)]
    pub house: UncheckedAccount<'info>,
    /// CHECK: the coin's fee split, checked by hand
    pub sharing_config: UncheckedAccount<'info>,
    /// CHECK: pinned
    #[account(address = pump::ATA_PROGRAM)]
    pub ata_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct FeedHouse<'info> {
    #[account(seeds = [b"config"], bump = config.bump, constraint = config.house_mint != Pubkey::default() @ KeeperError::NothingThere)]
    pub config: Account<'info, Config>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"house"], bump = config.house_bump)]
    pub house: UncheckedAccount<'info>,
    /// CHECK: a plain address of this program
    #[account(mut, seeds = [b"inbox", config.house_mint.as_ref()], bump)]
    pub inbox: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event]
pub struct Opened {
    pub mint: Pubkey,
    pub creator: Pubkey,
    pub number: u32,
    pub picks: [u8; 6],
    pub share_bps: u16,
    pub slot: u64,
}

/// One call of `work`. Prices are the natural log of lamports per base unit.
#[event]
#[derive(Default)]
pub struct Worked {
    pub mint: Pubkey,
    pub slot: u64,
    /// 1 the curve, 2 the pool
    pub place: u8,
    /// 0 when it traded, else one of `why`
    pub why: u8,
    pub income: u64,
    pub house: u64,
    pub volume: u64,
    pub price: f64,
    pub mid: f64,
    pub vol: f64,
    pub bid: f64,
    pub offer: f64,
    pub spent: u64,
    pub bought: u64,
    pub sold: u64,
    pub returned: u64,
    pub burned: u64,
    /// after the call
    pub money: u64,
    pub coins: u64,
    pub cost: u64,
}

#[event]
pub struct HouseFed {
    pub mint: Pubkey,
    pub amount: u64,
}

#[error_code]
pub enum KeeperError {
    #[msg("Not the admin")]
    NotAdmin,
    #[msg("That setting is out of range")]
    BadSetting,
    #[msg("The house coin is already set")]
    HouseMintSet,
    #[msg("Each pick is 0, 1 or 2")]
    BadPicks,
    #[msg("Not a pump.fun coin, or its curve needs extending first")]
    NotPumpCoin,
    #[msg("Only coins paired with SOL")]
    NotSolPair,
    #[msg("This coin's creator fees go to traders or holders")]
    FeesGoElsewhere,
    #[msg("This coin's creator fee can still be changed")]
    FeeCanChange,
    #[msg("Not a plain pump.fun mint")]
    BadMint,
    #[msg("The coin's fees do not go to its fee split")]
    BadSplit,
    #[msg("The fee split must be locked first")]
    SplitNotLocked,
    #[msg("Only the wallet that set up the coin's fee split can open its keeper")]
    NotCreator,
    #[msg("The split may only name the keeper and the coin's creator")]
    OthersInSplit,
    #[msg("Start trading again and name the house coin first: nobody could afterwards")]
    NotFinished,
    #[msg("The split gives the keeper too little")]
    ShareTooLow,
    #[msg("Wrong accounts")]
    BadAccounts,
    #[msg("The trade did not land as planned")]
    BadTrade,
    #[msg("Nothing to move")]
    NothingThere,
}
