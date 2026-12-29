#!/usr/bin/env bash
set -euo pipefail

# Build, package, and verify Ferrus.app. Keep these identical to install.sh and the asset upload paths.
target=aarch64-apple-darwin
archive="ferrus-desktop-${target}.tar.gz"
test "$(uname -m)" = arm64

# An archive for everybody has no certificate of a developer in it: that would show a name and an email address.
FERRUS_SIGN_IDENTITY=- bash desktop/bundle-macos.sh
mkdir -p dist
# Without the extended attributes of this computer, which would unpack as files of their own.
COPYFILE_DISABLE=1 tar --no-xattrs -C desktop/target -czf "dist/${archive}" Ferrus.app
(
  cd dist
  shasum -a 256 "$archive" > "${archive}.sha256"
)

# Install what was packaged, the way a user does.
smoke_root="$(mktemp -d)"
trap 'rm -rf "$smoke_root"' EXIT
mkdir -p "$smoke_root/bin" "$smoke_root/home" "$smoke_root/apps"
cat > "$smoke_root/bin/curl" <<'SH'
#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) output="$2"; shift 2 ;;
    -w) shift 2 ;;
    -*) shift ;;
    *) url="$1"; shift ;;
  esac
done
cp "$PACKAGES/${url##*/}" "$output"
printf 200
SH
chmod +x "$smoke_root/bin/curl"
env PATH="$smoke_root/bin:$PATH" PACKAGES="$PWD/dist" HOME="$smoke_root/home" \
  FERRUS_INSTALL_DIR="$smoke_root/apps" sh install.sh --components desktop

app="$smoke_root/apps/Ferrus.app"
codesign --verify --deep --strict "$app"
plutil -lint -s "$app/Contents/Info.plist"
test -f "$app/Contents/Resources/LICENSE"
test -f "$app/Contents/Resources/NOTICE"
for executable in "$app/Contents/MacOS/ferrus-desktop" "$app/Contents/MacOS/ferrus"; do
  test "$(lipo -archs "$executable")" = arm64
  minos="$(otool -l "$executable" | awk '$1 == "cmd" && $2 == "LC_BUILD_VERSION" { build_version = 1; next } build_version && $1 == "minos" { print $2; build_version = 0 }')"
  echo "Packaged macOS deployment target: $minos"
  test "$minos" = 11.0
done
# The window starts this one for each project.
env HOME="$smoke_root/home" "$app/Contents/MacOS/ferrus" --version
env HOME="$smoke_root/home" "$app/Contents/MacOS/ferrus" bridge --help >/dev/null
