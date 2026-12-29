# Nano workspace tools

Issue #76 supplies a `Workspace` implementation of Nano's `Tools` port. It does not
register MCP handlers, start a model, or launch an Executor. The managed host must
validate the session authority and supply the assigned workspace root; standalone
hosts can supply an explicitly authorized root through the same constructor.

## Read and search

- `read_file`: `path`, optional 1-based `start_line`, `max_lines`, and `max_bytes`.
  Returns whole UTF-8 lines, their full-file SHA-256 digest, and explicit truncation.
  Line endings are returned verbatim. A line exceeding the byte allowance is omitted;
  `returned_lines = 0` with `truncated = true` means the first selected line did not fit.
  A range beyond EOF returns no text with `truncated = false`.
- `search_text`: literal, case-sensitive `query`, optional file/directory `paths`
  (default `["."]`), and `max_results`. Traversal is lexical within the admitted entry
  set. Each matching line yields one result with a 1-based line and UTF-8 byte column,
  a bounded snippet around the first match, and its source digest. Unsupported files,
  interrupted traversal, and resource caps make incompleteness explicit. This is not
  a regex or glob API. Queue keys use exact spelling on Unix and NT uppercase on
  Windows. Opened objects are deduplicated by filesystem identity before charging
  scan budgets, including on case-insensitive Unix volumes. Results retain the first
  visited spelling. Unsupported portable-path names make the search incomplete with
  bounded diagnostics; intentionally protected metadata remains hidden.

Every source record has `kind = "workspace"`, an opaque root identity, a local edit
`generation`, a relative path, and the digest of the bytes observed. These are current
workspace observations, not graph snapshot evidence. Generation advances for successful
native publications; external edits do not advance it. Digests remain the precondition
for writes, including after edits made outside Nano.

Default host limits are 1 MiB per file, 8 MiB of search content, 4096 visited/pending
entries, a 24 KiB serialized result, and a cooperative five-second operation deadline.
Files may consume the exact remaining search allowance. Growth probes share that
allowance; when no probe byte fits, the opened file's length is checked after reading.
Read results admit at most 2000 lines; search admits at most 128 matching lines.
Callers may request smaller outputs. JSON escaping counts toward the output allowance.
Filesystem work is synchronous and bounded per file; cancellation/deadline checkpoints
occur between files. No detached filesystem task continues after the engine drops a call.

## Exact patches

`apply_patch` changes one file with a flat call. An update replaces one nonempty exact
substring that must occur exactly once, including overlapping matches. No line number,
whitespace normalization, or fuzzy matching is involved. The full-file digest is still
required; missing or ambiguous text fails without writing:

```json
{"operation":"update","path":"src/lib.rs","expected_digest":"<SHA-256 from source.digest>","old_text":"old text","new_text":"new text"}
```

Several changes to one file are one call too, with `hunks` in place of `old_text` and `new_text`. Each
request sends the whole history again, so a call for each change is what makes a task expensive:

```json
{
  "operation":"update",
  "path":"src/lib.rs",
  "expected_digest":"<64 lowercase SHA-256 hex digits from read_file>",
  "hunks":[
    {"old_text":"old text","new_text":"new text"},
    {"start_line":30,"old_text":"}\n","new_text":"}\n\nfn added() {}\n"}
  ]
}
```

- All hunks refer to the file as it was read. None sees what another writes, and their order does not matter.
- Either all of them fit, or nothing is written. At most 128 are allowed per file.
- Two hunks must not touch the same text. Changes that depend on each other are one hunk, or a later call.
- `start_line` is for text that occurs more than once. It counts from 1, and the hunk then replaces whole
  lines from there on. An empty `old_text` inserts before that line, and an empty `new_text` removes the
  lines. Both texts end with a line break, or both leave out the last one, which then stays as it is.
- LF and CRLF are kept as they are written. There is no fuzzy matching, offset search, or implicit newline
  conversion.

Create and delete use `operation`, `path`, and `content` or `expected_digest`:

