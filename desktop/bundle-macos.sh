#!/usr/bin/env bash
# Build desktop/target/Ferrus.app: the window, and the ferrus it starts for each project.
set -euo pipefail

if [ "$(uname)" != Darwin ]; then
  echo "Ferrus.app is built on macOS" >&2
  exit 1
fi

cd "$(dirname "$0")"
# What signs a release. The programs that a build runs have no use for it.
release_key="${FERRUS_RELEASE_KEY:-}"
unset FERRUS_RELEASE_KEY
app="$PWD/target/Ferrus.app"
version="$(sed -n 's/^version = "\([0-9.]*\).*/\1/p' Cargo.toml | head -n 1)"

# The same deployment target as the release archives.
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --locked --release --target-dir target
cargo build --locked --profile dist --features bridge --bin ferrus \
  --manifest-path ../Cargo.toml --target-dir ../target

# Put it together aside, so that a failure leaves the previous bundle alone.
stage="$(mktemp -d "$PWD/target/bundle.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
contents="$stage/Ferrus.app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources" "$stage/icon.iconset"

cp target/release/ferrus-desktop ../target/dist/ferrus "$contents/MacOS/"
cp ../LICENSE ../NOTICE "$contents/Resources/"

for size in 16 32 128 256 512; do
  sips -z "$size" "$size" assets/icon.png \
    --out "$stage/icon.iconset/icon_${size}x${size}.png" >/dev/null
  sips -z "$((size * 2))" "$((size * 2))" assets/icon.png \
    --out "$stage/icon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil --convert icns --output "$contents/Resources/Ferrus.icns" "$stage/icon.iconset"

cat >"$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>ferrus-desktop</string>
  <key>CFBundleIconFile</key>
  <string>Ferrus</string>
  <key>CFBundleIdentifier</key>
  <string>dev.ferrus.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Ferrus</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key>
  <string>$MACOSX_DEPLOYMENT_TARGET</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST
plutil -lint -s "$contents/Info.plist"

# macOS knows a program with an ad-hoc signature by its contents alone, so the Keychain asks the user again after
# each build. With a certificate from Apple it goes by the team and the identifier, which stay the same. A release has
# neither, and leaves the key to the keeper.
# FERRUS_SIGN_IDENTITY names another certificate, and "-" is an ad-hoc signature.
identity="${FERRUS_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
  identity="$(security find-identity -v -p codesigning |
    awk '/"Apple Development: / && !found { print $2; found = 1 }')"
fi
if [ -z "$identity" ]; then
  echo "No valid Apple Development certificate: signing ad hoc" >&2
  identity=-
fi

# An ad-hoc signature runs on any Mac, unless macOS holds the application in quarantine, as it does with what a
# browser downloads. Without a Developer ID and notarization the user has to allow that.
# The hardened runtime keeps the libraries and debuggers of other programs out. They could read the key.
sign=(codesign --force --timestamp=none --options runtime --sign "$identity")
"${sign[@]}" --identifier dev.ferrus.cli "$contents/MacOS/ferrus"
if [ -n "$release_key" ]; then
  # As it is: signed again, it would be another program.
  cp keeper/ferrus-keeper "$contents/MacOS/"
  code="$(codesign -dvvv "$contents/MacOS/ferrus" 2>&1 | sed -n 's/^CDHash=//p')"
  cargo build --locked --release --manifest-path keeper/Cargo.toml --target-dir keeper/target --bin release-key
  FERRUS_RELEASE_KEY="$release_key" keeper/target/release/release-key sign "$code" "$(cat keeper/release.pub)" \
    >"$contents/Resources/ferrus.sig"
fi
"${sign[@]}" "$stage/Ferrus.app"
codesign --verify --deep --strict "$stage/Ferrus.app"

rm -rf "$app"
mv "$stage/Ferrus.app" "$app"
echo "$app"
