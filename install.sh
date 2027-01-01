#!/bin/sh
set -eu

REPO="${FERRUS_INSTALL_REPO:-ferrus-dev/ferrus}"
VERSION="${FERRUS_INSTALL_VERSION:-latest}"
COMPONENTS="${FERRUS_INSTALL_COMPONENTS:-all}"
BINARIES=""
TARGET=""
ARCHIVE=""
CHECKSUM_FILE=""
RELEASE_URL=""
CHECKSUM_URL=""
INSTALL_DIR=""
APP=""
STAGE=""
TMP_DIR=""
HAS_CHECKSUM=0

usage() {
    cat <<'EOF'
Usage: install.sh [--components all|ferrus|nano|desktop] [--help]

Components default to FERRUS_INSTALL_COMPONENTS, or all when unset.
  all      Install ferrus and ferrus-nano when available (default).
  ferrus   Install only ferrus; retain any existing ferrus-nano.
  nano     Install only ferrus-nano; fail if unavailable; retain existing ferrus.
  desktop  Install only the desktop application, on Linux or a Mac with
           Apple Silicon.

The first three download the same release archive. Selecting ferrus does not
disable the Nano support compiled into the ferrus binary. The desktop
application is not part of all. It has an archive of its own, brings the
ferrus that it needs, and leaves installed binaries as they are.
EOF
}

parse_args() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --components)
                if [ "$#" -lt 2 ] || [ -z "$2" ]; then
                    echo "error: --components requires all, ferrus, nano, or desktop" >&2
                    exit 1
                fi
                COMPONENTS="$2"
                shift 2
                ;;
            --components=*)
                COMPONENTS="${1#--components=}"
                shift
                ;;
            -h|--help)
                usage
                exit 0
                ;;
            *)
                echo "error: unknown argument: $1" >&2
                usage >&2
                exit 1
                ;;
        esac
    done

    case "$COMPONENTS" in
        all) BINARIES="ferrus ferrus-nano" ;;
        ferrus) BINARIES="ferrus" ;;
        nano) BINARIES="ferrus-nano" ;;
        desktop) ;;
        *)
            echo "error: invalid components: $COMPONENTS (expected all, ferrus, nano, or desktop)" >&2
            exit 1
            ;;
    esac
}

need_cmd() {
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "error: required command not found: $1" >&2
        exit 1
    fi
}

detect_platform() {
    os="$(uname -s)"
    arch="$(uname -m)"

    if [ "$COMPONENTS" = "desktop" ]; then
        case "${os}-${arch}" in
            Darwin-arm64|Darwin-aarch64)
                TARGET="aarch64-apple-darwin"
                APP_NAME="Ferrus.app"
                APP_ENTRY="$APP_NAME"
                APP_BIN="Contents/MacOS"
                APP_EXTRA="Contents/Info.plist"
                ;;
            Linux-x86_64|Linux-amd64|Linux-aarch64|Linux-arm64)
                case "$arch" in
                    x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
                    *) TARGET="aarch64-unknown-linux-gnu" ;;
                esac
                APP_NAME="ferrus-desktop"
                APP_ENTRY="ferrus-desktop-${TARGET}"
                APP_BIN="bin"
                APP_EXTRA="ferrus.svg"
                ;;
            *)
                echo "error: the desktop application is only released for Linux, Windows, and macOS on Apple Silicon, not for ${os} ${arch}" >&2
                echo "hint: docs/desktop.md in the repository says how to build it" >&2
                exit 1
                ;;
        esac
        ARCHIVE="ferrus-desktop-${TARGET}.tar.gz"
        CHECKSUM_FILE="${ARCHIVE}.sha256"
        return
    fi

    case "$os" in
        Linux)
            case "$arch" in
                x86_64|amd64)
                    TARGET="x86_64-unknown-linux-gnu"
                    ;;
                aarch64|arm64)
                    TARGET="aarch64-unknown-linux-gnu"
                    ;;
                *)
                    echo "error: unsupported Linux architecture: ${arch}" >&2
                    echo "supported Linux targets: x86_64, aarch64" >&2
                    exit 1
                    ;;
            esac
            ;;
        Darwin)
            case "$arch" in
                x86_64|amd64)
                    TARGET="x86_64-apple-darwin"
                    ;;
                aarch64|arm64)
                    TARGET="aarch64-apple-darwin"
                    ;;
                *)
                    echo "error: unsupported macOS architecture: ${arch}" >&2
                    echo "supported macOS targets: x86_64, arm64" >&2
                    exit 1
                    ;;
            esac
            ;;
        *)
            echo "error: unsupported platform: ${os}" >&2
            echo "supported platforms: Linux, macOS" >&2
            exit 1
            ;;
    esac

    ARCHIVE="ferrus-${TARGET}.tar.gz"
    CHECKSUM_FILE="${ARCHIVE}.sha256"
}

