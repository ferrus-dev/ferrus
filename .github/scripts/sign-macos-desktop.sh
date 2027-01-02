#!/usr/bin/env bash
# sign-macos-desktop.sh: put the keeper of the key into the packed Ferrus.app in dist, and sign the release for it.
#
# FERRUS_RELEASE_KEY is here, so this builds nothing, and does not run Ferrus. What signs has to be built before:
# cargo build --locked --release --manifest-path desktop/keeper/Cargo.toml --bin release-key
set -euo pipefail

release_key="${FERRUS_RELEASE_KEY:?A release needs the secret FERRUS_RELEASE_KEY}"
unset FERRUS_RELEASE_KEY
# A test has a key of its own.
public_key="$(cat "${FERRUS_RELEASE_PUB:-desktop/keeper/release.pub}")"
archive=ferrus-desktop-aarch64-apple-darwin.tar.gz

folder="$(mktemp -d)"
trap 'rm -rf "$folder"' EXIT
(
  cd dist
  shasum -a 256 -c "${archive}.sha256"
)
tar -xzf "dist/${archive}" -C "$folder"
app="$folder/Ferrus.app"
codesign --verify --deep --strict "$app"
hash_of_ferrus() {
  codesign -dvvv "$1/Contents/MacOS/ferrus" 2>&1 | sed -n 's/^CDHash=//p'
}
code="$(hash_of_ferrus "$app")"

FERRUS_RELEASE_KEY="$release_key" desktop/keeper/target/release/release-key sign "$code" "$public_key" \
  > "$app/Contents/Resources/ferrus.sig"
# As it is: signed again, it would be another program.
cp desktop/keeper/ferrus-keeper "$app/Contents/MacOS/"
# This seals the folder, and leaves the two programs in it alone.
codesign --force --timestamp=none --options runtime --sign - "$app"

# Without the extended attributes of this computer, which would unpack as files of their own.
COPYFILE_DISABLE=1 tar --no-xattrs -C "$folder" -czf "dist/${archive}" Ferrus.app
(
  cd dist
  shasum -a 256 "$archive" > "${archive}.sha256"
)

mkdir "$folder/packed"
tar -xzf "dist/${archive}" -C "$folder/packed"
packed="$folder/packed/Ferrus.app"
codesign --verify --deep --strict "$packed"
test "$(hash_of_ferrus "$packed")" = "$code"
cmp desktop/keeper/ferrus-keeper "$packed/Contents/MacOS/ferrus-keeper"
grep -qE '^[0-9a-f]{128}$' "$packed/Contents/Resources/ferrus.sig"
echo "Signed dist/${archive}"
