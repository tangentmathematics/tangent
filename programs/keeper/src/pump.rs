//! Everything the keeper knows about other programs: how to read pump.fun's curve, pool, fee schedule and fee split, and
//! how to trade on them. Typed by hand from pump-sdk 4.3.2's IDLs; the tests run it against pump.fun's real programs.
use crate::KeeperError as E;
use anchor_lang::prelude::*;
use anchor_lang::solana_program::{
    instruction::{AccountMeta, Instruction},
    program::{invoke, invoke_signed},
};
use keeper_engine::{Fees, Market};

pub const PUMP: Pubkey = pubkey!("6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P");
pub const PUMP_AMM: Pubkey = pubkey!("pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA");
pub const PUMP_FEES: Pubkey = pubkey!("pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ");
pub const ATA_PROGRAM: Pubkey = pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
pub const TOKEN_CLASSIC: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const TOKEN_2022: Pubkey = pubkey!("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
pub const WSOL: Pubkey = pubkey!("So11111111111111111111111111111111111111112");
/// The fee program's schedules for curves and for pools.
pub const CURVE_FEES: Pubkey = pubkey!("8Wf5TiAheLUqBrKXeYg2JtAFFMWtKdG2BSFgqUcPVwTt");
pub const POOL_FEES: Pubkey = pubkey!("5PHirr8joyTMp9JMm6nW7hNDVyEYdkzDqazxPD7RaTjx");

const CURVE_DISC: [u8; 8] = [23, 183, 248, 55, 96, 216, 172, 96];
const POOL_DISC: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
const SHARING_DISC: [u8; 8] = [216, 74, 9, 0, 56, 140, 93, 75];

const CURVE_BUY: [u8; 8] = [225, 247, 80, 30, 213, 179, 132, 136]; // buy_exact_quote_in_v3(spend, min_out, partial)
const CURVE_SELL: [u8; 8] = [28, 146, 222, 119, 38, 196, 105, 213]; // sell_v3(amount, min_out)
const POOL_BUY: [u8; 8] = [194, 171, 28, 70, 104, 77, 91, 47]; // buy_exact_quote_in_v2(spend, min_out)
const POOL_SELL: [u8; 8] = [93, 246, 130, 60, 231, 233, 64, 178]; // sell_v2(amount, min_out)
const INIT_VOLUME: [u8; 8] = [94, 6, 202, 115, 255, 96, 232, 183]; // init_user_volume_accumulator, the same in both

/// The curve's buy and sell share one list of 17 accounts, and the pool's buy and sell share another.
pub const TRADE_ACCOUNTS: usize = 17;
const X_PROGRAM: usize = 16;
const X_EVENTS: usize = 15;

/// Where each account sits in the list.
pub struct Slots {
    pub market: usize,
    pub user: usize,
    pub base_mint: usize,
    pub quote_mint: usize,
    pub base_tp: usize,
    pub quote_tp: usize,
    pub user_base: usize,
    pub user_quote: usize,
    pub volume: usize,
    pub fee_config: usize,
    pub system: usize,
}
const CURVE_SLOTS: Slots = Slots { market: 5, user: 8, base_mint: 1, quote_mint: 2, base_tp: 3, quote_tp: 4, user_base: 9, user_quote: 10, volume: 11, fee_config: 12, system: 14 };
const POOL_SLOTS: Slots = Slots { market: 0, user: 1, base_mint: 3, quote_mint: 4, base_tp: 9, quote_tp: 10, user_base: 5, user_quote: 6, volume: 12, fee_config: 13, system: 11 };
const P_POOL_BASE: usize = 7;
const P_POOL_QUOTE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Curve,
    Pool,
}
impl Place {
    pub fn code(self) -> u8 { match self { Place::Curve => 1, Place::Pool => 2 } }
    pub fn slots(self) -> &'static Slots { match self { Place::Curve => &CURVE_SLOTS, Place::Pool => &POOL_SLOTS } }
}

