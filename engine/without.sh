#!/usr/bin/env bash
# Takes the maker's safety rules out one at a time, on a copy, and lets the attack search loose on each. A rule that
# earns its place shows more profit for the attacker as soon as it is gone. Over four weeks (alone and crowd) a few setups
# pay with every rule in place, so compare with `none`.
#   bash engine/without.sh                 every rule, a few minutes each
#   bash engine/without.sh gift depth      only these
#   MODE=crowd bash engine/without.sh none every rule in place, to compare with; MODE=alone for the other kind
#   ROUNDS=3000 bash engine/without.sh     a longer search; TRIES, THREADS, SEED and MODE work as in tests/attack.rs.
#                                          Without MODE each rule gets the kind of attack it is there for
set -euo pipefail
cd "$(dirname "$0")"
WORK=$(mktemp -d); trap 'rm -rf "$WORK"' EXIT
# In the long attacks other people trade half of a wrong price away within an hour. Without them the full rules pay too
FIXED=${MODE:-}; export MODE BACK=${BACK:-16620} ROUNDS=${ROUNDS:-800} TRIES=${TRIES:-2000} CARGO_TARGET_DIR="$WORK/target"

change() {
  MODE=crowd
  case $1 in
    none)  WHAT="every rule is in place" ;;
    fill)  MODE=dip; WHAT="a fill may be larger than half of the fees an attacker loses"
           sed -i 's|(picks.bite() \* 10).min(fees.lost() \* 10 / 2)|picks.bite() * 10|' src/lib.rs ;;
    gift)  WHAT="any income releases savings, not only income matched by real trading fees"
           sed -i 's|flow.income.min(proof) }|flow.income }|; s|(proof - second)|proof.saturating_sub(second)|' src/lib.rs ;;
    saved) MODE=alone; WHAT="it can release four times the fees an attacker loses, not 0.6 of them"
           sed -i 's|fees.lost().min(fees.next) as u128 \* 6 /|fees.lost().min(fees.next) as u128 * 40 /|' src/lib.rs ;;
    small) MODE=away; WHAT="a sale may be as large as a buy"
           sed -i 's|(picks.bite() \* 10).min(fees.lost() \* 10 / 4)|(picks.bite() * 10).min(fees.lost() * 10 / 2)|' src/lib.rs ;;
    lock)  WHAT="savings stay open however high the price was pushed"
           sed -i 's/if p <= self.low + LOCKED {/if true {/; s/if p > self.slow || p > self.low + REACH || /if /' src/lib.rs ;;
    calm)  MODE=dip; WHAT="as much of the savings as is missing may come out at once"
           sed -i 's|.min((most as f64 \* slots / CALM) as u64)||' src/lib.rs ;;
    fade)  WHAT="time alone makes it forget high and low prices"
           sed -i 's|let paid = (.*|let paid = turns * 4.0;|' src/lib.rs ;;
    depth) MODE=dip; WHAT="money lent to the pool counts like the locked part"
           sed -i 's|(market.locked as f64 / pool).min(1.0)|1.0|' src/lib.rs ;;
    paid)  WHAT="the best price it remembers fades with volume alone, whether or not fees paid for it"
           sed -i 's|if held > 0 {$|if false {|' src/lib.rs ;;
    pause) MODE=unseen; WHAT="it sells again after two slots"
           sed -i 's|slot < self.fill_slot.saturating_add(SALE_GAP)|resting|' src/lib.rs ;;
    away)  MODE=away; WHAT="it sells at once after a long time without a look"
           sed -i 's|if slots > AWAY {|if false {|' src/lib.rs ;;
    tier)  MODE=unseen; WHAT="its savings do not ask what a trade costs one market cap tier up"
           sed -i 's|fees.lost().min(fees.next)|fees.lost()|' src/lib.rs ;;
    worth) WHAT="a sale is worth the mid price, not the best price it remembers"
           sed -i 's|exp(self.top)) as u64|exp(self.mid)) as u64|' src/lib.rs ;;
    *)     echo "no rule called $1: fill small gift saved lock calm fade depth paid pause away tier worth"; exit 1 ;;
  esac
}

HERE=$PWD
for rule in ${@:-fill small gift saved lock calm fade depth paid pause away tier worth}; do
  rm -rf "$WORK/engine"; mkdir "$WORK/engine"; cp -r Cargo.toml src tests "$WORK/engine/"
  cd "$WORK/engine"
  printf '[workspace]\n[profile.test]\nopt-level = 3\n' >> Cargo.toml
  change "$rule"; MODE=${FIXED:-$MODE}
  if [ "$rule" != none ] && diff -rq "$HERE/src" src > /dev/null; then echo "$rule: nothing was changed, the engine must have moved on"; exit 1; fi
  echo "without \"$rule\": $WHAT"
  cargo test --test attack -- --nocapture 2>&1 | grep -E "^error| setups, " | sed 's/^/    /' || true
  cd "$HERE"
done
