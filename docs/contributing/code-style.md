# Code style

The rules for Rust code in this repository, and the characters code and docs are written in.

## Rust

- Do not call `unwrap()` or `expect()` outside tests. Propagate errors, handle missing values
  explicitly, or model invariants so invalid states cannot be constructed. Clippy enforces this rule;
  do not replace these calls with panic-based equivalents or suppress the lints to bypass it.
- Format with `cargo fmt`. Clippy runs with `-D warnings`.
- Give a process that Ferrus starts an input of its own: `Stdio::null()`, or a pipe. `output()` of Tokio passes on
  that of Ferrus, unlike the one of the standard library. In the bridge, Nano, and an MCP session that is the pipe
  with the requests, and on Windows a process does not start while another one is reading its input.
- Do not give Git a path that comes from `canonicalize()`, such as the root of a project: on Windows it begins with
  `\\?\`, which Git does not take. Only the folder of `-C` may. Give the content, or the path it was made from.
- Replace an owner-only file with `replace` in `src/nano/private.rs`, and read it with `read_only_file`. Windows
  does not replace a file that somebody has open without sharing it, so a call of its API that works in a test fails
  for a user when another part of Ferrus reads the file in that moment.
- Prefer explicit, boring solutions over clever ones in orchestration code.
- Keep logs, errors, and state transitions understandable to a human operator.

## Layout

- Separate functions, methods, type declarations, and distinct logical steps with one blank line. Keep
  closely related statements together when they form one operation; avoid adding blank lines inside
  compact expressions or between every statement.
- Keep related `mod` and `pub mod` declarations together without blank lines, like `use` imports.
- Split a file by responsibility, not by the number of its lines. One long file is better than two that only make
  sense together.

## Characters

Write code and documentation using only characters found on a US keyboard layout:

- `-` or `--` instead of an em dash.
- `->` or `<-` instead of a Unicode arrow.
- `...` (three periods) instead of a single ellipsis character.
- Plain ASCII quotes and punctuation.

Intentional Unicode test fixtures and terminal UI glyph tables are exceptions, when the characters
themselves are the behavior under test or part of the rendered interface.