/// What the curve or the pool says about itself right now.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub base: u64,
    pub quote: u64,
    /// Creator and protocol fees waiting in the account: they grow with every trade and fall to zero when swept.
    pub creator_fees: u64,
    pub protocol_fees: u64,
    /// The coin's own creator fee; zero means the schedule's.
    pub own_creator_bps: u64,
    /// The curve sold out and the pool is not open yet, or it moved to the pool.
    pub complete: bool,
}

pub fn rd64(d: &[u8], o: usize) -> u64 { u64::from_le_bytes(d[o..o + 8].try_into().unwrap()) }
fn rd_key(d: &[u8], o: usize) -> Pubkey { Pubkey::new_from_array(d[o..o + 32].try_into().unwrap()) }

pub fn ata_address(owner: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[owner.as_ref(), token_program.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}
pub fn curve_address(mint: &Pubkey) -> Pubkey { Pubkey::find_program_address(&[b"bonding-curve", mint.as_ref()], &PUMP).0 }
pub fn sharing_address(mint: &Pubkey) -> Pubkey { Pubkey::find_program_address(&[b"sharing-config", mint.as_ref()], &PUMP_FEES).0 }
pub fn pool_address(mint: &Pubkey) -> Pubkey {
    let (authority, _) = Pubkey::find_program_address(&[b"pool-authority", mint.as_ref()], &PUMP);
    Pubkey::find_program_address(&[b"pool", &0u16.to_le_bytes(), authority.as_ref(), mint.as_ref(), WSOL.as_ref()], &PUMP_AMM).0
}

/// What `open` needs to know about a coin's curve.
pub struct CurveFacts {
    pub creator: Pubkey,
    pub complete: bool,
}

/// A curve the keeper can work for: paired with SOL, its creator fee a real one that nobody can change.
pub fn curve_facts(curve: &AccountInfo, mint: &Pubkey) -> Result<CurveFacts> {
    require_keys_eq!(*curve.key, curve_address(mint), E::NotPumpCoin);
    require_keys_eq!(*curve.owner, PUMP, E::NotPumpCoin);
    let d = curve.try_borrow_data()?;
    // older curves are shorter; pump.fun's extend_account brings them up to date
    require!(d.len() >= 141 && d[..8] == CURVE_DISC, E::NotPumpCoin);
    let quote = rd_key(&d, 83);
    require!(quote == Pubkey::default() || quote == WSOL, E::NotSolPair);
    require!(d[81] == 0 && d[82] == 0 && d[124] == 0, E::FeesGoElsewhere); // mayhem, cashback, holder rewards
    require!(d[123] == 0, E::FeeCanChange);
    Ok(CurveFacts { creator: rd_key(&d, 49), complete: d[48] != 0 })
}

/// The pool's coin creator, for a coin that already graduated.
pub fn pool_creator(pool: &AccountInfo, mint: &Pubkey) -> Result<Pubkey> {
    require_keys_eq!(*pool.key, pool_address(mint), E::BadAccounts);
    require_keys_eq!(*pool.owner, PUMP_AMM, E::BadAccounts);
    let d = pool.try_borrow_data()?;
    require!(d.len() >= 287 && d[..8] == POOL_DISC, E::BadAccounts);
    require!(d[243] == 0 && d[244] == 0 && d[270] == 0, E::FeesGoElsewhere);
    require!(d[269] == 0, E::FeeCanChange);
    Ok(rd_key(&d, 211))
}

/// Token 2022 extensions a coin may carry: the metadata pair pump.fun's own mints use. Anything else (a permanent
/// delegate, a transfer hook, transfer fees, pausing) is refused, so the keeper can always hold, sell and burn the coin.
const ALLOWED_EXTENSIONS: [u16; 2] = [18, 19];

pub fn check_mint(mint: &AccountInfo) -> Result<()> {
    let owner = *mint.owner;
    require!(owner == TOKEN_2022 || owner == TOKEN_CLASSIC, E::BadMint);
    let d = mint.try_borrow_data()?;
    require!(d.len() >= 82 && d[45] == 1, E::BadMint);
    require!(u32::from_le_bytes(d[46..50].try_into().unwrap()) == 0, E::BadMint); // no freeze authority
    if owner == TOKEN_CLASSIC {
        require!(d.len() == 82, E::BadMint);
        return Ok(());
    }
    if d.len() > 82 {
        require!(d.len() >= 166 && d[165] == 1, E::BadMint);
        let mut o = 166;
        while o + 4 <= d.len() {
            let kind = u16::from_le_bytes([d[o], d[o + 1]]);
            if kind == 0 {
                break;
            }
            require!(ALLOWED_EXTENSIONS.contains(&kind), E::BadMint);
            o += 4 + u16::from_le_bytes([d[o + 2], d[o + 3]]) as usize;
        }
    }
    Ok(())
}

/// The coin's creator fee split.
pub struct Split {
    pub admin: Pubkey,
    pub active: bool,
    /// pump.fun's own rule: a version 1 split can never change; a version 2 split is locked once its admin is revoked.
    pub locked: bool,
    /// The keeper's part, out of 10,000.
    pub share: u64,
    /// Somebody else than the keeper and the split's admin is in it.
    pub others: bool,
}

pub fn read_split(ai: &AccountInfo, mint: &Pubkey, who: &Pubkey) -> Result<Split> {
    require_keys_eq!(*ai.key, sharing_address(mint), E::BadSplit);
    require_keys_eq!(*ai.owner, PUMP_FEES, E::BadSplit);
    let d = ai.try_borrow_data()?;
    require!(d.len() >= 80 && d[..8] == SHARING_DISC && rd_key(&d, 11) == *mint, E::BadSplit);
    let n = u32::from_le_bytes(d[76..80].try_into().unwrap()) as usize;
    require!(n <= 64 && d.len() >= 80 + n * 34, E::BadSplit);
    let (admin, mut share, mut others) = (rd_key(&d, 43), 0u64, false);
    for i in 0..n {
        let o = 80 + i * 34;
        let to = rd_key(&d, o);
        if to == *who {
            share += u16::from_le_bytes([d[o + 32], d[o + 33]]) as u64;
        } else if to != admin {
            others = true;
        }
    }
    Ok(Split { others, admin, active: d[10] == 1, locked: d[9] == 1 || (d[9] == 2 && d[75] != 0), share: share.min(10_000) })
}

/// Checks that the accounts are a trade of this coin against SOL, by this vault, on the coin's own curve or pool.
pub fn check_place(ra: &[AccountInfo], vault: &Pubkey, mint: &Pubkey) -> Result<Place> {
    require!(ra.len() == TRADE_ACCOUNTS, E::BadAccounts);
    let program = *ra[X_PROGRAM].key;
    let (place, market, fee_config) = if program == PUMP {
        (Place::Curve, curve_address(mint), CURVE_FEES)
    } else if program == PUMP_AMM {
        (Place::Pool, pool_address(mint), POOL_FEES)
    } else {
        return err!(E::BadAccounts);
    };
    let s = place.slots();
    require_keys_eq!(*ra[s.market].key, market, E::BadAccounts);
    require_keys_eq!(*ra[s.market].owner, program, E::BadAccounts);
    require_keys_eq!(*ra[s.user].key, *vault, E::BadAccounts);
    require_keys_eq!(*ra[s.base_mint].key, *mint, E::BadAccounts);
    require_keys_eq!(*ra[s.quote_mint].key, WSOL, E::BadAccounts);
    require_keys_eq!(*ra[s.base_tp].key, *ra[s.base_mint].owner, E::BadAccounts);
    require_keys_eq!(*ra[s.quote_tp].key, TOKEN_CLASSIC, E::BadAccounts);
    require_keys_eq!(*ra[s.system].key, anchor_lang::system_program::ID, E::BadAccounts);
    require_keys_eq!(*ra[s.fee_config].key, fee_config, E::BadAccounts);
    require_keys_eq!(*ra[s.fee_config].owner, PUMP_FEES, E::BadAccounts);
    require_keys_eq!(*ra[s.user_base].key, ata_address(vault, mint, ra[s.base_tp].key), E::BadAccounts);
    require_keys_eq!(*ra[s.user_quote].key, ata_address(vault, &WSOL, &TOKEN_CLASSIC), E::BadAccounts);
    if place == Place::Pool {
        let d = ra[s.market].try_borrow_data()?;
        require!(d.len() >= 287 && d[..8] == POOL_DISC, E::BadAccounts);
        require!(rd_key(&d, 139) == *ra[P_POOL_BASE].key && rd_key(&d, 171) == *ra[P_POOL_QUOTE].key, E::BadAccounts);
    }
    Ok(place)
}

pub fn read_place(ra: &[AccountInfo], place: Place) -> Result<Reading> {
    let d = ra[place.slots().market].try_borrow_data()?;
    match place {
        Place::Curve => {
            require!(d.len() >= 141 && d[..8] == CURVE_DISC, E::BadAccounts);
            Ok(Reading { base: rd64(&d, 8), quote: rd64(&d, 16), complete: d[48] != 0, own_creator_bps: rd64(&d, 115), creator_fees: rd64(&d, 125), protocol_fees: rd64(&d, 133) })
        }
        Place::Pool => {
            // priced as PumpSwap prices it: its token accounts, plus its signed virtual reserves
            let quote = token_amount(&ra[P_POOL_QUOTE])? as i128 + i128::from_le_bytes(d[245..261].try_into().unwrap());
            require!(quote >= 0 && quote <= u64::MAX as i128, E::BadAccounts);
            Ok(Reading { base: token_amount(&ra[P_POOL_BASE])?, quote: quote as u64, complete: false, own_creator_bps: rd64(&d, 261), protocol_fees: rd64(&d, 271), creator_fees: rd64(&d, 279) })
        }
    }
}

/// The market as the engine sees it, with the fees a trade pays now: pump.fun's schedule by market cap, unless the coin
/// has a creator fee of its own.
pub fn market(ra: &[AccountInfo], place: Place, r: &Reading, share: u64) -> Result<Market> {
    require!(r.base > 0 && r.quote > 0, E::BadAccounts);
    let s = place.slots();
    let supply = { let d = ra[s.base_mint].try_borrow_data()?; require!(d.len() >= 82, E::BadMint); rd64(&d, 36) };
    let cap = r.quote as u128 * supply as u128 / r.base as u128;
    let d = ra[s.fee_config].try_borrow_data()?;
    require!(d.len() >= 69, E::BadAccounts);
    // disc 8, bump 1, admin 32, flat fees 24, then the tiers: threshold u128, lp, protocol, creator u64
    let n = u32::from_le_bytes(d[65..69].try_into().unwrap()) as usize;
    require!(n > 0 && n <= 64 && d.len() >= 69 + n * 40, E::BadAccounts);
    let mut at = 69;
    for i in 0..n {
        let o = 69 + i * 40;
        if cap >= u128::from_le_bytes(d[o..o + 16].try_into().unwrap()) {
            at = o;
        }
    }
    let creator = |o: usize| if r.own_creator_bps > 0 { r.own_creator_bps } else { rd64(&d, o + 32) };
    // what a trade loses one tier up; the last tier has none over it
    let up = if at + 40 < 69 + n * 40 { at + 40 } else { at };
    let next = keeper_engine::lost(rd64(&d, up + 24), creator(up), share);
    let fees = Fees { lp: rd64(&d, at + 16), protocol: rd64(&d, at + 24), creator: creator(at), share, next };
    require!(fees.lp <= 1_000 && fees.protocol <= 1_000 && fees.creator <= 1_000, E::BadAccounts);
    // on the curve nobody can add liquidity; in a pool only what pump.fun locked there counts
    let locked = if place == Place::Pool { keeper_engine::GRADUATED } else { u64::MAX };
    Ok(Market { base: r.base, quote: r.quote, fees, locked })
}

/// A token account's amount; zero when there is no such account yet.
pub fn token_amount(ai: &AccountInfo) -> Result<u64> {
    if missing(ai) {
        return Ok(0);
    }
    require!(*ai.owner == TOKEN_2022 || *ai.owner == TOKEN_CLASSIC, E::BadAccounts);
    let d = ai.try_borrow_data()?;
    require!(d.len() >= 72, E::BadAccounts);
    Ok(rd64(&d, 64))
}
pub fn missing(ai: &AccountInfo) -> bool { ai.data_is_empty() }

/// What the vault's own accounts for this place still cost: its coin account, its wrapped SOL account (pool only) and
/// pump.fun's record of its volume.
pub fn setup_cost(ra: &[AccountInfo], place: Place) -> Result<u64> {
    let (s, rent) = (place.slots(), Rent::get()?);
    let mut cost = 0;
    if missing(&ra[s.user_base]) { cost += rent.minimum_balance(170); }
    if place == Place::Pool && missing(&ra[s.user_quote]) { cost += rent.minimum_balance(165); }
    if missing(&ra[s.volume]) { cost += rent.minimum_balance(137); }
    Ok(cost)
}

/// Makes them, paid by the vault.
#[inline(never)]
pub fn setup<'info>(ra: &[AccountInfo<'info>], place: Place, ata_program: &AccountInfo<'info>, seeds: &[&[u8]]) -> Result<()> {
    let s = place.slots();
    for (account, mint, tp, wanted) in [(s.user_base, s.base_mint, s.base_tp, true), (s.user_quote, s.quote_mint, s.quote_tp, place == Place::Pool)] {
        if !wanted || !missing(&ra[account]) {
            continue;
        }
        let ix = Instruction {
            program_id: ATA_PROGRAM,
            accounts: vec![
                AccountMeta::new(*ra[s.user].key, true),
                AccountMeta::new(*ra[account].key, false),
                AccountMeta::new_readonly(*ra[s.user].key, false),
                AccountMeta::new_readonly(*ra[mint].key, false),
                AccountMeta::new_readonly(*ra[s.system].key, false),
                AccountMeta::new_readonly(*ra[tp].key, false),
            ],
            data: vec![1], // create idempotent
        };
        invoke_signed(&ix, &[ra[s.user].clone(), ra[account].clone(), ra[mint].clone(), ra[s.system].clone(), ra[tp].clone(), ata_program.clone()], &[seeds])?;
    }
    if missing(&ra[s.volume]) {
        let ix = Instruction {
            program_id: *ra[X_PROGRAM].key,
            accounts: vec![
                AccountMeta::new(*ra[s.user].key, true),
                AccountMeta::new_readonly(*ra[s.user].key, false),
                AccountMeta::new(*ra[s.volume].key, false),
                AccountMeta::new_readonly(*ra[s.system].key, false),
                AccountMeta::new_readonly(*ra[X_EVENTS].key, false),
                AccountMeta::new_readonly(*ra[X_PROGRAM].key, false),
            ],
            data: INIT_VOLUME.to_vec(),
        };
        invoke_signed(&ix, &[ra[s.user].clone(), ra[s.volume].clone(), ra[s.system].clone(), ra[X_EVENTS].clone(), ra[X_PROGRAM].clone()], &[seeds])?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side { Buy, Sell }

/// The trade, signed by the vault: `amount` lamports to spend or coins to sell, for at least `min_out`.
#[inline(never)]
pub fn trade<'info>(ra: &[AccountInfo<'info>], place: Place, side: Side, amount: u64, min_out: u64, seeds: &[&[u8]]) -> Result<()> {
    let (program_id, disc) = match (place, side) {
        (Place::Curve, Side::Buy) => (PUMP, CURVE_BUY),
        (Place::Curve, Side::Sell) => (PUMP, CURVE_SELL),
        (Place::Pool, Side::Buy) => (PUMP_AMM, POOL_BUY),
        (Place::Pool, Side::Sell) => (PUMP_AMM, POOL_SELL),
    };
    require_keys_eq!(*ra[X_PROGRAM].key, program_id, E::BadAccounts);
    let mut data = Vec::with_capacity(25);
    data.extend_from_slice(&disc);
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    if (place, side) == (Place::Curve, Side::Buy) {
        data.push(0); // partial_fill: false
    }
    let user = place.slots().user;
    // only the vault signs, whatever else the transaction's signers are
    let accounts = ra.iter().enumerate().map(|(i, ai)| AccountMeta { pubkey: *ai.key, is_signer: i == user, is_writable: ai.is_writable }).collect();
    invoke_signed(&Instruction { program_id, accounts, data }, ra, &[seeds])?;
    Ok(())
}

