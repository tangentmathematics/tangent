# Known limits

## The market

- It cannot hold up a falling price. It spends what the fees bring in and nothing else.
- Savings of a quiet coin stay put. Without trades there are no fees, so there is nothing to release them.
- It does badly on a coin that only goes up. It waits for dips, and there are none.

## Trust

- Nobody outside the project has audited the program. The attack search is a search and proves nothing.
- We hold the upgrade authority. Until we give it up, an update could change every rule here.
- The admin can pause trading for all keepers at once. The money stays in the vaults.
- It has been on mainnet since 27 December 2026. That is not a long record.

## pump.fun

- pump.fun can change its programs. A keeper checks the accounts of a trade against the list pump.fun uses now. If that list changes, every keeper stops until we update the program. Once we have given up the upgrade authority, nobody can.
- A creator can block the payout of the split. pump.fun pays everyone in a split or nobody, and refuses a wallet that turned into a program or that holds less than an account's minimum. A creator who does that stops their own part too. The money waits at pump.fun until the wallet is in order again. A split that gives the keeper 100% does not have this problem.
- Only coins paired with SOL work, without cashback, holder rewards or mayhem mode.
- Volume is read from the fees pump.fun booked. When a coin changes fee tier and comes back between two calls, the volume counts for more than it was. The fair price can then move too fast. What the keeper may spend does not depend on that number.

## Running it

- A keeper acts only when somebody calls it. We run a crank. If ours stops, anyone can run the one in `crank`.
- A call that only looks, or that moves fees, costs its caller the network fee and pays nothing back.
