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

## Updates

- `ferrus desktop-update` looks for a release, with the check that HQ has (`src/update_check.rs`). The window has no
  HTTP client. The crate is published before the application is built, so a release counts only once the checksum of
  the application for this system is there. Its tag is `v` and the version.
- What a look has found is good for an hour, so that several windows and starts do not ask again. Only the user, in
  "About Ferrus", asks past that (`--fresh`).
- `desktop/src/update.rs` has the install script of its own version in it, and runs that. There is no second way to
  download, check, and unpack a release. The script puts it into `.ferrus-update` next to the application.
- The new `ferrus` has to run and to name its version before anything is replaced: a release can need a newer
  system.
- The window and its `ferrus` have to be of one version. So both change places with the new ones at once, and only
  when the window is about to end. Windows moves a program that runs, but not its folder, so there each file moves. If
  a move fails, those before it are taken back.
- GPUI opens the new application once this process has ended. That one deletes the old one in `.ferrus-previous`. On
  Windows a bridge that still [finishes an integration](#protocol) keeps its program there until a later start.

## Protocol

- One JSON object on each line: requests on stdin, events on stdout, diagnostics on stderr. A request
  has an ID, and exactly one `reply` event answers it.
- `hello` comes first and has the protocol version. The window refuses a version it does not know.
- Project state is sent whole when it changes. A transcript is sent once and then only what is new.
- A preview of streaming text may be dropped when the window falls behind. The journal is the
  conversation, as in HQ.
- Why the model server refused a request is not in the journal, which has only the kind of the failure. The
  session says it while it runs, the bridge keeps the last reason of each run in memory
  (`src/hq/bridge/sessions.rs`), and the conversation shows it behind the record that it belongs to.
- An answer too large for one line becomes an error answer, so nothing waits for it forever.
- The bridge handles one request after another, and its loop also has the scheduler. What the window reads to show a
  page (specifications, tasks, reviews) is answered beside the loop, in the order of the requests, so the last answer
  is the newest. A request that runs Git or reads many files must not hold up the loop.
- The patch of a task is for reading, not for applying: the bridge leaves out the contents of binary
  files and ends the patch at a whole line within `PATCH_BYTES`.
- A proposed specification, Outcome, or task is an entry of its conversation. A decision names the draft
  it is for, so one that arrives late cannot save another draft.
- Conversations have two slots: one for work, one for specifications and the tasks of milestones. A new
  conversation ends the live one in its slot, and the window tells the user before it does.
- When stdin closes, the bridge stops the agents it started, finishes an integration that has begun, and exits.
  After ten minutes it stops the checks of the integration and takes its changes back. The task stays in review,
  and is integrated after the next start. An orphaned bridge must not keep working, and must not leave changes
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
- The other settings of `ferrus.toml` in the window are changed one at a time (`src/hq/bridge/settings.rs`), so that
  the file keeps what the window does not show, and two changes in a row do not undo each other. Their ranges are in
  the protocol (`src/bridge/settings.rs`), and the bridge checks them. Only what has an effect with Nano is there: the
  window does not show `limits.wait_timeout_secs`, `agents`, or `hq`.
- A suggestion for the checks or for the message of a commit is one request without tools, not a session
  (`src/hq/bridge/proposal.rs`): it has no journal, no budget, and no draft. It asks for no reasoning, and asks
  again with the effort of the Supervisor when the server refuses that. An answer that cannot be used goes back
  to the model once. The text goes to the window, which saves nothing by itself.
  - For the checks the request has names of files and the beginning of known manifests and GitHub workflows, but
    no sources, no other hidden files, and nothing that Git ignores. The answer must be a valid table.
  - For a message it has the last messages and the changes of the chosen files, 32 KB at most. Each file gets the
    same share of that, so a lock file does not push the others out. The contents of files that hold secrets
    stay out.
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
- A comment that went into a task has its number there, and the task asks for an answer to each under that number.
  The bridge finds the answers in the submission of a complete task on request (`src/hq/bridge/replies.rs`), and
  stores nothing: the submission is free text, so it also reads the forms that models use by themselves, and
  falls back to the whole text. The submission of the MCP tools has no field for it, since only this kind of task
  has comments.
- Comments become an ordinary task of the queue, or the start of a Supervisor session that answers them and
  proposes at most one task. That session is bound to a specification without milestones: the host sets the
  specification, and a task that claims a milestone goes back to Nano.
- The list of files is what Git tracks or would add. Without a repository there is none: Ferrus has no rules of
  its own for what to leave out.
- The user edits files of the workspace through the bridge (`src/nano/workspace/user.rs`), with the path
  rules of Nano: inside of the project, no links, nothing of Git or Ferrus. A save names the digest of what
  was read, and holds the canonical approval lock, since an integration may take the same files back.
- The client for language servers is in the bridge (`src/lsp/`, `src/hq/bridge/code.rs`), so that it can serve
  Nano later. The window sends the text of the open editors and asks about places in it. It never sees the
  protocol of the server.
- A language server runs code of the project, so it is off until the user turns it on. The choice is
  machine-local, in `language-servers.toml` of the data directory, and is never read from the repository: a
  cloned project must not choose a program to run. For the same reason a look for the server runs outside of the
  project, and takes from `rust-toolchain.toml` only the name of a toolchain. Ferrus installs no server.
- A server that the user adds is a command and the files it takes, kept in the same file. It runs without a
  shell. What it does with an argument such as `--version` is not known, so a look for it only finds the program.
- A file has one server. One that is on comes first, and then one that the user has added. The bridge and the
  window choose alike (`LanguageServer::of` in `src/bridge/code.rs`).
- Most servers wait to be told which files have changed on the disk. The bridge compares the files that Git lists
  after a task and when the user opens or saves a file (`src/hq/bridge/code/watch.rs`). `rust-analyzer` watches
  by itself.
- One server process serves a language of a project. It starts with the first text of that language, and stops
  with the project or when it was idle for long. After repeated crashes it stays off until the user starts it.
  The bridge keeps the open texts, and gives them to the next process.
- A server knows one text for each file, but several editors may show it. The window counts them
  (`desktop/src/assist/texts.rs`): the last one closes the file, and an editor sends its text again when that of
  another one was sent since.
- A place in a text is a line and a number of Unicode characters, as the editor counts them. `src/lsp/wire.rs`
  translates for a server that counts in another unit.
- The places of a name come with their lines, from the open texts first and then from the disk, so that the
  window can list them without reading files. It opens a file outside of the project only for reading, and the
  bridge reads such a file only if a language server has named it.
- Completions are chosen in the bridge, which sends the best of them with the beginning of their documentation.
  The editor applies an item at once and cannot wait for more. So the bridge asks for the imports of an item
  before it lists it, of a limited number, and leaves out one whose import the server does not say in time. A
  server that says only the names at first is asked about each item it lists. An item without an answer is
  listed as it is, since nobody knows what is missing.
- Suggestions of a model go through the bridge too (`src/hq/bridge/suggestions.rs`), which has the settings and
  the key. The model is one of the providers of the project, and is read for each question, since the user may
  have changed it.
- The bridge sends text only from a file that Git tracks or would add, and asks Git each time. What Git ignores
  may be secret.
- A model that fills in the middle gets the marks it was taught in the prompt, by its name, since most servers
  do not take `suffix`. Ollama sets the marks itself, so it gets `suffix` first. A way that the server refuses
  gives place to the next one, and the bridge remembers what has worked until it ends. Any other model is asked
  in a chat, without reasoning if the server allows it.
- svir has no `/v1/completions`, so the bridge makes that one request with reqwest. Address, key, and the rules
  for HTTP are those of the [provider](../ferrus-nano/ferrus-nano-provider.md). The chat uses the client of Nano.
- One question is open at a time. The next one, or `stop_suggesting`, closes the connection, and the server stops.
  The bridge also stops reading when it has whole lines enough.
- A Cargo workspace is linked when one of its files is opened. A repository can have several, such as
  `desktop/` in this one, and reading all of them at the start would cost much memory.
- The changes "as they are now" are a diff from the tree the last run of the task started from, or from the
  base of the review, to a tree of the workspace. It is limited to the paths in the saved patch, computed on
  request, and stored nowhere.
- The Git history is read on request (`src/hq/bridge/git.rs`), and is stored nowhere. A list goes on from the
  commit it began with, so a new commit does not move it. The window names a commit by its whole ID, and the
  bridge takes nothing else: Git would read other text as an option. The project state has the commit that is
  checked out, which tells the window when to read again.
- What Git does for the user (`src/hq/bridge/git/work.rs`) runs beside the loop of the bridge, one thing at a time,
  and only after a command of the window. The project state has how far it is, and the reply comes at its end.
- A commit, the end of a pull, and a switch to another branch hold the approval lock of the project. An
  integration saves the index and puts it back, and takes its files back when the checks fail, so neither may
  happen in the middle of it. A fetch and a push change no files and need no lock.
- They also exclude a round of the scheduler and the [worktree that it begins](runtime.md#starting-an-executor), which
  gets the files of the project. That takes several commands of Git, and between them neither the files nor the commit
  may change. What the user asks of Git waits for it, up to a minute, and can be stopped.
- Git takes ignored files for ones that nobody needs, and writes over them when another commit has them. So a pull and a
  switch use `--no-overwrite-ignore`: `.env` is often ignored and has no other copy.
- The window asks before a switch while a task is under way. The work of a task is merged by content into the files
  that are there when it is accepted, whatever branch that is.
- A new branch follows nothing (`--no-track`). One that follows the branch it began from would show its distance to
  that one, and could not be pushed under its own name. A branch made for one of a server follows it.
- A commit that is checked out without a branch is left only when a branch, a tag, or a server has it
  (`src/hq/bridge/git/branches.rs`). Git would only print a warning that nobody sees.
- A new worktree (`src/hq/bridge/git/worktrees.rs`) is not made inside of another one, where Git would list it among
  the new files, nor where Ferrus keeps its data. When Git fails, the branch that was made for it is deleted.
- A worktree is removed without `--force`. The bridge refuses the main one, the one the project is in, one with a
  commit that nothing else has, and those of tasks: all that are in `worktrees/` of any project of the user,
  since each worktree can be a project. One whose project has such folders stays too, or nothing would remove them,
  and so does one with another worktree in it: when that is ignored, Git deletes it without a look.
- The window has the bridge check a removal before it asks the user, and then ends the bridge of a project in that
  folder and waits until it is gone (`desktop/src/app/worktrees.rs`). It looks for that project among the open ones,
  not in the list of worktrees, which can be older.
- A project is deleted by `ferrus projects delete` (`src/project/delete.rs`), not by its bridge, which would have to
  delete the database that it has open. The window asks the user, ends the bridge, and waits until it is gone
  (`desktop/src/app/close.rs`). The command refuses while the process of a run is alive, also one of HQ.
- Deleting takes what is in `~/.ferrus/projects/<project-id>/`, the worktrees and refs that Git has for it, and the
  `.ferrus` folder of the workspace when that names this project. What can be in the repository belongs to the user
  and stays. `project.toml` goes last, so a project that could not be deleted whole is still listed and can be
  deleted again.
- The project state can be read without `ferrus.toml`, since the branch that is checked out may not have it.
- The uncommitted files are compared through a copy of the index that also knows the new files
  (`src/hq/bridge/git/uncommitted.rs`). It writes nothing to the repository, and reads only the files that Git would
  read. The copy keeps the time of the index: with a later one Git misses a file that changed in the second of the
  last commit and has the same size. The window sends each file back with the size and time it was listed with, and
  the bridge refuses the commit when one is different: nobody commits what they have not seen.
- A commit is `git commit --only` with the paths in its input, so the rest of the index stays. New files are added
  to the index before it, and taken out again when it fails.
- A pull is a fetch and `git merge --ff-only`. Whatever `pull.rebase` or `merge.autostash` say, it neither merges,
  rebases, nor puts files aside. Stopping it waits until the files are whole. A push never forces, and does not
  follow `push.default=matching`, which would send other branches.
- Git runs in a session without a terminal (`configure_silent_command`), so that `ssh` cannot wait for an answer that
  nobody can give, and is told to end before it is killed, so that it removes its locks. Its own words are shown
  whole, without the credentials that an address can have.
- Git writes every patch with the same options (`PATCH_OPTIONS` in `src/hq/bridge/changes.rs`), since the settings
  of the user can change its form or start a program. It is stopped when a patch is longer than the window gets.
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
- A provider key belongs to one address. Both are in one file, so they change in one step. Another address
  without a key of its own drops the saved one.
- MCP servers of a project are machine-local, in `nano-mcp.toml` of its data directory. A repository
  cannot bring a server with it, since a stdio server is a program that runs as the user.
- A skill is untrusted text until the user has seen it. Installation names the digest of the version
  that was shown, downloads over HTTPS from public addresses only, and leaves out `scripts/` and
  binaries. A replaced or removed copy goes to the trash, not away.

## Providers

- A project has its providers, their keys, and the models of its roles in `models.sealed` of its data directory
  (`src/nano/accounts.rs`). The whole file is encrypted, whether a provider has a key or not: an address or a name
  can say as much as a key. The journals of the sessions name a provider only by its ID. The desktop application
  never writes `nano.toml`, which stays for the terminal.
- The file is sealed with AES-256-GCM (`src/nano/vault.rs`), with a new nonce each time. Its place is part of what
  is sealed, so a copy in another project does not open. One key serves all projects of the computer. It is in the
  Keychain on macOS (`src/nano/vault/macos.rs`), in the Secret Service on Linux (`linux.rs`), in the Credential
  Manager on Windows (`windows.rs`), and in an owner-only file elsewhere. That protects backups and copies of the
  files, and not against a program that runs as the user and may ask for the key.
- On macOS the keeper (`desktop/keeper`) has the key in a release, and not `ferrus`. The Keychain knows a program
  without a certificate of Apple by the hash of its code, so each release was another program to it, and "Always Allow"
  ended with each update. The keeper is a small program that is the same file in each release. It makes the key, or is
  allowed once to read the one of an earlier version.
- The keeper has to know by itself who asks. A release has a signature of its own over the hash of the code of `ferrus`
  (`Resources/ferrus.sig`), and the keeper has the public key for it. What it is told counts for nothing: the question
  is a Mach message (`src/nano/vault/mach.rs`), and the kernel stamps that with its sender. A process that has become
  another program since does not pass, so the keeper never looks at a process ID alone, and the key never goes through
  a pipe, whose other end anybody could have.
- It serves only a program with the hardened runtime, and has that itself: a library or a debugger of another program
  could read the key. `ferrus` never prints the key or a credential, whoever starts it, since any program can start a
  release. Older releases pass too, so a mistake there stays open to those who have a copy.
- The keeper never replaces a key: files are sealed with it. A refusal, or no answer, makes `ferrus` ask the Keychain
  itself, as every other build does.
- What this does not stop is a program that replaces the application, or shows a window that looks like it. Without
  System Integrity Protection, macOS lets a library into a program with the hardened runtime too.
- On Linux and Windows a keeper would not help. Their keyrings look at the user only, and any program of the user could
  ask them past it. It would have to be a service of another user.
- On Linux and Windows the key stays where it was made: a `vault.key` is used as long as it is there, and
  `vault.keyring` says that the keyring has it. Otherwise a session that cannot reach the keyring would make another
  key, which opens nothing. Only a session without a keyring gets a new `vault.key`.
- `FERRUS_VAULT_KEY_FILE` names a key file to use instead. The tests set it, so that they never touch the keyring
  of whoever runs them. A unit test has a fixed key.
- The keyring may ask the user, so the bridge reads the key away from its loop. What runs on every tick asks only
  whether the key is there already.
- Without `models.sealed` the bridge shows what `nano.toml` and `suggestions.toml` say, as one or two providers. It
  writes the file with the first change of the user, never before.
- A session gets the path of the file in place of `nano.toml`, and takes the address, key, and API of its model
  from it. When the user changes the model it reads the file again, so a session can change to a provider that was
  added after it started. A session that began with `nano.toml` stays with that server.
- The lists of models are kept in the file, since they say which API has a model and how long its answers may be. A
  provider that cannot be reached keeps the list it had.
- A sign-in with GitHub is the device flow. The bridge asks GitHub until the user is done or stops it, and only the
  bridge sees the token. `src/hq/bridge/provider/github.rs` uses documented addresses only, and none of the
  internal ones of the GitHub editors.
- Copilot has an address for each plan, and its list of models can differ from that of `api.githubcopilot.com`. With
  each list the bridge asks the GraphQL API of GitHub for `viewer.copilotEndpoints.api`, and keeps the address with
  the key it is for. Sessions use the same one. The token goes only to hosts of `githubcopilot.com`. The usual
  address is asked when GitHub names none, or when the one it names has never answered. One that has answered before
  and fails now is a problem to show: the usual one could replace the list with a shorter one.

## Drawing

- Colors and metrics are in `desktop/src/theme.rs`, and follow `ferrus-chat`. Views take them from there.
- The window records the page on screen in its history (`desktop/src/history.rs`) after any change. A view
  shows another page and does not report it. Each jump within the files is a stay of its own, with a number.
  The history keeps the number, and the page of files keeps where the cursor was when the user left.
- `desktop/assets/logo.svg` is the logo. `icon.png` is the same picture at 824 of 1024 pixels, the grid of
  macOS icons. `desktop/bundle-macos.sh` makes the icon of `Ferrus.app` from it, and outside of the bundle
  the program sets it at startup. Change both together.
- Changes are drawn by `desktop/src/patch.rs`, those of a task as well as those of a commit. It uses the `Diff`
  of gpui-component, which draws only visible rows and highlights in the background. A patch it cannot read is
  shown as plain text, never hidden.
- Each step of an animation draws the whole window again, and the dot of the queue moves for hours. So it has ten steps
  a second, in step with the other dots (`ui::pulse`), and not one for each frame of the display.
- `desktop/src/comments.rs` has the cards and the buttons of all comments. In changes they are annotations of
  that `Diff`. In a file they stand beside the editor, which can mark lines and has no room between them.
  One comment is written at a time.
- `desktop/src/assist.rs` draws what a language server says about a file. Problems move along with the text
  while it changes, since a server does not repeat those that stay the same, and one that a change cuts into
  goes. What is wrong and what the name is share one popover: two would cover each other.
- The editor asks for completions with each letter. The window answers at once from the last list, by the rule
  the bridge has (`fit` in `src/bridge/code.rs`), and replaces it when the server has answered, but not while the
  user is choosing from it.
- A suggestion is drawn by the editor, which asks after each typed letter and drops the question with the next
  key. `desktop/src/assist/suggestions.rs` waits for a pause, keeps what the user has not written yet, and
  inserts it. The editor covers the rest of the line, so what is drawn has that rest too, and what is inserted
  does not. The editor does not ask after Enter, or after a suggestion was taken, so the window makes it ask.
- Only the window knows of all open projects. So it decides that suggestions wait while Nano works at the same
  server, and the bridge says whether it is the same.
- New lines are indented as the others of the file (`desktop/src/indent.rs`). What a model suggests would not fit
  otherwise.
- The open files are tabs in a `DockArea` of gpui-component (`desktop/src/files/tabs.rs`), which draws them, moves
  them, and splits the page. It uses only the center of the area. The area would close a tab without a question, so
  its own button for that is off, and the tab has one that asks.
- A file has one tab: an editor cannot be drawn twice, and two editors would have two texts. A file that is not on
  screen is read again when its tab comes to the front.
- A task or a review with a comment that is not sent is kept when another one is opened (`desktop/src/held.rs`), and
  so are all tabs. Quitting asks first.
- The Edit menu has the actions of the input fields themselves, so the one with the focus gets them. Only macOS shows
  the menus. What is in no other place, such as "About Ferrus", needs a button on the other systems.
- A long text folds through `desktop/src/fold.rs`, which measures it when it is drawn. A page keeps what is
  open, and a text that is only a little longer than the excerpt is shown whole.
- A button that cannot be used has its reason in view where it is not obvious. A tooltip alone is not found.
- Text from a model, a tool, or a skill is drawn as text or Markdown and never run or fetched.
- Linux has no dialog for a question, and the one of GPUI cuts off long text, so `desktop/src/question.rs` draws
  it. A Linux desktop may also have no dialog for folders: `ui::choose_folder` gives the reason, and the window
  shows it.
- On Wayland, and where the window manager draws no frame, `TitleBar` draws the buttons of the window. Its close
  button goes through `Desktop::may_close`, as the others do.
- The size of the window is the only thing that the window saves itself (`desktop/src/app/size.rs`). It does so when
  the size has stayed the same for a moment, since the system can end the application without a word. Where the
  window was is not saved: Wayland does not tell.
- `dev.ferrus.Ferrus` is the `app_id` of the window, and the name of the `.desktop` file that `install.sh` writes. A
  Linux desktop finds the icon of the window by it.
- `desktop/src/tour.rs` drives the real window without a display and saves pictures of it. Use it to
  look at a change; see [Development](../contributing/development.md#desktop).