resolve_url() {
    case "$VERSION" in
        latest)
            RELEASE_URL="https://github.com/${REPO}/releases/latest/download/${ARCHIVE}"
            CHECKSUM_URL="https://github.com/${REPO}/releases/latest/download/${CHECKSUM_FILE}"
            ;;
        *)
            RELEASE_URL="https://github.com/${REPO}/releases/download/${VERSION}/${ARCHIVE}"
            CHECKSUM_URL="https://github.com/${REPO}/releases/download/${VERSION}/${CHECKSUM_FILE}"
            ;;
    esac
}

pick_install_dir() {
    if [ -n "${FERRUS_INSTALL_DIR:-}" ]; then
        INSTALL_DIR="$FERRUS_INSTALL_DIR"
        return
    fi

    if [ "$COMPONENTS" = "desktop" ] && [ "$APP_NAME" = "Ferrus.app" ] && [ -w /Applications ]; then
        INSTALL_DIR="/Applications"
        return
    fi

    if [ "$COMPONENTS" != "desktop" ] && [ -n "${XDG_BIN_HOME:-}" ]; then
        INSTALL_DIR="$XDG_BIN_HOME"
        return
    fi

    if [ -z "${HOME:-}" ]; then
        echo "error: HOME is not set" >&2
        exit 1
    fi

    if [ "$COMPONENTS" = "desktop" ] && [ "$APP_NAME" = "Ferrus.app" ]; then
        INSTALL_DIR="${HOME}/Applications"
    elif [ "$COMPONENTS" = "desktop" ]; then
        INSTALL_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}"
    else
        INSTALL_DIR="${HOME}/.local/bin"
    fi
}

