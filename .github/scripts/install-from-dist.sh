#!/usr/bin/env bash
# install-from-dist.sh HOME DESTINATION: install the desktop application out of dist, the way a user does.
set -euo pipefail

home="$1"
destination="$2"
downloads="$(mktemp -d)"
trap 'rm -rf "$downloads"' EXIT
cat > "$downloads/curl" <<'SH'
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
chmod +x "$downloads/curl"
env -u XDG_DATA_HOME PATH="$downloads:$PATH" PACKAGES="$PWD/dist" HOME="$home" \
  FERRUS_INSTALL_DIR="$destination" sh install.sh --components desktop