/// Turns `lamports` of the vault's SOL into wrapped SOL in its own account.
#[inline(never)]
pub fn wrap<'info>(ra: &[AccountInfo<'info>], lamports: u64, seeds: &[&[u8]]) -> Result<()> {
    let s = Place::Pool.slots();
    send(&ra[s.user], &ra[s.user_quote], &ra[s.system], lamports, Some(seeds))?;
    sync(ra)
}

/// Makes the vault's wrapped SOL account count all the SOL it holds.
#[inline(never)]
pub fn sync(ra: &[AccountInfo]) -> Result<()> {
    let s = Place::Pool.slots();
    if ra[s.user_quote].data_is_empty() {
        return Ok(());
    }
    invoke(
        &Instruction { program_id: TOKEN_CLASSIC, accounts: vec![AccountMeta::new(*ra[s.user_quote].key, false)], data: vec![17] }, // sync native
        &[ra[s.user_quote].clone(), ra[s.quote_tp].clone()],
    )?;
    Ok(())
}

/// Burns `amount` of the vault's coins.
#[inline(never)]
pub fn burn<'info>(ra: &[AccountInfo<'info>], place: Place, amount: u64, seeds: &[&[u8]]) -> Result<()> {
    let s = place.slots();
    let mut data = Vec::with_capacity(9);
    data.push(8u8);
    data.extend_from_slice(&amount.to_le_bytes());
    let ix = Instruction {
        program_id: *ra[s.base_tp].key,
        accounts: vec![AccountMeta::new(*ra[s.user_base].key, false), AccountMeta::new(*ra[s.base_mint].key, false), AccountMeta::new_readonly(*ra[s.user].key, true)],
        data,
    };
    invoke_signed(&ix, &[ra[s.user_base].clone(), ra[s.base_mint].clone(), ra[s.user].clone(), ra[s.base_tp].clone()], &[seeds])?;
    Ok(())
}

