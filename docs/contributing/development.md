# Development

How to build, lint, and test Ferrus, and what CI runs.

## Toolchain

Ferrus builds on stable Rust. The minimum supported version is the `rust-version` in `Cargo.toml`.
SQLite and the Tree-sitter grammar are compiled from source, so a C compiler is needed.

## Commands

```sh
cargo build                          # compile
cargo build --release                # optimized build
cargo check                          # fast type-check
cargo fmt                            # format
cargo test <name>                    # run a single test by name
```

Before submitting a change, all of these pass:

```sh
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

## Cargo features

`update-check` is on by default; `nano-openai`, `nano-mcp`, and `bridge` are opt-in. The
[feature table](../installation.md#cargo) says what each one adds. For work on Nano, add
`--features nano-openai` to the build, test, and Clippy commands, and `nano-mcp` when testing external
MCP peers:

```sh
cargo clippy --features nano-openai,nano-mcp -- -D warnings
cargo test --features nano-openai,nano-mcp
cargo clippy --no-default-features --features nano-openai -- -D warnings
```

The last one finds code that only compiles because `nano-mcp` turns on features of a shared dependency.

`bridge` turns both on and adds `ferrus bridge`. Use it for work on `src/bridge.rs`, `src/hq/bridge/`,
`src/lsp/`, and `src/skills/`.

### Tests of the bridge

`tests/bridge.rs` runs `ferrus bridge` as a process of its own, against model servers played in the test. How fast
it is depends on the computer, and in CI Windows is several times slower. So a test there:

- Plays a server with `serve`. It goes on when a session closes its connection, which can happen at any point.
- Waits for the state it needs, with `until` or a loop up to `PATIENCE`. What Ferrus does after it has published a
  state, such as removing a worktree, may come later.

When a job fails now and then, do not run it again until it passes. Which test fails can be chance, but the cause is
not: look for it in Ferrus too, and add a test that fails each time.

## Desktop

`desktop/` is a workspace of its own, and its commands run there:

```sh
cd desktop
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
FERRUS_BIN=../target/debug/ferrus cargo run
```

`FERRUS_BIN` selects a `ferrus` built with `--features bridge`. What a build needs:

- macOS: the Xcode command line tools. Shaders are compiled at startup, so the Metal Toolchain is not needed.
- Linux: a C compiler, `pkg-config`, and the packages that `.github/scripts/linux-desktop.Dockerfile` names for
  Ubuntu.
- Windows: the C++ build tools of Visual Studio with a Windows SDK, whose `fxc.exe` compiles the shaders of a release
  build, and whose `rc.exe` puts in the icon.

The `wayland` and `x11` features of `gpui_platform` are off by default. Without them the application starts on Linux
and never shows a window.

`desktop/bundle-macos.sh` builds `desktop/target/Ferrus.app` from release builds of the window and of `ferrus`, and
`desktop/bundle-linux.sh` and `bundle-windows.ps1` a folder with the same. For a release,
`.github/scripts/build-macos-desktop.sh`, `build-linux-desktop.sh`, and `build-windows-desktop.ps1` pack that into
`dist/`, and install it from there with the install script into a temporary folder. The one for Linux does so with
Docker in Ubuntu 22.04, so that the result runs on every system with the same or a newer glibc. The version is the one
of `desktop/Cargo.toml`: keep it the same as in `Cargo.toml`.

`Ferrus.app` is signed with your Apple Development certificate, or ad hoc if there is none.
`FERRUS_SIGN_IDENTITY` names another certificate, and `-` stands for ad hoc, as in a release: a certificate shows
the name and email address of its owner to everybody who has the archive.

Both programs in it have the hardened runtime, so that no other program gets into them.

### The keeper

On macOS `ferrus-keeper` of a release has the key of the settings. [Why](../design/desktop.md#providers), and what it
may do, is in the design notes. Two things in the repository belong to it:

- `desktop/keeper/ferrus-keeper` is the program as it is in every release. macOS asks every user again when it changes,
  by a single byte. So it is built only when its source changes: remove it, run `desktop/keeper/build.sh`, and commit
  the new one. `src/nano/vault/mach.rs` is a part of it too. `desktop/keeper/build.sh --check` builds it again and
  compares the two. They are the same with the tools it was built with: Rust 1.101.0 and Xcode 27.3.
- `desktop/keeper/release.pub` is the public half of the key that signs the releases. The keeper has it built in, so
  another one needs another keeper.

The private half is the secret `FERRUS_RELEASE_KEY` of the repository on GitHub. Whoever has it can make a program that
gets the key of every user. To make a pair:

```sh
cd desktop/keeper
cargo run --release --bin release-key -- new ~/ferrus-release.key > release.pub
gh secret set FERRUS_RELEASE_KEY < ~/ferrus-release.key
```

GitHub does not show a secret again. Keep the file where you keep passwords, and nowhere else.

A release is signed in a job of its own, `sign-desktop` in `publish.yml`, since a dependency of the build could read the
key. `.github/scripts/sign-macos-desktop.sh` puts the keeper in the packed application there, and signs for it. A bundle
that you build has no keeper, and the Keychain asks about each build.

`desktop/keeper/test.sh` tries the keeper with a key, a home, and a keychain of its own. It builds a keeper for that,
and plays releases, updates, and programs that want the key. Run it after a change to the keeper, or to what `ferrus`
says to it.

### Sign-in with GitHub

Everybody who signs in with GitHub does so through one OAuth app, "Ferrus" of the organization `ferrus-dev`. Its
client ID is in `src/hq/bridge/provider/github.rs`. It is not a secret, and the device flow needs no client secret.

- The app has "Enable Device Flow" on and "Expire user access tokens" off: Ferrus does not renew tokens.
- A fork needs an app of its own. Set `FERRUS_GITHUB_CLIENT_ID` when building `ferrus` or the bundle, or when
  running it. An empty value turns the sign-in off, as the tests do.
- `cargo test --features bridge github_knows_ferrus -- --ignored` asks github.com whether the app is set up.
- `cargo test --features bridge copilot_lists_the_models -- --ignored --nocapture` signs in with an account and shows
  the models that Copilot has for it. Run it after a change to how Ferrus asks Copilot: what GitHub gives to which
  program is not documented, and the tests only play it.

### Pictures of the window

On macOS, `tour` is an ignored test that opens the real window without a display, follows a script, and saves
pictures. `src/tour.rs` lists the steps. Set `HOME` to a scratch directory to keep your projects out, and
`FERRUS_VAULT_KEY_FILE` to a file in it to keep out your Keychain, which does not go by `HOME`:

```sh
printf 'wait 2\nshot home\nquit\n' > /tmp/script
FERRUS_VAULT_KEY_FILE=/tmp/vault.key FERRUS_TOUR=/tmp/script FERRUS_SHOTS=/tmp cargo test tour -- --ignored
```

## What CI runs

The `Rust` workflow (`.github/workflows/rust.yml`) runs on every pull request, with `--locked`:

- Linux: formatting, and Clippy with the default features, with none, and with Nano; tests with the default
  features and with Nano.
- macOS and Linux: Clippy and tests with `nano-openai,nano-mcp`.
- Linux and Windows: Clippy with `bridge`, and the tests of the bridge, of skills, and of language servers.
- Each OS: Clippy and tests of `desktop/`; its formatting on Linux.
- macOS: the test of the keeper.
- The packaged `Ferrus.app`: its installation, signature, architecture, and deployment target. The window is not
  opened.
- The packaged application for Linux on `x86_64`: its installation, menu entry, libraries, and glibc. The window is
  opened on a virtual X11 display.
- The packaged application for Windows: its installation, menu entry, and that it needs no C runtime. The window is
  opened.
- Windows: the core tests, and in a job of its own the suite of Nano.
- The packaged Apple Silicon archive: its deployment target (macOS 11.0), its checksum, and a run of
  the binary. It runs on the runner's macOS; older versions are not exercised.
- A smoke test of `ferrus init` and `ferrus doctor` on each OS.

The `Publish` workflow runs when a GitHub release is published: it publishes the crate, and builds the
release archives, those of the desktop application included.

crates.io gives it a token for one release through [trusted publishing](https://crates.io/docs/trusted-publishing),
which knows this repository, `publish.yml`, and the environment `crates-io`. Its actions are pinned to commits, since a
tag can be moved. Dependabot opens one pull request a month with their updates.

## Dependencies

```sh
cargo update
cargo audit      # cargo install cargo-audit
```

- `svir`, `tree-sitter`, and `tree-sitter-rust` are pinned to exact versions. Read svir's changelog
  against the [provider contract](../ferrus-nano/ferrus-nano-provider.md) before moving it.
- A new Tree-sitter runtime or grammar changes `EXTRACTOR_VERSION` in
  `src/repository_graph/extractors/rust.rs`, so that indexed fragments are extracted again.
- `crossterm` keeps `use-dev-tty`. Without it, text that arrives together with a resize of the terminal is not seen
  until the next key.
- `jsonschema` stays on the version `neva` uses, so that one copy is compiled.
- `rusqlite` takes `&mut Connection` to install a progress handler. Bounded reads use
  `DeadlineConnection` (`src/sqlite_deadline.rs`) instead of installing their own.

## Agent skills

`.agents/skills/ferrus*` are the skills `ferrus init` installs, and `src/cli/commands/init.rs` embeds
the same text: change both together, a test compares them. `.agents/skills/neva` and
`.agents/skills/svir` are copies from the documentation repositories of those crates. Update them with
the crate, not by hand.
