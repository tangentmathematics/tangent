# How it works

## Where the money goes

1. Somebody trades the coin. pump.fun books a creator fee: 0.3% on the curve, 0.3% to 0.95% in the pool depending on the coin's size, and 0.05% for the largest coins.
2. The coin's fee split names the keeper's inbox and, if the creator wants a part, the creator's wallet. The split is locked, so nobody can change it.
3. Somebody asks pump.fun to pay the split. Anyone may do this, and our crank does it all day.
4. The keeper empties its inbox. The house share, 10%, goes to the house pot. The rest goes to the coin's vault.
5. The vault buys dips. It also pays 0.00001 SOL to whoever made a call that ended in a trade.

The house pot can go to one place only: the keeper of the project's own coin, $tangent.

## The fourteen equations

The model is the one Avellaneda and Stoikov published in 2008, with trading volume in place of time. One turn is as much volume as there is money in the pool. Prices are natural logs.

| | What | Equation | In `engine/src/lib.rs` |
|---|---|---|---|
| 1 | Weight of a trade | $\alpha = 1 - e^{-t/\mu}$ | `Maker::look` |
| 2 | Fair price | $f \leftarrow f + \alpha(p - f)$ | `Maker::look` |
| 3 | Swing | $s^2 \leftarrow (1-\alpha)s^2 + \alpha(p-f)^2$ | `Maker::look` |
| 4 | Gap | $h = \min(\max(\gamma s,\ 0.02),\ 0.60)$ | `Maker::quotes` |
| 5 | Shelf | $q = C / (\beta T)$ | `Maker::quotes` |
| 6 | Spare money | $z = \min(\max(\rho R / (kQ) - 1,\ 0),\ 1)$ | `Maker::quotes` |
| 7 | Highest bid | $b_0 = f - \max(h(1-z),\ 0.02) - \kappa q s^2 (1-z)$ | `Maker::quotes` |
| 8 | Offer | $o = f + h/(1-z)$ | `Maker::quotes` |
| 9 | Largest buy | $k = \min(\beta,\ \ell/2)$ | `bite_bps` |
| 10 | Buy | $x = \min(Q(e^{(b-p)/2}-1),\ kQ,\ \rho R,\ A)$ | `Maker::plan` |
| 11 | Sale | $y = \min(T(e^{(p-o)/2}-1),\ \min(\beta,\ \ell/4)\,T,\ C)$ | `Maker::plan` |
| 12 | Depth | $w = 0.5 + 0.4\,(1 - e^{-(d/0.6)^2})$ | `Maker::feed` |
| 13 | Wait | $m = \max(1.5\,h(1-g) + (f-v)/2,\ 0.02) + \kappa q s^2 (1-g)$ | `Maker::quotes` |
| 14 | Bid | $b = \max(b_0 - 0.3,\ \min(b_0,\ f - m))$ | `Maker::quotes` |

- $p$ is the price now and $t$ the volume since the last look, in turns. A day without trades counts as one turn, so that a quiet coin does not stand still.
- $Q$ is the money in the pool and $T$ the coins in it. For the size of a trade, only the part that pump.fun locked in the pool for good counts. $R$ is the keeper's money and $C$ the coins it holds.
- $\ell$ is the part of a trade's fees that a robber can never get back.
- $A$ is what it may spend now, its allowance. New fees and equation 12 fill it.
- $v$ is the slow price, an average over about 8 turns. $d$ is how far the price is under the best slow price it remembers, as a natural log.
- $w$ is the part of all its money since that best price that should have been spent. What is missing comes out of new fees at once, and out of the savings a part at a time: 63% of it within an hour.
- $g$ is $z$ times how full the allowance is.

Below the bid it buys. Above the offer it takes its oldest coins, sells just enough of them to get back what they cost, and burns the rest. With more money than it can use it bids closer to the fair price and stops selling. Coins that found no buyer for a long time are burned.

A creator picks one of three options for each of six settings, which makes 729 keepers. Number 365 is the middle of everything.

