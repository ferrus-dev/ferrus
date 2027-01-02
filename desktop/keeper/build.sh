#!/usr/bin/env bash
# Build desktop/keeper/ferrus-keeper, which every release takes as it is. With --check, see whether the one that is
# there comes from this source.
set -euo pipefail

cd "$(dirname "$0")"
check="${1:-}"
if [ -e ferrus-keeper ] && [ "$check" != --check ]; then
  echo "There is a keeper already. Another one makes macOS ask every user again. If that is what you want, remove" >&2
  echo "desktop/keeper/ferrus-keeper first." >&2
  exit 1
fi
if [ ! -f release.pub ]; then
  echo "There is no desktop/keeper/release.pub. See docs/contributing/development.md." >&2
  exit 1
fi

FERRUS_RELEASE_PUBLIC_KEY="$(cat release.pub)"
export FERRUS_RELEASE_PUBLIC_KEY MACOSX_DEPLOYMENT_TARGET=11.0
# The messages of a panic name the files of this computer, and the linker makes its UUID from those it has read. Without
# them the file is the same from any folder.
repository="$(cd ../.. && pwd -P)"
crates="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS="--remap-path-prefix=$repository=. --remap-path-prefix=$crates=cargo -Clink-arg=-Wl,-S"
cargo build --locked --release --target-dir target/keeper --bin ferrus-keeper
codesign --force --timestamp=none --sign - --identifier dev.ferrus.keeper --options runtime \
  target/keeper/release/ferrus-keeper
codesign --verify --strict target/keeper/release/ferrus-keeper
if strings target/keeper/release/ferrus-keeper | grep -F "$HOME"; then
  echo "The keeper names files of this computer" >&2
  exit 1
fi
if [ "$check" = --check ]; then
  cmp target/keeper/release/ferrus-keeper ferrus-keeper
  echo "The keeper comes from this source"
  exit
fi
cp target/keeper/release/ferrus-keeper .
codesign -dvvv ferrus-keeper 2>&1 | grep '^CDHash='
