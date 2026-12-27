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
- When stdin closes, the bridge stops the agents it started, finishes an integration that has begun, for
  ten minutes at most, and exits. An orphaned bridge must not keep working, and must not leave changes
  in the files of the user that nobody accepted.

## Authority

- Opening a project reads it. A command of the user starts a conversation, turns on the queue, and
  changes `ferrus.toml`.
- The bridge selects Nano for both roles in memory. It never writes the agents registered for HQ.
- Only a save command of the user writes or archives a specification, or saves a review. A message sent
  while a draft waits declines that draft, and Nano reads the message in the same turn.
- A specification written by hand passes the same check as one from Nano, `check_new_spec` in
  `src/specs.rs`, and always becomes a new file.
- An archive conversation is for the specification it was started from, whatever is selected. The rules
  of the archive are `archive_blocker` in the project registry: the page shows the reason, and the
  operation itself checks again.
- Milestones are started through the run plan of HQ, `build_run_plan`: the bridge refuses one that is not
  ready or has an unfinished task. The session is bound to the chosen milestones, so a task that Nano
  proposes without its origin goes back to it and never reaches the user as one that can be approved.
- Which model a role uses is in the Nano settings, and each session reads them when it starts. The bridge
  sets no model of its own.
- `choose_model` goes to one live session, never to the settings, the queue, or another conversation. The
  journal says which model answers, and the window shows what the journal says.
- Starting a failed task again is a command of the user, `restart_task`. It keeps the worktree and gives
  the task a [new work phase](runtime.md#starting-a-failed-task-again).
- SQLite has a code for a failure of Nano. The bridge turns it into a sentence, `describe_failure`, which
  names the setting or the next step. A new code needs a sentence there.
- The queue starts only in a Git repository. Without worktrees Nano would edit the workspace itself.
- The bridge starts no Reviewer. It [accepts submissions](runtime.md#accepting-a-submission-without-a-review)
  itself, so the queue needs no repository graph. A review of every task costs more than it finds; the
  place for a review is the whole specification.
- A review of a specification starts only on a command of the user, at any time. The window advises to wait
  for the end of the work, and only [having nothing to compare](runtime.md#the-review-of-a-specification)
  prevents one. The bridge tells the session which milestones and tasks are still open. The session has no
  tool that writes or runs anything: its one proposal is a report, with a task or without.
- The checks are edited as the text of the `[checks]` table (`src/hq/bridge/checks.rs`). The bridge replaces
  the lines of that table and no others, so the rest of `ferrus.toml` keeps its comments and its order.
- A suggestion for the checks is one request without tools, not a session: it has no journal, no budget, and
  no draft. It asks for no reasoning, and asks again with the effort of the Supervisor when the server
  refuses that. Its answer must be a valid table and goes back to the window, which saves nothing by itself.
  The request has names of files and the beginning of known manifests and GitHub workflows, but no sources,
  no other hidden files, and nothing that Git ignores.
- `run_checks` runs the saved commands in the workspace of the user, on their command only. It holds the
  canonical approval lock, since an integration changes the same files and may take them back. The result is
  kept in memory, and moves no task.
- `fix_checks` makes an ordinary task of the queue, so the correction has a worktree, a diff, and an
  integration like any other work. The scheduler starts no other task before it ends. When it is complete the
  bridge runs the checks again. This is the only run that the user did not start directly.
- Comments are on a task, on a review, or on the files of the project: the `Subject` in `src/bridge/comments.rs`.
  All three have the same commands, and `src/comments.rs` keeps and quotes them. The user and the Supervisor
  write the same kind of comment, and it names its author.
- The bridge saves the comments on one subject whole (`src/hq/bridge/comments.rs`). On a task and on a review
  they refer to lines of the saved patch, which never changes, and the bridge quotes the lines from it. On a
  file they bring their first lines along, and `Comment::follow` finds these again when the file has changed.
- A comment records where it was sent, and the next task has only those that were not. A note is never sent
  until the user says so. A task with comments must be complete: until then its changes are not in the project.
- Comments become an ordinary task of the queue, or the start of a Supervisor session that answers them and
  proposes at most one task. That session is bound to a specification without milestones: the host sets the
  specification, and a task that claims a milestone goes back to Nano.
- The list of files is what Git tracks or would add. Without a repository there is none: Ferrus has no rules of
  its own for what to leave out.
- The user edits files of the workspace through the bridge (`src/nano/workspace/user.rs`), with the path
  rules of Nano: inside of the project, no links, nothing of Git or Ferrus. A save names the digest of what
  was read, and holds the canonical approval lock, since an integration may take the same files back.
- The changes "as they are now" are a diff from the tree the last run of the task started from, or from the
  base of the review, to a tree of the workspace. It is limited to the paths in the saved patch, computed on
  request, and stored nowhere.
- A conversation is archived with an empty file `archived` beside its journal, and deleted with its session
  directory. Its row in `runs` stays, and a run without a journal is not listed. The runs of tasks cannot
  be deleted this way: they are the record of their task.
- Usage is counted from the journals of Nano on request (`src/hq/bridge/usage.rs`,
  `src/nano/statistics.rs`), and is stored nowhere else. The totals are sums of what each model response
  reported, never the budget of a session, which starts with what the runs before it used. The shares are
  estimates: the reported input of a request, divided by the bytes of what it was made of.
- `git init` runs only after the user agrees, and never inside a repository. The window asks before it
  adds a folder; in an open project the bridge does it. Whether there is a repository is asked of Git,
  never of a model.
- A conversation that waits for the user takes no slot of the queue, which goes on beside it.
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
- `desktop/src/comments.rs` has the cards and the buttons of all comments. In changes they are annotations of
  that `Diff`. In a file they stand beside the editor, which can mark lines and has no room between them.
  One comment is written at a time.
- A page with a comment or a file that is not saved is kept when another one is opened (`desktop/src/held.rs`),
  and quitting asks first.
- A long text folds through `desktop/src/fold.rs`, which measures it when it is drawn. A page keeps what is
  open, and a text that is only a little longer than the excerpt is shown whole.
- A button that cannot be used has its reason in view where it is not obvious. A tooltip alone is not found.
- Text from a model, a tool, or a skill is drawn as text or Markdown and never run or fetched.
- `desktop/src/tour.rs` drives the real window without a display and saves pictures of it. Use it to
  look at a change; see [Development](../contributing/development.md#desktop).