app_is_open() {
    [ -d "$APP/$APP_BIN" ] || return 1
    if [ "$APP_NAME" = "Ferrus.app" ]; then
        pgrep -f "^${APP}/${APP_BIN}/" >/dev/null 2>&1
        return
    fi

    folder="$(cd "$APP/$APP_BIN" && pwd -P)"
    for process in /proc/[0-9]*/exe; do
        case "$(readlink "$process" 2>/dev/null)" in
            "$folder"/*) return 0 ;;
        esac
    done
    return 1
}

# The window and its ferrus have to be of one version, so a running one is not replaced.
ensure_app_is_closed() {
    if app_is_open; then
        echo "error: ${APP} is open. Quit it, and run this again." >&2
        exit 1
    fi
}

download_file() {
    url="$1"
    output="$2"
    label="$3"
    asset_name="$4"
    allow_missing="${5:-false}"

    if command -v curl >/dev/null 2>&1; then
        http_code="$(curl -sSL -o "$output" -w '%{http_code}' "$url")" || {
            echo "error: failed to download ${label} from ${url}" >&2
            exit 1
        }

        if [ "$http_code" = "200" ]; then
            return
        fi

        if [ "$http_code" = "404" ] && [ "$allow_missing" = "true" ]; then
            return 2
        fi

        if [ "$http_code" = "404" ]; then
            echo "error: ${label} was not found: ${url}" >&2
            echo "hint: the requested release may not include asset ${asset_name} for version ${VERSION}" >&2
        else
            echo "error: failed to download ${label} from ${url} (HTTP ${http_code})" >&2
        fi
        exit 1
    fi

    if command -v wget >/dev/null 2>&1; then
        if wget -qO "$output" "$url"; then
            return
        fi

        http_code="$(wget -S --spider "$url" 2>&1 | awk '/^  HTTP\// { code=$2 } END { print code }')"
        if [ "$http_code" = "404" ] && [ "$allow_missing" = "true" ]; then
            return 2
        fi

        if [ "$http_code" = "404" ]; then
            echo "error: ${label} was not found: ${url}" >&2
            echo "hint: the requested release may not include asset ${asset_name} for version ${VERSION}" >&2
        elif [ -n "$http_code" ]; then
            echo "error: failed to download ${label} from ${url} (HTTP ${http_code})" >&2
        else
            echo "error: failed to download ${label} from ${url}" >&2
        fi
        exit 1
    fi

    echo "error: either curl or wget is required" >&2
    exit 1
}

download_archive() {
    download_file "$RELEASE_URL" "$TMP_DIR/$ARCHIVE" "release archive" "$ARCHIVE"
}

download_checksum() {
    if download_file "$CHECKSUM_URL" "$TMP_DIR/$CHECKSUM_FILE" "checksum file" "$CHECKSUM_FILE" "true"; then
        HAS_CHECKSUM=1
        return
    fi

    if [ "$VERSION" = "latest" ]; then
        echo "error: checksum file was not found: ${CHECKSUM_URL}" >&2
        echo "hint: the latest release is expected to publish asset ${CHECKSUM_FILE}" >&2
        exit 1
    fi

    HAS_CHECKSUM=0
    echo "warning: checksum file ${CHECKSUM_FILE} is not available for ${VERSION}; proceeding without checksum verification for this pinned install" >&2
}

compute_sha256() {
    file="$1"

    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$file" | awk '{print $1}'
        return
    fi

    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$file" | awk '{print $1}'
        return
    fi

    echo "error: sha256sum or shasum is required for checksum verification" >&2
    exit 1
}

verify_checksum() {
    if [ "$HAS_CHECKSUM" -ne 1 ]; then
        return
    fi

    checksum="$(awk '{print $1}' "$TMP_DIR/$CHECKSUM_FILE")"
    if [ -z "$checksum" ]; then
        echo "error: checksum file is empty or malformed: $CHECKSUM_FILE" >&2
        exit 1
    fi

    actual_checksum="$(compute_sha256 "$TMP_DIR/$ARCHIVE")"
    if [ "$checksum" != "$actual_checksum" ]; then
        echo "error: checksum verification failed for $ARCHIVE" >&2
        echo "expected: $checksum" >&2
        echo "actual:   $actual_checksum" >&2
        exit 1
    fi
}

verify_archive_layout() {
    tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
    # Validate every selected binary before changing an existing installation.
    for binary in $BINARIES; do
        expected_entry="ferrus-${TARGET}/$binary"
        if [ ! -f "$TMP_DIR/$expected_entry" ]; then
            # Older releases contain only ferrus.
            if [ "$COMPONENTS" = "all" ] && [ "$binary" = "ferrus-nano" ]; then
                BINARIES="ferrus"
                echo "warning: this release does not include ferrus-nano; installing only ferrus" >&2
                if [ -e "$INSTALL_DIR/ferrus-nano" ]; then
                    echo "warning: existing $INSTALL_DIR/ferrus-nano was retained and may be incompatible. Remove it or install a release that includes Nano." >&2
                fi
            else
                echo "error: archive does not contain expected binary entry: $expected_entry" >&2
                exit 1
            fi
        fi
    done
}

verify_app() {
    tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
    for entry in "$APP_EXTRA" "$APP_BIN/ferrus-desktop" "$APP_BIN/ferrus"; do
        if [ ! -f "$TMP_DIR/$APP_ENTRY/$entry" ]; then
            echo "error: archive does not contain expected entry: $APP_ENTRY/$entry" >&2
            exit 1
        fi
    done
}

install_app() {
    mkdir -p "$INSTALL_DIR"
    # Copy it next to its place first, so that a failure leaves the installed one alone.
    STAGE="$(mktemp -d "$INSTALL_DIR/.ferrus-install.XXXXXX")"
    cp -R "$TMP_DIR/$APP_ENTRY" "$STAGE/$APP_NAME"
    ensure_app_is_closed
    # The installed one is in the temporary folder for a moment, and must not be cleaned up with it.
    trap '' INT TERM
    if [ -e "$APP" ]; then
        echo "warning: overwriting existing installation at $APP" >&2
        mv "$APP" "$STAGE/previous"
    fi
    if ! mv "$STAGE/$APP_NAME" "$APP"; then
        if [ -e "$STAGE/previous" ]; then
            mv "$STAGE/previous" "$APP"
        fi
        echo "error: failed to install $APP" >&2
        exit 1
    fi
}

# The name of this file is the one that the window gives itself, so that the desktop shows its icon.
add_to_menu() {
    if [ -z "${XDG_DATA_HOME:-}" ] && [ -z "${HOME:-}" ]; then
        return
    fi

    MENU="${XDG_DATA_HOME:-${HOME:-}/.local/share}/applications"
    mkdir -p "$MENU"
    folder="$(cd "$APP" && pwd)"
    # A quoted command escapes these, and then each backslash once more. A percent sign starts a field.
    command="$(printf '%s' "$folder/$APP_BIN/ferrus-desktop" | sed -e 's/[\\"`$]/\\&/g' -e 's/\\/\\\\/g' -e 's/%/%%/g')"
    icon="$(printf '%s' "$folder/$APP_EXTRA" | sed -e 's/\\/\\\\/g')"
    cat > "$MENU/dev.ferrus.Ferrus.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Ferrus
Comment=Work on a project with coding agents
Exec="${command}"
Icon=${icon}
Terminal=false
Categories=Development;
StartupWMClass=dev.ferrus.Ferrus
StartupNotify=true
EOF
}

check_libraries() {
    command -v ldd >/dev/null 2>&1 || return 0
    missing="$(ldd "$APP/$APP_BIN/ferrus-desktop" 2>/dev/null | awk '/not found/ { print $1 }' | sort -u | tr '\n' ' ')"
    if [ -n "$missing" ]; then
        echo "warning: this system lacks libraries that the application needs: $missing" >&2
        echo "hint: docs/installation.md in the repository names the packages" >&2
    fi
}

print_app_success() {
    echo "installed $APP_NAME to $APP"
    installed_version="$("$APP/$APP_BIN/ferrus" --version 2>/dev/null || true)"
    if [ -n "$installed_version" ]; then
        echo "version: ${installed_version}"
    else
        echo "warning: failed to determine the installed version" >&2
    fi
    if [ "$APP_NAME" = "Ferrus.app" ]; then
        echo "open it with: open \"$APP\""
    else
        echo "open Ferrus from the menu of your applications, or run: \"$APP/$APP_BIN/ferrus-desktop\""
    fi
}

install_binaries() {
    mkdir -p "$INSTALL_DIR"
    if [ "$COMPONENTS" != "nano" ] && [ -n "${HOME:-}" ]; then
        mkdir -p "${HOME}/.ferrus/projects"
    fi
    for binary in $BINARIES; do
        if [ -e "$INSTALL_DIR/$binary" ]; then
            echo "warning: overwriting existing installation at $INSTALL_DIR/$binary" >&2
        fi
        install "$TMP_DIR/ferrus-${TARGET}/$binary" "$INSTALL_DIR/$binary"
    done
}

print_success() {
    for binary in $BINARIES; do
        installed_version="$("$INSTALL_DIR/$binary" --version 2>/dev/null || true)"
        echo "installed $binary to $INSTALL_DIR/$binary"
        if [ -n "$installed_version" ]; then
            echo "version: ${installed_version}"
        else
            echo "warning: failed to determine installed $binary version" >&2
        fi
    done

    case ":$PATH:" in
        *:"$INSTALL_DIR":*)
            ;;
        *)
            echo "warning: ${INSTALL_DIR} is not on PATH" >&2
            echo "add this to your shell profile:" >&2
            echo "  export PATH=\"${INSTALL_DIR}:\$PATH\"" >&2
            ;;
    esac
}

main() {
    parse_args "$@"
    need_cmd uname
    need_cmd tar
    need_cmd mktemp
    need_cmd install

    detect_platform
    resolve_url
    pick_install_dir
    if [ "$COMPONENTS" = "desktop" ]; then
        APP="${INSTALL_DIR}/${APP_NAME}"
        ensure_app_is_closed
    fi

    echo "installing ferrus components: ${COMPONENTS} (${VERSION}) for ${TARGET}"
    echo "download: ${RELEASE_URL}"

    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_DIR" ${STAGE:+"$STAGE"}' EXIT INT TERM

    download_archive
    download_checksum
    verify_checksum
    if [ "$COMPONENTS" = "desktop" ]; then
        verify_app
        install_app
        if [ "$APP_NAME" != "Ferrus.app" ]; then
            # The application updates itself beside its place, where the menu is not to look for it.
            if [ "${FERRUS_INSTALL_MENU:-1}" != "0" ]; then
                add_to_menu
            fi
            check_libraries
        fi
        print_app_success
        return
    fi

    verify_archive_layout
    install_binaries
    print_success
}

main "$@"
