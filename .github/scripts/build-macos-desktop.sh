#!/usr/bin/env bash
set -euo pipefail

# Build, package, and verify Ferrus.app. Keep these identical to install.sh and the asset upload paths.
target=aarch64-apple-darwin
archive="ferrus-desktop-${target}.tar.gz"
test "$(uname -m)" = arm64

# Without its signature the next release would have macOS ask every user again.
if [ "${GITHUB_EVENT_NAME:-}" = release ] && [ -e desktop/keeper/ferrus-keeper ] && [ -z "${FERRUS_RELEASE_KEY:-}" ]; then
  echo "A release needs the secret FERRUS_RELEASE_KEY" >&2
  exit 1
fi

# An archive for everybody has no certificate of a developer in it: that would show a name and an email address.
FERRUS_SIGN_IDENTITY=- bash desktop/bundle-macos.sh
mkdir -p dist
# Without the extended attributes of this computer, which would unpack as files of their own.
COPYFILE_DISABLE=1 tar --no-xattrs -C desktop/target -czf "dist/${archive}" Ferrus.app
(
  cd dist
  shasum -a 256 "$archive" > "${archive}.sha256"
)

smoke_root="$(mktemp -d)"
trap 'rm -rf "$smoke_root"' EXIT
mkdir -p "$smoke_root/home"
bash .github/scripts/install-from-dist.sh "$smoke_root/home" "$smoke_root/apps"

app="$smoke_root/apps/Ferrus.app"
codesign --verify --deep --strict "$app"
plutil -lint -s "$app/Contents/Info.plist"
test -f "$app/Contents/Resources/LICENSE"
test -f "$app/Contents/Resources/NOTICE"
if [ -n "${FERRUS_RELEASE_KEY:-}" ]; then
  cmp desktop/keeper/ferrus-keeper "$app/Contents/MacOS/ferrus-keeper"
  test -s "$app/Contents/Resources/ferrus.sig"
fi
for executable in "$app/Contents/MacOS/"*; do
  test "$(lipo -archs "$executable")" = arm64
  # Read to its end: a pipe that closes early would fail the script.
  [[ "$(codesign -dv "$executable" 2>&1)" == *"flags="*"runtime"* ]]
  minos="$(otool -l "$executable" | awk '$1 == "cmd" && $2 == "LC_BUILD_VERSION" { build_version = 1; next } build_version && $1 == "minos" { print $2; build_version = 0 }')"
  echo "Packaged macOS deployment target: $minos"
  test "$minos" = 11.0
done
# The window starts this one for each project.
env HOME="$smoke_root/home" "$app/Contents/MacOS/ferrus" --version
env HOME="$smoke_root/home" "$app/Contents/MacOS/ferrus" bridge --help >/dev/null