/// A system transfer: from a signer, or from one of our own addresses with its seeds.
#[inline(never)]
pub fn send<'info>(from: &AccountInfo<'info>, to: &AccountInfo<'info>, system: &AccountInfo<'info>, lamports: u64, seeds: Option<&[&[u8]]>) -> Result<()> {
    if lamports == 0 {
        return Ok(());
    }
    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes());
    data.extend_from_slice(&lamports.to_le_bytes());
    let ix = Instruction { program_id: anchor_lang::system_program::ID, accounts: vec![AccountMeta::new(*from.key, true), AccountMeta::new(*to.key, false)], data };
    let infos = [from.clone(), to.clone(), system.clone()];
    match seeds {
        Some(s) => invoke_signed(&ix, &infos, &[s])?,
        None => invoke(&ix, &infos)?,
    }
    Ok(())
}

// ---------------------------------------------------------------- a launch

const CREATE_V2: [u8; 8] = [214, 144, 76, 236, 95, 139, 49, 180];
const CREATE_SPLIT: [u8; 8] = [195, 78, 86, 76, 111, 52, 251, 213]; // create_fee_sharing_config
const LOCK_SPLIT: [u8; 8] = [111, 251, 49, 6, 78, 78, 106, 18]; // update_fee_shares_v2

/// Account flags for `call`: read only, writable, writable and signing.
const R: u8 = 0;
const W: u8 = 1;
const WS: u8 = 3;

