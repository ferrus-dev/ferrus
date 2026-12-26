# Desktop application and its bridge

How the window in `desktop/` and `ferrus bridge` divide the work. Using the application is described
in [Desktop application](../desktop.md).

## Boundaries

- The window holds no orchestration. It draws state and sends commands; scheduling, leases, Nano
  sessions, and every file of a project belong to `ferrus bridge`, one process for each open project.
- `ferrus bridge` reuses the HQ scheduler, agent manager, and Nano hosts (`src/hq/bridge.rs`). It adds no
  second lifecycle: a rule that HQ keeps holds in the bridge.
- The protocol is `src/bridge.rs` in the library. The window depends on the library for these types
  only, without Cargo features.
- `desktop/` is a workspace of its own with its own lock file. Building or publishing Ferrus never
  compiles GPUI.
- `Ferrus.app` carries its own `ferrus`, since an application opened in Finder gets neither `FERRUS_BIN` nor
  a promise that the `ferrus` on the `PATH` has the bridge.

## Protocol

- One JSON object on each line: requests on stdin, events on stdout, diagnostics on stderr. A request
  has an ID, and exactly one `reply` event answers it.
- `hello` comes first and has the protocol version. The window refuses a version it does not know.
- Project state is sent whole when it changes. A transcript is sent once and then only what is new.
- A preview of streaming text may be dropped when the window falls behind. The journal is the
  conversation, as in HQ.
- An answer too large for one line becomes an error answer, so nothing waits for it forever.
- The patch of a task is for reading, not for applying: the bridge leaves out the contents of binary
  files and ends the patch at a whole line within `PATCH_BYTES`.
- A proposed specification, Outcome, or task is an entry of its conversation. A decision names the draft
  it is for, so one that arrives late cannot save another draft.
- Conversations have two slots: one for work, one for specifications and the tasks of milestones. A new
  conversation ends the live one in its slot, and the window tells the user before it does.
- When stdin closes, the bridge stops the agents it started and exits. An orphaned bridge must not
  keep working.

## Authority

- Opening a project reads it. A command of the user starts a conversation, turns on the queue, and
  changes `ferrus.toml`.
- The bridge selects Nano for both roles in memory. It never writes the agents registered for HQ.
- Only a save command of the user writes or archives a specification. A message sent while a draft waits
  declines that draft, and Nano reads the message in the same turn.
- A specification written by hand passes the same check as one from Nano, `check_new_spec` in
  `src/specs.rs`, and always becomes a new file.
- An archive conversation is for the specification it was started from, whatever is selected. The rules
  of the archive are `archive_blocker` in the project registry: the page shows the reason, and the
  operation itself checks again.
- Milestones are started through the run plan of HQ, `build_run_plan`: the bridge refuses one that is not
  ready or has an unfinished task. The session is bound to the chosen milestones, so a task that Nano
  proposes without its origin goes back to it and never reaches the user as one that can be approved.
- The queue starts only in a Git repository. Without worktrees Nano would edit the workspace, and no
  submission could be reviewed.
- `git init` runs only after the user agrees, and never inside a repository. The window asks before it
  adds a folder; in an open project the bridge does it. Whether there is a repository is asked of Git,
  never of a model.
- A conversation that waits for the user takes no review slot, so the queue goes on beside it.
- A specification is read only by a path that the bridge listed. It counts as archived when an archive
  record exists and its file is gone or has no open milestone, and is then read from the archive.
- Secrets do not leave the bridge: environment values of MCP servers are read back empty, and an empty
  value keeps the saved one. A provider key only goes in: the window learns whether there is one.
- A provider key belongs to one address. It is a new owner-only file each time, and the settings file
  names it, so the address and its key change in one step. Another address without a key of its own drops
  the saved one. A key file the user made is neither changed nor deleted.
- MCP servers of a project are machine-local, in `nano-mcp.toml` of its data directory. A repository
  cannot bring a server with it, since a stdio server is a program that runs as the user.
- A skill is untrusted text until the user has seen it. Installation names the digest of the version
  that was shown, downloads over HTTPS from public addresses only, and leaves out `scripts/` and
  binaries. A replaced or removed copy goes to the trash, not away.

## Drawing

- Colors and metrics are in `desktop/src/theme.rs`, and follow `ferrus-chat`. Views take them from there.
- The window records the page on screen in its history (`desktop/src/history.rs`) after any change. A view
  shows another page and does not report it.
- `desktop/assets/logo.svg` is the logo. `icon.png` is the same picture at 824 of 1024 pixels, the grid of
  macOS icons. `desktop/bundle-macos.sh` makes the icon of `Ferrus.app` from it, and outside of the bundle
  the program sets it at startup. Change both together.
- The changes of a task are drawn by the `Diff` of gpui-component, which draws only visible rows and
  highlights in the background. A patch it cannot read is shown as plain text, never hidden.
- Text from a model, a tool, or a skill is drawn as text or Markdown and never run or fetched.
- `desktop/src/tour.rs` drives the real window without a display and saves pictures of it. Use it to
  look at a change; see [Development](../contributing/development.md#desktop).