```json
{"operation":"create","path":"src/new.rs","content":"pub fn new() {}\n"}
```

```json
{"operation":"delete","path":"src/old.rs","expected_digest":"<SHA-256>"}
```

For several files, `edits` is an array of at most 16 such objects, encoded within 256 KiB. It must be an
array, not a string containing JSON, and stands alone. Several updates of one file with the same digest
count as one update with their hunks, since models write it in this way as well. Parents must already exist.

A flat call avoids nested argument serialization. All forms use the same confined preflight, durable effect
plans, and publication path. Invalid inputs return bounded fixed guidance without quoting their values or
parser errors.

The schema of the tool does not say which fields belong together: the description does, and the tool refuses
the rest. A schema for each combination was more than three times as long, in every request.

A patch that does not match says where. `mismatches` has an entry for each hunk that does not fit, up to
eight, so that the next call can correct all of them:

- `hunk` is its number, if there are several.
- `line` is the first line that differs, and `found` is what stands there, cut after 200 characters, with its
  indentation and line ending. Without a `start_line` this is the nearest place, the one with most of the
  lines of `old_text`.
- `old_text_at` has the lines where the text does stand: another one than `start_line`, or several.

This is to correct the call, never to apply it: the place that was found is not used. An `expected_digest`
that is no digest returns the current one.

All paths, bases, and hunks are checked before any publication. A stale base returns
`conflict`, its current digest when available, and a request to reread the file. No file
is written when preflight fails. Base digests are checked again before each publication,
including after staging. Existing permission modes and Windows owner/group/DACL are
retained; new files use owner-only permissions on Unix and inherited permissions on
Windows. Windows staging requests security-management rights only for updates that
copy owner/group/DACL. Other file contents and Git staging/history are untouched.

Batch target keys combine the opened parent directory's filesystem identity with the
filename key. Windows uses NT uppercase mapping. Unix conservatively rejects names
that collide after canonical Unicode decomposition and full default case folding,
including absent NFC/NFD targets and aliases such as long-s/ASCII s or sharp-s/ss.
This can reject a batch of distinct names on a case- or normalization-sensitive Unix
volume; submit those edits separately. Names
in different actual directories remain independent. Keys never change the names written.

Each file is staged in its destination directory and published individually; creation
never replaces an existing entry. A result lists `before_digest`, `intended_digest`,
`after_digest`, and one of `not_applied`, `applied`, or `durability_unconfirmed` per file.
`after_digest` describes an applied target (null for deletion); `intended_digest` also
records the target for edits that did not run. If a later file fails, the applied prefix
remains and later edits are not attempted. There is no multi-file atomicity or rollback.
A partial result is an unknown-effect tool outcome, so the engine stops for reconciliation.

The protocol is optimistic: digest checks cannot provide a filesystem compare-and-swap
against an unrelated process writing between the final check and rename. Concurrent
external writers should be quiesced by the host. A crash or engine interruption can lose
the returned report; recovery must compare the journaled intent with current content
before replaying any edit. Crash reconciliation is tracked in #84. Staged files may remain
after a crash and are excluded from native file access.

## Confinement and limitations

Paths are portable, relative, and at most 256 UTF-8 bytes. Traversal uses held directory
handles and component-relative no-follow opens on Unix and Windows. Symlinks, Windows
reparse points/junctions, hardlinks, special files, alternate streams, short-name aliases,
reserved device names, parent traversal, and nonportable spellings are rejected.

Any `.git` or `.ferrus` component is protected. Ferrus runtime database basenames and their
WAL/SHM/journal sidecars are also protected, as are owned `.nano-tmp-*` files. This tool set
never performs Git operations, lifecycle transitions, graph builds, or process execution.

Only UTF-8 text without NUL bytes is supported. Binary and oversized files produce typed
limitations. Updates preserve ordinary permission modes; preserving inode identity,
extended attributes, Windows audit SACLs, and concurrent metadata edits is not
part of this file-replacement contract. Root authority is host-owned; it is not a sandbox
against another process with the same OS account moving authorized directories.
