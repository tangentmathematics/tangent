# tangent

A market maker for a pump.fun coin. It runs inside a Solana program, and the coin's own creator fees pay for everything it buys.

When the price falls below its bid, it buys. When the price rises above its offer, it sells just enough coins to get back what they cost and burns the rest. The program has no instruction that withdraws money from a coin's vault.

| | |
|---|---|
| Program on mainnet | `2rELCnaKTb6HirYFNCqjaeC7ryJPUzYnLrTfCnZR58NW` |
| First coin | $tangent, `nAmfrfH1dedvjddZZrB97R9xKkarArHFJVaK2uWpump` |
| Site | [tangent.trading](https://tangent.trading) |
| X | [@tangentmath](https://x.com/tangentmath) |

**Before you put money near it:** nobody outside the project has audited this code. We can still upgrade the program, so we could change its rules. It can't stop a price from falling. The full list is in [known limits](docs/known-limits.md).

## Check it yourself

You need Rust, Node 24 and the Solana CLI, on Linux or on Windows through WSL. We haven't tried macOS.

### The program on mainnet is this code

```bash
bash build.sh verify
```

This builds the program, downloads the one that runs on mainnet and compares them byte for byte. The build we deployed is 425,640 bytes with sha256 `f1069c6924665e5cd11fedfdc8edbad7648e2dcc9e2e511b6eb18fe836a43f95`.

### Try to rob it

```bash
cargo test -p keeper-engine --test attack -- --nocapture
bash engine/without.sh
```

The first command searches for attacks. The attacker has unlimited money and either four weeks or one leader's four slots. In 10,500 setups the best attack made 0.000007 SOL, before network fees.

The second takes the safety rules out one at a time and searches again. Without five of the seven it finds an attack that pays. For the other two it has found none, so they may be more than the program needs.

If you find an attack we missed, please send it to [@tangentmath](https://x.com/tangentmath) in a direct message before you publish it. There is real money in the vaults.

### Run it against pump.fun's real programs

```bash
bash build.sh
npm ci
npm run fixtures
npm test
```

`npm run fixtures` copies pump.fun's programs and accounts from mainnet, about 25 MB. The 33 tests then run the built program next to them on a chain inside your computer.

### Compare it with simpler rules

```bash
npm run candles
cargo run --release --example replay
```

Five rules get the same creator fees at the same moments on 24 real coins. The candles are from 24 to 27 December 2026. This is what each rule paid, next to the coin's average price:

| Rule | Paid, median coin | Buys that could be robbed |
|---|---|---|
| tangent, middle settings | 7.6% under | 0 of 9,211 |
| Buys every 10% drop | 3.3% under | 98 of 1,013 |
| Spends fees at once | 0.8% over | 39 of 14,884 |
| Spends fees at every 1 SOL | 0.9% over | 191 of 585 |
| Spends fees every hour | 1.0% over | 99 of 620 |

Read it with care. These coins were being traded a lot that day, so they are not a random sample. The replay's own trades don't change the candles that follow. On the coin that rose to almost seven times its price, tangent paid 17% over the average. By the end it had used about half of its fees, and the rest was still in the vault.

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
