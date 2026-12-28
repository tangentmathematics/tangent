#!/usr/bin/env bash
# Builds the program. Nothing here deploys, signs or spends anything.
#   bash build.sh           target/deploy/keeper.so, and its sha256
#   bash build.sh verify    builds it, downloads the program that runs on mainnet, and compares the two
# Needs the Solana CLI (Agave 4.2.2 was used, with platform tools v1.54, which the first build downloads).
set -euo pipefail
cd "$(dirname "$0")"
SO=target/deploy/keeper.so
LOG=$(mktemp); trap 'rm -f "$LOG"' EXIT
cargo-build-sbf --tools-version v1.54 --arch v3 --sbf-out-dir target/deploy --manifest-path programs/keeper/Cargo.toml 2>&1 | tee "$LOG"
# a stack frame over 4,096 bytes is only a warning here and a crash on chain
if grep -q "overflows the maximum allowed frame space\|Stack offset of" "$LOG"; then echo "STOP: a stack frame is over 4,096 bytes"; exit 1; fi
echo "$SO: $(stat -c %s "$SO" 2>/dev/null || stat -f %z "$SO") bytes, sha256 $(sha256sum "$SO" 2>/dev/null | cut -c1-64 || shasum -a 256 "$SO" | cut -c1-64)"
if [ "${1:-}" = verify ]; then
  ID=$(sed -n 's/^declare_id!("\(.*\)");/\1/p' programs/keeper/src/lib.rs)
  solana program dump "$ID" target/mainnet.so --url "${RPC_URL:-https://api.mainnet-beta.solana.com}" > /dev/null
  # the account on chain has room to grow: what follows the program must be zeros
  SIZE=$(wc -c < "$SO")
  if cmp -s <(head -c "$SIZE" target/mainnet.so) "$SO" && [ "$(tail -c +$((SIZE + 1)) target/mainnet.so | tr -d '\0' | wc -c)" -eq 0 ]; then
    echo "the program on mainnet ($ID) is this code, byte for byte"
  else
    echo "the program on mainnet ($ID) is NOT this build"; exit 1
  fi
fi
