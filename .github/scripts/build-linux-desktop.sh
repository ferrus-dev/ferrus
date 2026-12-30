#!/usr/bin/env bash
set -euo pipefail

# Build, package, and verify the desktop application, in an old system that newer ones can run the result of.
if [ "${1:-}" != inside ]; then
  image=ferrus-linux-desktop
  docker build -t "$image" - < .github/scripts/linux-desktop.Dockerfile
  cargo_home="${CARGO_HOME:-$HOME/.cargo}"
  rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"
  exec docker run --rm --init --shm-size 512m --user "$(id -u):$(id -g)" \
    -v "$PWD:$PWD" -w "$PWD" -v "$cargo_home:$cargo_home" -v "$rustup_home:$rustup_home" \
    -e "CARGO_HOME=$cargo_home" -e "RUSTUP_HOME=$rustup_home" \
    -e "PATH=$cargo_home/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" \
    "$image" bash .github/scripts/build-linux-desktop.sh inside
fi

# Keep these identical to install.sh and the asset upload paths.
name="ferrus-desktop-$(uname -m)-unknown-linux-gnu"
archive="${name}.tar.gz"
# That of Ubuntu 22.04.
newest_glibc=2.35

bash desktop/bundle-linux.sh
mkdir -p dist
tar -C desktop/target -czf "dist/${archive}" "$name"
(
  cd dist
  sha256sum "$archive" > "${archive}.sha256"
)

smoke_root="$(mktemp -d)"
trap 'rm -rf "$smoke_root"' EXIT
mkdir -p "$smoke_root/home" "$smoke_root/run"
chmod 700 "$smoke_root/run"
bash .github/scripts/install-from-dist.sh "$smoke_root/home" "$smoke_root/apps"

app="$smoke_root/apps/ferrus-desktop"
test -f "$app/LICENSE"
test -f "$app/NOTICE"
desktop-file-validate "$smoke_root/home/.local/share/applications/dev.ferrus.Ferrus.desktop"
for executable in "$app/bin/ferrus-desktop" "$app/bin/ferrus"; do
  if ldd "$executable" | grep "not found"; then
    exit 1
  fi
  # Rust looks for some later functions itself, and goes on without them.
  needed="$(objdump -T "$executable" | grep -v ' w ' | grep -oE 'GLIBC_[0-9.]+' | sed 's/GLIBC_//' | sort -Vu | tail -n 1)"
  echo "$(basename "$executable") needs glibc $needed"
  test "$(printf '%s\n' "$needed" "$newest_glibc" | sort -V | tail -n 1)" = "$newest_glibc"
done

export HOME="$smoke_root/home" XDG_RUNTIME_DIR="$smoke_root/run"
unset WAYLAND_DISPLAY DISPLAY
# The window starts this one for each project.
"$app/bin/ferrus" --version
"$app/bin/ferrus" bridge --help >/dev/null

# Without the display code of GPUI the application runs, and no window comes.
Xvfb :99 -screen 0 1400x900x24 >/dev/null 2>&1 &
display=$!
DISPLAY=:99 "$app/bin/ferrus-desktop" &
window=$!
trap 'kill "$window" "$display" 2>/dev/null || true; rm -rf "$smoke_root"' EXIT
for _ in $(seq 30); do
  if DISPLAY=:99 xwininfo -root -tree 2>/dev/null | grep -q '"Ferrus"'; then
    echo "the window is open"
    exit 0
  fi
  sleep 1
done
echo "no window came" >&2
exit 1