#[inline(never)]
fn call<'info>(program_id: Pubkey, data: Vec<u8>, list: &[(&AccountInfo<'info>, u8)]) -> Result<()> {
    let accounts = list.iter().map(|(a, f)| AccountMeta { pubkey: *a.key, is_signer: f & 2 != 0, is_writable: f & 1 != 0 }).collect();
    let infos: Vec<AccountInfo<'info>> = list.iter().map(|(a, _)| (*a).clone()).collect();
    invoke(&Instruction { program_id, accounts, data }, &infos)?;
    Ok(())
}

/// pump.fun's create_v2: paired with SOL, no mayhem, no cashback, no holder rewards, the schedule's creator fee.
#[inline(never)]
pub fn create_coin<'info>(a: &crate::Launch<'info>, name: &str, symbol: &str, uri: &str) -> Result<()> {
    let mut data = Vec::with_capacity(8 + 12 + name.len() + symbol.len() + uri.len() + 32 + 11);
    data.extend_from_slice(&CREATE_V2);
    for s in [name, symbol, uri] {
        data.extend_from_slice(&(s.len() as u32).to_le_bytes());
        data.extend_from_slice(s.as_bytes());
    }
    data.extend_from_slice(a.creator.key.as_ref());
    data.extend_from_slice(&[0; 11]); // mayhem no, cashback no, own creator fee none (u64), holder rewards no
    call(PUMP, data, &[
        (&a.mint, WS), (&a.mint_authority, R), (&a.curve, W), (&a.curve_tokens, W), (&a.pump_global, R), (&a.creator, WS), (&a.system_program, R), (&a.token_2022, R), (&a.ata_program, R),
        (&a.mayhem_program, W), (&a.mayhem_params, R), (&a.mayhem_sol, W), (&a.mayhem_state, W), (&a.mayhem_tokens, W), (&a.pump_events, R), (&a.pump_program, R),
    ])
}

