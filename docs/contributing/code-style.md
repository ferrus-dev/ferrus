# Code style

The rules for Rust code in this repository, and the characters code and docs are written in.

## Rust

- Do not call `unwrap()` or `expect()` outside tests. Propagate errors, handle missing values
  explicitly, or model invariants so invalid states cannot be constructed. Clippy enforces this rule;
  do not replace these calls with panic-based equivalents or suppress the lints to bypass it.
- Format with `cargo fmt`. Clippy runs with `-D warnings`.
- Prefer explicit, boring solutions over clever ones in orchestration code.
- Keep logs, errors, and state transitions understandable to a human operator.

## Layout

- Separate functions, methods, type declarations, and distinct logical steps with one blank line. Keep
  closely related statements together when they form one operation; avoid adding blank lines inside
  compact expressions or between every statement.
- Keep related `mod` and `pub mod` declarations together without blank lines, like `use` imports.
- Keep Rust source files at or below 1000 lines, including tests. Split larger modules by
  responsibility into focused submodules, preserving visibility and behavior. Do not use `include!` or
  arbitrary numbered chunks to work around the limit. `scripts/check_module_size.py` checks it.

## Characters

Write code and documentation using only characters found on a US keyboard layout:

- `-` or `--` instead of an em dash.
- `->` or `<-` instead of a Unicode arrow.
- `...` (three periods) instead of a single ellipsis character.
- Plain ASCII quotes and punctuation.

Intentional Unicode test fixtures and terminal UI glyph tables are exceptions, when the characters
themselves are the behavior under test or part of the rendered interface.
