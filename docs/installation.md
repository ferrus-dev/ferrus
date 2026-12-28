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
| `FERRUS_INSTALL_VERSION` | A release tag, such as `0.7.0-alpha.1`. Default: the latest release |
| `FERRUS_INSTALL_COMPONENTS` | `all` (default), `ferrus`, `nano`, or `desktop` |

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

This installs only `Ferrus.app`, on a Mac with Apple Silicon and macOS 11.0 or newer. It is not part of `all`.

- It goes to `/Applications`, or to `~/Applications` if you may not write there. `FERRUS_INSTALL_DIR` names
  another folder.
- It has a `ferrus` of its own, so it needs no other installation, and changes none.
- To update it, quit it and run the same command.
- It is not notarized by Apple. What the script downloads opens as it is. An archive that you download with a
  browser is blocked until you allow the application in System Settings, under Privacy & Security.

There is no release for Linux, Windows, or an Intel Mac. The application has not been run there; the
[guide](desktop.md#build-from-source) says how to build it.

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
