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
python3 scripts/check_module_size.py
```

## Cargo features

`update-check` is on by default; `nano-openai` and `nano-mcp` are opt-in. The
[feature table](../installation.md#cargo) says what each one adds. For work on Nano, add
`--features nano-openai` to the build, test, and Clippy commands, and `nano-mcp` when testing external
MCP peers:

```sh
cargo clippy --features nano-openai,nano-mcp -- -D warnings
cargo test --features nano-openai,nano-mcp
```

## What CI runs

The `Rust` workflow (`.github/workflows/rust.yml`) runs on every pull request, with `--locked`:

- Linux: formatting, the module size check, and Clippy with the default features, with none, and with
  Nano; tests with the default features and with Nano.
- macOS and Linux: Clippy and tests with `nano-openai,nano-mcp`.
- Windows: the core tests, and the Nano suites in a job of their own.
- The packaged Apple Silicon archive: its deployment target (macOS 11.0), its checksum, and a run of
  the binary. It runs on the runner's macOS; older versions are not exercised.
- A smoke test of `ferrus init` and `ferrus doctor` on each OS.

The `Publish` workflow runs when a GitHub release is published: it publishes the crate and builds the
release archives.

## Dependencies

```sh
cargo update
cargo audit      # cargo install cargo-audit
```

- `svir`, `tree-sitter`, and `tree-sitter-rust` are pinned to exact versions. Read svir's changelog
  against the [provider contract](../ferrus-nano/ferrus-nano-provider.md) before moving it.
- A new Tree-sitter runtime or grammar changes `EXTRACTOR_VERSION` in
  `src/repository_graph/extractors/rust.rs`, so that indexed fragments are extracted again.
- `jsonschema` stays on the version `neva` uses, so that one copy is compiled.
- `rusqlite` takes `&mut Connection` to install a progress handler. Bounded reads use
  `DeadlineConnection` (`src/sqlite_deadline.rs`) instead of installing their own.

## Agent skills

`.agents/skills/ferrus*` are the skills `ferrus init` installs, and `src/cli/commands/init.rs` embeds
the same text: change both together, a test compares them. `.agents/skills/neva` and
`.agents/skills/svir` are copies from the documentation repositories of those crates. Update them with
the crate, not by hand.