/// Makes the coin's creator fee split, gives the keeper its part and the creator the rest, and locks it for good.
#[inline(never)]
pub fn split_and_lock<'info>(a: &crate::Launch<'info>, keeper_bps: u16) -> Result<()> {
    call(PUMP_FEES, CREATE_SPLIT.to_vec(), &[
        (&a.fees_events, R), (&a.fees_program, R), (&a.creator, WS), (&a.pump_global, R), (&a.mint, R), (&a.sharing_config, W), (&a.system_program, R), (&a.curve, W), (&a.pump_program, R), (&a.pump_events, R),
        (&a.fees_program, R), // no pool yet: the program's own address stands for none
        (&a.amm_program, R), (&a.amm_events, R),
    ])?;
    let rows = [(a.inbox.key(), keeper_bps), (a.creator.key(), 10_000 - keeper_bps)];
    let rows = &rows[..if keeper_bps == 10_000 { 1 } else { 2 }];
    let mut data = Vec::with_capacity(80);
    data.extend_from_slice(&LOCK_SPLIT);
    data.extend_from_slice(&(rows.len() as u32).to_le_bytes());
    for (who, bps) in rows {
        data.extend_from_slice(who.as_ref());
        data.extend_from_slice(&bps.to_le_bytes());
    }
    call(PUMP_FEES, data, &[
        (&a.fees_events, R), (&a.fees_program, R), (&a.creator, WS), (&a.pump_global, R), (&a.mint, R), (&a.sharing_config, W), (&a.curve, R), (&a.pump_vault, W), (&a.pump_vault_wsol, W), (&a.system_program, R),
        (&a.pump_program, R), (&a.pump_events, R), (&a.amm_program, R), (&a.amm_events, R), (&a.wsol, R), (&a.token_program, R), (&a.ata_program, R), (&a.amm_vault, W), (&a.amm_vault_wsol, W),
        (&a.creator, W), // who is in the split until now
    ])
}

/// The creator's own first buy on the new curve.
#[inline(never)]
pub fn first_buy<'info>(a: &crate::Launch<'info>, spend: u64, min_out: u64) -> Result<()> {
    call(ATA_PROGRAM, vec![1], &[(&a.creator, WS), (&a.creator_tokens, W), (&a.creator, R), (&a.mint, R), (&a.system_program, R), (&a.token_2022, R)])?;
    let mut data = Vec::with_capacity(25);
    data.extend_from_slice(&CURVE_BUY);
    data.extend_from_slice(&spend.to_le_bytes());
    data.extend_from_slice(&min_out.to_le_bytes());
    data.push(0);
    call(PUMP, data, &[
        (&a.pump_global, R), (&a.mint, R), (&a.wsol, R), (&a.token_2022, R), (&a.token_program, R), (&a.curve, W), (&a.curve_tokens, W), (&a.curve_wsol, W), (&a.creator, WS), (&a.creator_tokens, W),
        (&a.creator_wsol, W), (&a.creator_volume, W), (&a.curve_fees, R), (&a.buyback, W), (&a.system_program, R), (&a.pump_events, R), (&a.pump_program, R),
    ])
}
