# tangent

A market maker for a pump.fun coin. It runs inside a Solana program, and the coin's own creator fees pay for everything it buys.

When the price falls below its bid, it buys. When the price rises above its offer, it sells just enough coins to get back what they cost and burns the rest. The program has no instruction that withdraws money from a coin's vault.

- **Program on mainnet:** `2rELCnaKTb6HirYFNCqjaeC7ryJPUzYnLrTfCnZR58NW`
- **First coin:** $tangent, `nAmfrfH1dedvjddZZrB97R9xKkarArHFJVaK2uWpump`
- **Site:** [tangent.trading](https://tangent.trading)
- **X:** [@tangentmath](https://x.com/tangentmath)

**Before you put money near it:** nobody outside the project has audited this code. We can still upgrade the program, so we could change its rules. It can't stop a price from falling. The full list is in [known limits](docs/known-limits.md).

## Check it yourself

You need Rust, Node 24 and the Solana CLI, on Linux or on Windows through WSL. We haven't tried macOS.

### The program on mainnet is this code

```bash
bash build.sh verify
```

This builds the program, downloads the one that runs on mainnet and compares them byte for byte. The build we deployed on 30 December 2026 is 435,272 bytes with sha256 `7a1b0bd2d9fa80adf9dba73bc0cb55f330ad0c61d04ed7b32a984132b0f1e205`.

### Try to rob it

```bash
cargo test -p keeper-engine --test attack -- --nocapture
bash engine/without.sh
```

The first command searches for attacks that take half a minute at most. The attacker has unlimited money. In 15,000 setups the search found none that pays.

It can also give the attacker four weeks:

```bash
MODE=alone BACK=16620 cargo test -p keeper-engine --test attack nobody_profits -- --nocapture
MODE=alone cargo test -p keeper-engine --test attack nobody_profits -- --nocapture
```

In the first of these, other people trade half of a wrong price away within an hour. In 5,000 such setups, with and without a crowd, 9 paid, at best 3% of the vault. In the second nobody ever corrects the price. There the search gets a part of the vault out, in the worst case about half. That is a coin nobody watches any more.

The script `engine/without.sh` takes the thirteen safety rules out one at a time and searches again. Without `saved`, `depth` or `pause` it finds attacks that pay. For the other ten, 300 to 1,200 setups showed no clear difference from the full rules. On the version before this one, taking out `lock`, `fade` or `worth` was enough as well. We left all thirteen in, because a search can miss an attack.

This is the third version of the program. On 27 December 2026 a longer search of ours found attacks on the first one, and the worst took 6 SOL out of a pool of 40. They needed a coin that had left pump.fun's curve, or a time in which nobody called the keeper. The only keeper on mainnet was $tangent's, still on the curve and called all day. We changed the rules and updated the program on 28 December 2026. The attacks we found on graduated coins are now a test, `known_attacks_stay_closed`.

The second version was too careful. While $tangent spent 12.5 hours at 60% to 80% under its top, its keeper bought for 1.9 SOL with about 5 SOL in the vault. Since 30 December 2026 the depth of the fall decides how much of its money it should have spent. We had written down eight conditions for that change, and it failed three of them: it was cheaper than the version before on 182 of 286 coins, not on 191, and the two searches over four weeks found something. We put it on mainnet knowing that.

One more case pays: a coin that rises many times over while nobody calls its keeper. [Known limits](docs/known-limits.md) has the numbers.

If you find an attack we missed, please send it to [@tangentmath](https://x.com/tangentmath) in a direct message before you publish it. There is real money in the vaults.

### Run it against pump.fun's real programs

```bash
bash build.sh
npm ci
npm run fixtures
npm test
```

`npm run fixtures` copies pump.fun's programs and accounts from mainnet, about 25 MB. The 38 tests then run the built program next to them on a chain inside your computer. Four of them check that a keeper from the version before carries on under this one. They need that version's file in `KEEPER_OLD`, which commit `35d1a58` builds, and are skipped without it.

### Compare it with simpler rules

```bash
npm run candles
cargo run --release --example replay
```

Five rules get the same creator fees at the same moments on 24 real coins. The candles are from 24 to 27 December 2026. This is what each rule paid, next to the coin's average price:

| Rule | Paid, median coin | Buys that could be robbed |
|---|---|---|
| tangent, middle settings | 8.8% under | 0 of 2,860 |
| Buys every 10% drop | 3.3% under | 98 of 1,013 |
| Spends fees at once | 0.8% over | 39 of 14,884 |
| Spends fees at every 1 SOL | 0.9% over | 191 of 585 |
| Spends fees every hour | 1.0% over | 99 of 620 |

Read it with care. These coins were being traded a lot that day, so they are not a random sample. The replay's own trades don't change the candles that follow. On the coin that rose to almost seven times its price, tangent paid 21% over the average. Over all coins together it had used about 40% of its fees by the end, and the rest was still in the vault.

### Watch it live

```bash
npm run crank
```

A keeper only acts when somebody calls it, and anyone may. This script reads mainnet and says where each keeper bids and what it would do now. Give it a wallet with `CRANK_KEY` and it makes the calls. That keeps keepers going and doesn't earn you anything.

## What is where

| Folder | What it holds |
|---|---|
| `engine/src` | every trading rule, in plain Rust with no chain in it, including `exp`, `ln` and `sqrt` in 80 lines |
| `engine/tests` | the rules' own tests and the attack search |
| `engine/examples` | the replay on real coins |
| `programs/keeper` | the Solana program: accounts, signers, and the calls to pump.fun |
| `sdk` | a JavaScript client written by hand, without an IDL |
| `crank` | the script that calls keepers |
| `tests` | the program's tests against pump.fun's real programs |
| `docs` | [how it works](docs/how-it-works.md) and [known limits](docs/known-limits.md) |

In the code a market maker is called a keeper. Each coin has one.

## Fees

A creator chooses how much of the coin's creator fee goes to its keeper, at least 25%. That choice is locked for good. 10% of what reaches a keeper goes to a pot we call the house. The house can only pay into the keeper of $tangent. The program lets us lower that 10% and never raise it.

## Where the ideas come from

- M. Avellaneda and S. Stoikov, *High frequency trading in a limit order book*, 2008. The fair price, the gap and the lower bid for a full shelf.
- T. Ho and H. Stoll, *Optimal dealer pricing under transactions and return uncertainty*, 1981. The dealer's problem behind it.
- P. K. Clark, *A subordinated stochastic process model with finite variance for speculative prices*, 1973. Time counted in trading volume.

What we added is the part that lets it run in public: how it reads volume from pump.fun's fees, how large one trade may be, and how fast it may spend.

## License

[MIT](LICENSE)