| Setting | Letter | In the code | Options |
|---|---|---|---|
| Memory | $\mu$ | `WINDOW` | 1, 2 or 4 turns |
| Gap | $\gamma$ | `SPREAD` | 0.75, 1 or 1.5 swings |
| Caution | $\kappa$ | `LEAN` | 0.5, 1 or 2 |
| Bite | $\beta$ | `BITE_BPS` | 0.1%, 0.2% or 0.3% of the pool |
| Purse | $\rho$ | `PURSE_BPS` | 5%, 10% or 20% of its money |
| Patience | $\tau$ | `PATIENCE` | 8, 16 or 32 turns |

The program uses 64 bit floating point. `engine/src/math.rs` has its own `exp`, `ln` and `sqrt`, so the chain and the tests get the same bits. We read 120 of the 135 buys our market maker had made on mainnet by 28 December 2026, 02:18 UTC. They used a median of 144,526 compute units. Each was one transaction that read the price, updated the model, decided and bought.

## What keeps it from being robbed

A program that buys by itself invites this: push the price up, let it buy, sell to it. Each rule below is there to make that cost more than it brings. The last column is the rule's name in `engine/without.sh`, which takes it out and lets the attack search loose.

| Rule | What it stops | Name |
|---|---|---|
| One buy is at most half of the fees an attacker cannot get back | buying before it and selling after it | `fill` |
| One sale is at most a quarter of them | the same, after a rise that nobody showed it | `small` |
| A lamport of fees lets it spend that lamport. A second one counts only when real trading fees match it | fake volume and gifts that release savings | `gift` |
| What it can spend at once stays under 0.6 of those fees, counted on the pool | a pump that is paid back from savings | `saved` |
| Savings are locked while the price is over the slow price, or over 1.49 times the lowest it remembers | the same, on a coin that was pushed far up | `lock` |
| At most one full allowance comes out of the savings per 500 slots, about two minutes | many buys inside one leader's turn | `calm` |
| Its memory of high and low prices fades with volume, never with time | holding a price up on a quiet coin and waiting | `fade` |
| It counts only the liquidity pump.fun locked in the pool for good | money lent to the pool, which can leave and return within one transaction | `depth` |
| A sale is worth the best price it remembers | crashing the coin to get its shelf cheaply | `worth` |
| The best price fades only as far as fees it had no use for pay for it | trading with yourself until it forgets the best price | `paid` |
| 140 slots, about 30 seconds, pass between a trade and the next sale | crashing the coin once and taking many sales | `pause` |
| After 225 slots without a call, about 49 seconds, a sale waits those 140 slots too | a crash and a sale in one transaction, after a rise that nobody showed it | `away` |
| Its savings also stay under 0.6 of what trades cost one market cap tier up, if that is less | filling savings where fees are high, and robbing it where they are low | `tier` |

The program counts the two waits in slots. On 29 December 2026 a slot took 0.217 seconds. Before that date this page gave both times for slots of 0.4 seconds.

Without `saved`, `depth` or `pause`, the search finds attacks that pay. For the other ten, 300 to 1,200 setups showed no clear difference from the full rules: over four weeks the full rules lose in about 2 of 1,000 setups too, even when other people correct the price. On the version before 30 December 2026, taking out `lock`, `fade` or `worth` was enough as well.

An earlier version failed the `fade` case. In our own review before the launch, a price held up for three days drained half of a 10 SOL vault. We changed the rule, and that attack is now a test in `tests/review.test.mjs`.

`small`, `paid`, `pause`, `away`, `tier` and the present form of `depth` came with the update of 28 December 2026. Until then a pool counted as deeper a little more with every slot. An attacker could lend it money, wait, and buy the shelf cheaply. We had each version of the fix attacked again, and the first two had holes as well.

## The program

| Instruction | Who | What |
|---|---|---|
| `init` | upgrade authority, once | house share, least keeper share |
| `launch` | a creator | makes the coin, sets and locks the split, opens the keeper, makes the first buy |
| `open` | a coin's creator | opens a keeper for a coin whose split is already locked |
| `work` | anyone | takes the fees in, then buys, sells and burns, or waits |
| `feed_house` | anyone | moves the house pot to the house coin's keeper |
| `set_house_mint` | admin, once | names the house coin |
| `set_paused` | admin | stops and starts trading for every keeper |
| `lower_house_share` | admin | only down |
| `set_admin` | admin | hands the role over, or gives it up for good |

`work` checks every account it is given, so a caller cannot swap one for another. The caller picks the moment and nothing else.
