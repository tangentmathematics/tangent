# How it works

## Where the money goes

1. Somebody trades the coin. pump.fun books a creator fee: 0.3% on the curve, 0.3% to 0.95% in the pool depending on the coin's size, and 0.05% for the largest coins.
2. The coin's fee split names the keeper's inbox and, if the creator wants a part, the creator's wallet. The split is locked, so nobody can change it.
3. Somebody asks pump.fun to pay the split. Anyone may do this, and our crank does it all day.
4. The keeper empties its inbox. The house share, 10%, goes to the house pot. The rest goes to the coin's vault.
5. The vault buys dips. It also pays 0.00001 SOL to whoever made a call that ended in a trade.

The house pot can go to one place only: the keeper of the project's own coin, $tangent.

## The eleven equations

The model is the one Avellaneda and Stoikov published in 2008, with trading volume in place of time. One turn is as much volume as there is money in the pool. Prices are natural logs.

| | What | Equation | In `engine/src/lib.rs` |
|---|---|---|---|
| 1 | Weight of a trade | $\alpha = 1 - e^{-t/\mu}$ | `Maker::look` |
| 2 | Fair price | $f \leftarrow f + \alpha\,(p - f)$ | `Maker::look` |
| 3 | Swing | $s^2 \leftarrow (1-\alpha)\,s^2 + \alpha\,(p-f)^2$ | `Maker::look` |
| 4 | Gap | $h = \min(\max(\gamma s,\ 0.02),\ 0.60)$ | `Maker::quotes` |
| 5 | Shelf | $q = C / (\beta T)$ | `Maker::quotes` |
| 6 | Spare money | $z = \min(\max(\rho R / (kQ) - 1,\ 0),\ 1)$ | `Maker::quotes` |
| 7 | Bid | $b = f - \max(h(1-z),\ 0.02) - \kappa q s^2 (1-z)$ | `Maker::quotes` |
| 8 | Offer | $o = f + h/(1-z)$ | `Maker::quotes` |
| 9 | Largest trade | $k = \min(\beta,\ \ell/2)$ | `bite_bps` |
| 10 | Buy | $x = \min(Q(e^{(b-p)/2}-1),\ kQ,\ \rho R,\ A)$ | `Maker::plan` |
| 11 | Sale | $y = \min(T(e^{(p-o)/2}-1),\ kT,\ C)$ | `Maker::plan` |

- $p$ is the price now and $t$ the volume since the last look, in turns. A day without trades counts as one turn, so that a quiet coin does not stand still.
- $Q$ is the money in the pool and $T$ the coins in it. $R$ is the keeper's money and $C$ the coins it holds.
- $\ell$ is the part of a trade's fees that a robber can never get back.
- $A$ is what the fees that arrived allow it to spend.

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

The program uses 64 bit floating point. `engine/src/math.rs` has its own `exp`, `ln` and `sqrt`, so the chain and the tests get the same bits. The first 23 buys on mainnet used a median of 144,451 compute units. Each was one transaction that read the price, updated the model, decided and bought.

## What keeps it from being robbed

A program that buys by itself invites this: push the price up, let it buy, sell to it. Each rule below makes that cost more than it brings. The last column is the rule's name in `engine/without.sh`, which takes it out and lets the attack search loose.

| Rule | What it stops | Name |
|---|---|---|
| One buy is at most half of the fees an attacker cannot get back | buying before it and selling after it | `fill` |
| It may spend one lamport for each lamport of fees that arrives, and a second only when real trading fees match it | fake volume and gifts that release savings | `gift` |
| Savings it can release at once stay under 0.6 of those fees, counted on the pool | a pump that is paid back from savings | `saved` |
| Savings are locked while the price is over twice the lowest it remembers | the same, on a coin that was pushed far up | `lock` |
| Its memory of high and low prices fades with volume, never with time | holding a price up on a quiet coin and waiting | `fade` |
| It counts a pool as deeper only slowly | money lent to the pool for a moment | `depth` |
| A sale is worth the best price it remembers | crashing the coin to get its shelf cheaply | `worth` |

Without `gift`, `saved`, `lock`, `fade` or `worth`, the search finds an attack that pays. Without `gift` that took a long search: one setup in 800. Without `fill` or `depth` it has found none so far.

An earlier version failed the fifth case. In our own review before the launch, a price held up for three days drained half of a 10 SOL vault. We changed the rule, and that attack is now a test in `tests/review.test.mjs`.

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
