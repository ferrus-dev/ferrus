# Installation

Ferrus ships two binaries: `ferrus` (HQ, the CLI, and the MCP server) and `ferrus-nano` (the
[standalone Nano host](ferrus-nano/ferrus-nano-standalone.md)). Install them from a release archive or
with Cargo. The [desktop application](#desktop-application) is a separate download.

## Release archives

```sh
curl -fsSL https://ferrus.dev/cli/install.sh | sh
```

```powershell
iwr https://ferrus.dev/cli/install.ps1 -useb | iex
```

| Platform | Prebuilt archive |
|---|---|
| Linux | `x86_64`, `aarch64` |
| macOS | Apple Silicon, macOS 11.0 or newer |
| Windows | `x86_64` |

On an Intel Mac, install with Cargo. Archives include both binaries, built with Nano and external
MCP support. The scripts verify the published SHA-256 checksum before installing; a pinned release
without one installs with a warning.

| Variable | Effect |
|---|---|
| `FERRUS_INSTALL_DIR` | Destination. Default: `~/.local/bin`, or `%LOCALAPPDATA%\ferrus\bin` on Windows. For the desktop application, see [below](#desktop-application) |
| `FERRUS_INSTALL_VERSION` | A release tag, such as `v0.7.1-alpha.4`. Default: the latest release |
| `FERRUS_INSTALL_COMPONENTS` | `all` (default), `ferrus`, `nano`, or `desktop` |
| `FERRUS_INSTALL_MENU` | `0` installs the desktop application without an entry in the menu of applications |

### Selecting one binary

```sh
curl -fsSL https://ferrus.dev/cli/install.sh | sh -s -- --components nano
```

```powershell
& ([scriptblock]::Create((iwr https://ferrus.dev/cli/install.ps1 -useb).Content)) -Components nano
```

The parameter takes precedence over `FERRUS_INSTALL_COMPONENTS`. `all`, `ferrus`, and `nano` download the same
archive and keep binaries that are already installed. `ferrus` alone still has its compiled-in Nano
support. For an older release without `ferrus-nano`, `all` installs only `ferrus` with a warning,
and `nano` fails.

### Desktop application

```sh
curl -fsSL https://ferrus.dev/cli/install.sh | sh -s -- --components desktop
```

```powershell
& ([scriptblock]::Create((iwr https://ferrus.dev/cli/install.ps1 -useb).Content)) -Components desktop
```

This installs only the desktop application. It is not part of `all`.

| Platform | What it needs | Where it goes |
|---|---|---|
| Linux, `x86_64` and `aarch64` | glibc 2.35 or newer, such as Ubuntu 22.04 or Debian 12, and [some libraries](#libraries-on-linux) | `~/.local/share/ferrus-desktop`, with an entry in the menu of applications |
| macOS | Apple Silicon, macOS 11.0 or newer | `/Applications/Ferrus.app`, or `~/Applications` if you may not write there |
| Windows, `x86_64` | Windows 10 or newer | `%LOCALAPPDATA%\Programs\Ferrus`, with an entry in the Start menu |

- `FERRUS_INSTALL_DIR` names another folder to put it in.
- It has a `ferrus` of its own, so it needs no other installation, and changes none.
- It [updates itself](desktop.md#updates). To do so by hand, quit it and run the same command.
- On macOS it is not notarized by Apple. What the script downloads opens as it is. An archive that you download
  with a browser is blocked until you allow the application in System Settings, under Privacy & Security.
- On Windows it has no certificate either. SmartScreen may warn about an archive that you download with a browser.
- To remove it, delete the folder of the application and its entry in the menu:
  `~/.local/share/applications/dev.ferrus.Ferrus.desktop` on Linux, and
  `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Ferrus.lnk` on Windows.

There is no release for an Intel Mac. The application has not been run there; the
[guide](desktop.md#build-from-source) says how to build it.

#### Libraries on Linux

Most desktops have all of these. The script says which shared libraries are missing.

| For | On Debian and Ubuntu |
|---|---|
| The window, on Wayland or X11 | `libxkbcommon-x11-0`, `libfreetype6`, and a graphics driver with Vulkan or OpenGL, such as `mesa-vulkan-drivers` |
| The dialog that chooses a folder | `xdg-desktop-portal`, and the part for your desktop, such as `xdg-desktop-portal-gtk` |
| [The key of your providers](desktop.md#settings) | A keyring with the Secret Service, such as `gnome-keyring` or KWallet. Without one the key is in a file |

## Cargo

```sh
cargo install ferrus --locked
```

The minimum supported Rust version is the `rust-version` in [Cargo.toml](../Cargo.toml).

| Feature | Default | Adds |
|---|---|---|
| `update-check` | yes | Update notifications in HQ, with their HTTP and TLS client |
| `nano-openai` | no | Nano and the `ferrus-nano` binary |
| `nano-mcp` | no | External MCP tools for Nano, over stdio and HTTP |
| `bridge` | no | `ferrus bridge`, which the [desktop application](desktop.md) needs, with Nano and its MCP tools |

```sh
# Both binaries, as in the release archives
cargo install ferrus --locked --profile dist --features nano-openai,nano-mcp

# Without update notifications
cargo install ferrus --locked --no-default-features
```

`--profile dist` optimizes for size, as release archives do; the default `release` profile optimizes
for speed. [Binary size](binary-size.md) has the measurements.

## Next steps

```sh
ferrus init
ferrus register --supervisor claude-code --executor codex
ferrus
```

The [CLI and runtime reference](cli-and-runtime.md) describes each command. To use Nano, continue
with [its setup](ferrus-nano/ferrus-nano-launch.md).
