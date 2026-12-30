#!/usr/bin/env bash
# Build desktop/target/ferrus-desktop-TARGET: the window, and the ferrus it starts for each project.
set -euo pipefail

if [ "$(uname)" != Linux ]; then
  echo "This bundle is built on Linux" >&2
  exit 1
fi

cd "$(dirname "$0")"
name="ferrus-desktop-$(uname -m)-unknown-linux-gnu"

cargo build --locked --release --target-dir target
cargo build --locked --profile dist --features bridge --bin ferrus \
  --manifest-path ../Cargo.toml --target-dir ../target

# Put it together aside, so that a failure leaves the previous bundle alone.
stage="$(mktemp -d "$PWD/target/bundle.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name/bin"
cp target/release/ferrus-desktop ../target/dist/ferrus "$stage/$name/bin/"
cp assets/logo.svg "$stage/$name/ferrus.svg"
cp ../LICENSE ../NOTICE "$stage/$name/"

rm -rf "target/$name"
mv "$stage/$name" "target/$name"
echo "built $PWD/target/$name"
