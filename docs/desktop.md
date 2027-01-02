# Desktop application

A window over your Ferrus projects: pick one on the left, talk to Nano about it, write and archive
specifications, and queue tasks that Nano implements. The application is experimental, and works with
[Nano](ferrus-nano/ferrus-nano-launch.md) only. External agents stay in [HQ](cli-and-runtime.md).

## Install

On Linux, and on a Mac with Apple Silicon:

```sh
curl -fsSL https://ferrus.dev/cli/install.sh | sh -s -- --components desktop
```

On Windows:

```powershell
& ([scriptblock]::Create((iwr https://ferrus.dev/cli/install.ps1 -useb).Content)) -Components desktop
```

[Installation](installation.md#desktop-application) says where it goes. Then add a [project](#projects), and choose
a model in its [settings](#settings).

### Updates

When there is a newer release, the sidebar offers it. "Update" downloads and checks it while you go on working, and
then Ferrus closes and opens again with the new version. If Nano is working, or you have text that is not saved or
sent, it asks first. With "Later" the button becomes "Restart", for when it suits you. If you quit instead, the
release is offered again at the next start.

- Ferrus asks crates.io and GitHub for releases when it starts, and every four hours.
- **About Ferrus** shows the version you have and looks for a newer one at once, with "Check for updates". It is in
  the Ferrus menu on macOS, and behind the "i" button at the top left on Linux and Windows.
- It updates only an application that the install script has put in its place, or a `Ferrus.app`. What you run with
  Cargo is yours to build.
- If the download fails, or the new version does not run on your computer, the present one stays and the window says
  why.

### Build from source

On macOS, build `Ferrus.app` and open it, or move it to Applications:

```sh
desktop/bundle-macos.sh
open desktop/target/Ferrus.app
```

It contains the window and the `ferrus` it starts for each project, and does not touch an installed one.
It is not notarized. The script signs it with your Apple Development certificate if you have one, which spares you
[a question of the Keychain](#settings) after each build:

1. Add your Apple ID to the accounts in the settings of Xcode. A free one will do.
2. Choose "Manage Certificates..." there, and add an "Apple Development" certificate.
3. `security find-identity -v -p codesigning` lists it. If it does not, the certificate of Apple between yours and
   the root is missing: install "Worldwide Developer Relations - G3" from
   [Apple](https://www.apple.com/certificateauthority/).

On Linux, `desktop/bundle-linux.sh` builds a folder in `desktop/target` with the same two programs, and
`bin/ferrus-desktop` in it opens the window. On Windows, `desktop/bundle-windows.ps1` does the same, with
`ferrus-desktop.exe`. The [development notes](contributing/development.md#desktop) say what a build needs.

Without the bundle, the window needs a `ferrus` built with the `bridge` feature:

```sh
cargo install --path . --locked --features bridge
cargo run --manifest-path desktop/Cargo.toml --release
```

`ferrus` is looked for in `FERRUS_BIN`, next to the application, on the `PATH` of your shell, and
in the usual install directories. An older one, or one without the feature, is reported in the window.

The application is developed on macOS, and tested there and on Linux, with Wayland and X11. On Windows only the
automatic tests run so far.

## Projects

The left panel lists the projects registered on this computer. A project opens with its specifications.
"Add a project" takes a folder, and offers to set up what it lacks: `ferrus init` where Ferrus does not
know it yet, and `git init` where it is not in a Git repository. You can go on without Git, and the page
with the tasks then offers it again.

Opening a project only reads it. Nothing calls a model until you send a message or turn on the queue.
The page of a conversation and the settings only ask the server for its list of models.
Projects stay connected after you switch to another one, and a dot marks those where Nano is working.

"Delete..." in the menu of a project removes it from Ferrus for good. The menu is behind the "..." button, which
appears under the pointer. The window asks first, since this cannot be undone.

- What goes is what Ferrus keeps about the project: its chats, tasks, reviews, comments, and settings, with the keys
  of its model providers, and the work of tasks that is not in the project yet.
- The folder stays, with your files and their history in Git. So do the specifications, the skills for agents, and
  `ferrus.toml`. You can add the folder again later, and it starts without the old chats and tasks.
- A project where Nano is working, or where text of yours is not saved or sent, stays until that is done. The window
  only knows what is open in it: end a `ferrus` that runs there in a terminal yourself.

## Getting around

The window opens with the size it had last time, and maximized or in full screen if it was.

The buttons at the top left hide the sidebar and go back and forward through the pages you visited, over
all open projects. The View menu has the same commands. On macOS the Edit menu has those for text, such as Undo,
Copy, and Find. They work in every field, and the usual keys do the same on each system.

| Action | macOS | Linux and Windows |
|---|---|---|
| Show or hide the sidebar | Cmd+B | Ctrl+B |
| Back, forward | Cmd+[, Cmd+] | Alt+Left, Alt+Right |
| New chat | Cmd+N | Ctrl+N |
| [Split](#files) the files, close a file | Cmd+\\, Cmd+W | Ctrl+\\, Ctrl+W |
| Go to the [definition](#definitions-and-uses) of a name | F12, or Cmd and a click | F12, or Ctrl and a click |
| Find all uses of a name | Shift+F12 | Shift+F12 |
| [Suggest names](#completions) at the cursor | Ctrl+Space, or Option+Esc | Ctrl+Space |
| Quit | Cmd+Q | Ctrl+Q |

## Chats

A chat is a [direct conversation](ferrus-nano/ferrus-nano-interactive.md) in the canonical workspace:
Nano reads and edits your files, not a worktree. A project has one live chat. Starting another ends
it, and ended chats stay readable. The stop button ends the chat as well, as `/cancel` does in HQ.

The sidebar lists the conversations of a project, the ones about specifications included. The "..." button
of a line, which appears under the pointer, has two ways to clear the list:

- **Archive** moves the conversation under "Archived chats" at the end of the list. It stays readable, still
  counts in the [usage](#usage), and can be moved back. A live one ends first, after a question.
- **Delete** removes it from this computer for good, after a question. What Nano did in your files stays. The
  usage of a specification then no longer counts its deleted conversations.

The runs of tasks are not in this list, and stay with their tasks.

### Choosing the model

The model and its reasoning effort are under the input of every conversation, the ones about
specifications included. A new conversation starts with what [Settings](#settings) say for its role.

- A choice is for that conversation only. The settings, the queue, and other conversations keep theirs,
  and the next conversation starts from the settings again.
- It can be changed while Nano works: the response that is being written is finished by the model that
  started it, and the next request goes to the new one.
- The list has the models of all your [providers](#settings), each under the name of its provider. A
  conversation can go from one provider to another. The new model gets the whole conversation, but not what
  the last one was thinking.
- An ended conversation, and each run of a task, shows the model it used last.

## Specifications

The page lists the specifications in the spec directory of the project, and below them the archive.
An archived one is marked with the date, and is shown as it was archived, with its Outcome. Open a
specification to see its milestones and tasks, what it [used](#usage), and its text. A long text shows its
beginning, and "Read more..." opens the rest, here and on the page of a task.

There are two ways to write one. Both save a new file in the spec directory and select it, and neither
replaces a specification you have.

**Write by hand** opens an editor with the outline from `.ferrus/SPEC_TEMPLATE.md`, and a preview.

- Saving checks what tasks need: a title, and milestones that each have a title and an ID of its own. It
  says what is missing.
- An unsaved text stays while you look at other pages, and the application asks before it quits. It is
  not kept after that.

**Write with Nano** starts a conversation in which Nano reads the project, asks what is unclear, and
proposes a draft. It cannot edit files or run commands there.

- Nothing is written until you press "Save specification". Words in the conversation do not save it.
- To change the draft, write what should be different. Nano then proposes another one.
- Saving ends the conversation, which stays readable.
- A project has one live conversation about specifications, beside its live chat.

**Archive** on the page of a specification closes it once its milestones are done and its tasks are
finished. Until then the button is off, and its tooltip says what is missing. Nano reads what the tasks
delivered and proposes the Outcome section. Nothing is archived until you press "Archive specification",
and a message asks for another text, as with a draft. If another specification is the current one, it
stays current.

### Reviewing the whole change

**Review** on the page of a specification has the Supervisor read everything its finished tasks changed.
It costs one session and is optional: nothing waits for it, not even the archive.

It is best once all milestones and tasks are done, and until then a hint beside the button says so. You
can ask for one earlier, as soon as a task has changed the project. Nano is then told what is still to
come, so that it judges the part that is there and does not report the rest as missing.

- Nano gets one diff, from your project before the first task to your project now. It has only the files
  that the tasks changed, in their present state. Lock files, binary files, and very long changes are
  listed without their text.
- It looks for what no single task shows, such as parts that do not fit together or a requirement nobody
  met, and for bugs and missing tests. It cannot run anything, and says what it could not verify.
- It proposes a report, comments on single lines and, if something must be corrected, one task for all of
  it. Nothing is saved or queued until you approve, and a message asks for another text, as with a draft.
- Once the correcting task is done, "Review again" reads the whole change anew, with the last report and
  its comments beside it.

The page of the specification lists all its reviews, the last one first. Each opens with its report and the
whole change as it was reviewed, with the comments of the Supervisor at their lines. You can look at it while
Nano corrects, and at any time later: it stays when the conversation is deleted and when the specification is
archived. Reviews from before this was kept have only their report.

- The comments that the task corrects are marked as sent and lead to it. A "note" is only for you to know.
  "Ask for it" puts it with your own comments, to be sent.
- You can [comment](#commenting-on-changes) there yourself, and see the files [as they are
  now](#editing-files) and edit them.
- A comment is found by the text of its line, since models miscount. If the change does not show that line,
  the comment is at the nearest one and names the number. A comment on a file that did not change is in the
  report.

Ferrus keeps the state before the first task from the moment that task is integrated. For older work it
takes the state the first task started from, as long as Git still has it. When a review is not possible, the
reason stands beside the button. Archiving forgets the kept state and keeps the report.

### Starting milestones

A milestone whose dependencies are done has a "Start" button, on the page of its specification and,
for the current specification, on the page with the tasks. "Start all" takes every milestone that is
ready. This is `/run` of HQ, for any specification that is not archived.

- Nano reads the specification and proposes one task for each milestone. Nothing is queued until you
  approve it, and a message asks for another text, as with a draft.
- "Add and start" also turns the queue on. "Add to the queue" leaves it as it is.
- Once the task is integrated, its milestone is done, and those that depend on it can start.
- Tasks of the specification that are for no milestone, such as a correction after a review or failed checks,
  stand below a line, under the milestones.
- A milestone with a task shows how the task is, and a click on the line opens it. After a failed task,
  "New task" writes another one. To go on with the failed one, start it again on [its page](#tasks).
- Preparing tasks uses the live conversation about specifications: starting ends another one, after a
  question.

## Tasks

The page has the milestones of the current specification with their tasks in one list, and below it the
tasks that belong to no specification or to another one.

Describe a task and add it to the queue. While the queue is on, Nano works on each task in its own
worktree, runs the configured checks, and submits. Ferrus then merges the changes into your working copy
and runs the checks there. A question from Nano appears above the queue.

Nobody reviews a single task: the checks decide, and you can look at the changes of each. A review is
for the [whole specification](#reviewing-the-whole-change). Without checks nothing tests the work, and the
window says so and leads to [their place in Settings](#settings). HQ still has a Supervisor review every
submission.

- A task starts from your files as they are then, with the work of all tasks that ended before it. While
  Ferrus merges one, the next waits.
- Nano works on one task at a time, or on several if you [set it so](#settings).
- If the changes conflict with your files, or the checks fail there, your files stay as they were and the
  task goes back to Nano with the report, up to `limits.max_review_cycles` times. Nano then has your
  present files in its copy, and merges its work with them.
- If Ferrus itself cannot take the changes over, the task fails and says why. The work stays in its
  worktree.
- If Ferrus cannot copy your files for a task, or cannot start Nano on it, it tries three times while other
  tasks go on. Then the task fails with what Git said, for example the file that it cannot read, and you can
  [start it again](#failed-tasks-and-conditions).
- Build output does not become part of a task. Nano adds a directory that Git does not ignore to the
  `.gitignore` of the project, which you see among the changes, when it is marked as a cache (as the
  `target` of Cargo is), a Python virtual environment, `node_modules`, or `__pycache__`. Such directories
  in your own files are not copied into worktrees.

**Run checks** on the page of a specification runs the same commands in your own files, as they are now.
It changes no task. The page shows whether they passed, and the end of the output of those that did not.
While Ferrus integrates a task, the run waits for it, and an integration waits for the run.

**Fix** beside a failed result gives the report to Nano as a task of this specification, and turns the queue
on. No other task starts until this one ends, since it would begin from the same broken files. Once the
correction is in your files, the checks run again and the result is replaced. If the task fails, the page
leads to it. Nano is told not to change the checks, and not to weaken a test or a lint.

Open a task to see its text, its runs, the submission, why it came back, and the files it changed. A click on
a file opens the changes there, in one column or side by side. They come from the patch Ferrus saved
with the submission, so a task without one has no list of files. Of a very long patch, the window shows
the first 4 MiB and says so.

### Commenting on changes

In the changes of a task or of a review, click "+" beside a line to comment on it. Drag over the line numbers
first to comment on several. Comments are saved, so you can go on after a restart. The arrows beside their
number lead from one to the next. Two buttons below the changes send them, for a task once it is done:

- **Send to Nano** makes one task of all comments that were not sent yet, with the lines they are about, and
  turns the queue on. Nano does what they ask, or says why not, and answers questions.
- **Ask the Supervisor** starts a conversation in which Nano reads the code and answers what you ask. If the
  comments want something changed, it proposes the task, and nothing is queued until you approve it. It costs
  one session.

Either task belongs to the specification of what you commented on, unless that one is archived. A sent
comment stays at its lines, and leads to the task or the conversation. "Write again" makes it a new one. Comments
and answers have the date and time when they were written.

A comment sent to Nano shows how far its task is, and then the answer of Nano below it:

- What the task changed is in your files by then, and an open file shows it at once. Nano works in a copy of the
  project, and Ferrus takes the changes over when the checks pass. Text you have not saved stays as it is.
- The button below the answer, such as "t-005 changed main.rs", opens the changes of the whole task, which may
  have done what other comments ask as well.
- Tasks from before numbered answers, or a model that does not number them, can have one answer to all comments.
  Then each shows all of it, and says so.
- The answers of the Supervisor are in the conversation.

### Editing files

**Edit** at a file of a finished task or of a review opens that file of your project as it is now, near the
lines you were looking at. Save it with the button or with Cmd+S (Ctrl+S). Any other file is on the page
[Files](#files).

- "As submitted" (for a review, "As reviewed") shows what was handed over, and never changes. "As it is now"
  compares the same files of your project with how they were before the work, so your edits and later tasks
  are in it. This works as long as Git still has the files from before the work.
- A file that something else changed after you opened it is not overwritten. While Ferrus integrates a task
  or runs the checks in your files, saving waits a moment and then asks you to try again.
- Nothing checks your edits by itself. "Run checks" on the page of the specification does.
- Text you have not saved stays while you look at other pages, and the application asks before it quits.
- UTF-8 text up to 1 MiB can be edited. Deleted and binary files cannot.

### Files

**Files** in the sidebar has the files of the project that Git does not ignore, as a tree and by their names.
A file opens in an editor with highlighting and a search (Cmd+F, Ctrl+F), under the rules of [editing
files](#editing-files). Tab and new lines indent as the file does. The page follows the work: when a task has
changed the project, the tree and the open files are read again, but never over text you have not saved.

Each file that you open gets a tab. Drag a tab to another place, into other tabs, or to an edge of the page, where
it gets a part of the page for itself. "Split Right" and "Split Down" do the same, in the View menu on macOS and in
the menu of a tab, behind "..." or the right mouse button. Drag the line between two parts to make one larger.

- A file has one tab, so it cannot be in two parts at once. Choosing it in the tree goes to where it is open.
- A tab alone in its part of the page cannot be split off. Open another file beside it first.
- A dot in a tab marks text that is not saved. Closing such a tab asks whether to save it.
- Tabs stay while you look at other pages, but not after you quit.

To comment, put the cursor on a line or choose several, and press "Comment on line". The comments stand
beside the text, or below it where the page is narrow, and stay at their lines while the file changes. If the
lines themselves were rewritten, the comment says so and keeps its old number. You can comment on several files,
and send all of it together:

- **Ask the Supervisor** to have something explained or discussed. A task comes out of it only if you want
  something changed.
- **Send to Nano** to have it done. The [answer](#commenting-on-changes) comes below the comment.

Below the tree is a list of the files with comments. Comments that were sent stay until you delete them.

### Errors and hints

The editor can underline errors and warnings, and explain the name under the pointer: its type, its signature,
and its documentation. This needs a language server, a program for the language of the file. Ferrus knows one
for Rust, Go, TypeScript and JavaScript, and Python, and you can [add others](#settings). Each is off until you
turn it on for the project. "Show errors and hints..." above a file leads to the settings for it.

- The count above the file, such as "1 error", goes to the next problem. Point at an underlined place to read
  what is wrong there.
- The server sees the text as you write it. For Rust, some errors and most warnings come from `cargo check`,
  which runs after you save.
- It starts with the first file of its language, and may read the whole project first. The bar above the file
  says what it is doing.
- It learns what a task or another program has changed when the task is complete, or when you open or save a
  file. After you install packages, turn it off and on again.
- For Rust, "Not in any crate" means that there is no help for this file. If it is behind a Cargo feature, turn
  on all features in the settings.

### Definitions and uses

The same program knows where a name is defined and used. Hold Cmd (Ctrl on Linux and Windows) and click a name,
or put the cursor on it and press F12, to go to its definition. Shift+F12 lists its uses below the file, and a
click on one goes there. The menu of the right mouse button has both.

- Back and Forward return to the place you came from, also within one file. Text you have not saved stays.
- At a definition, "Go to Definition" lists the uses instead: you are there already.
- A definition in a library or in the standard library opens too. Such a file can be read and followed further,
  but not edited or commented on.
- A name can have several definitions. They are listed like uses. A list has at most 1000 places.

### Completions

While you write a name, the same program suggests how it may go on. The list opens after the first letter, and
after `.` and `::`. Beside it, or below it when there is no room, is the documentation of the chosen item: its
type, and the beginning of the text about it. Point at the name later to read all of it.

- Up and Down choose, Enter or Tab takes the item, and Esc closes the list. When you have written the first item
  already, Enter begins a new line.
- A name is also found by the starts of its words: `hm` finds `HashMap`.
- An item that shows an import, such as `use ...`, adds it to the top of the file. One undo takes back both.
- Only the name is inserted, without brackets and arguments.
- Ctrl+Space opens the list anywhere, also before the first letter.

### Suggestions

A model can write ahead of you: the rest of a line, or a few lines, in gray at the cursor. This is off until you
turn it on in the [settings](#settings) and choose a model for it. It works in any file of the project, also
without a language server.

- Tab takes the suggestion, and one undo takes it back. Esc hides it. If you write the same letters yourself, the
  rest of it stays; any other key drops it, and ends a request that is still running.
- One appears when you pause for a moment at the end of a line, or before closing brackets. While the list of
  [names](#completions) is open there is none, and Tab belongs to the list.
- The model gets the text around the cursor, 6 KB before it and 2 KB after it at most, with what you have not
  saved. A chat model also gets the path of the file. Nothing is sent from a file that Git ignores, from one
  outside of the project, or without a Git repository.
- If the model is on a server that Nano uses too, suggestions wait while Nano works in any open project, since
  both would become slower. The bar above the file says so. A service such as Anthropic does not make them wait.
- "Suggestions failed" above the file has the reason when you point at it, and leads to the settings. The
  server is asked again after half a minute.

### Failed tasks and conditions

When a model server refuses a request, the conversation or the run shows what the server said. Ferrus stores
no such text, so after the project was closed only the kind of the failure is left.

A failed task says why it failed. "Start again" queues it once more, and turns the queue on: Nano goes on
from the files it left, with the report if it came back, and with fresh limits. Clear the
cause first, for example a limit in Settings. A task cannot start again while another one works on the
same milestone.

- The [repository graph](cli-and-runtime.md#repository-graph-and-project-memory) helps Nano to find code.
  Tasks run without it. When it is off, the window offers to turn it on in `ferrus.toml`.
- Tasks need a Git repository, with or without commits, since each has a worktree. In a folder that is in
  none, the queue does not start, and the window offers to run `git init`.
- The queue is off each time a project is opened. The agents registered for HQ are not changed.
- Closing the window stops the agents it started, after a question if any is working. Unfinished
  tasks stay in the queue.

## Git

**Git** in the sidebar has the commits of the current branch, the newest first, each with its author, date, and
the branches and tags that are there. A click on one shows its whole message and what it changed. The history of a
folder inside of a repository is that of the whole repository.

- Above the list is the branch, and how far it is from the branch of the server that it follows. This is what Git
  learned when it asked the server last. "not pushed" marks the commits that are missing there.
- A merge shows what it brought to its branch: the changes since its first parent.
- What you do in a terminal appears here when you come back to the window. The button with the two arrows reads
  everything again.

### Commit

"Changes that are not committed" leads to the files that differ from the last commit, new ones included, with
their changes beside them. All are chosen at first. Take out those that are not for this commit, write a message,
and press "Commit".

- "Suggest" has the model of the Supervisor write the message, in one short request with reasoning off. It gets the
  names of the chosen files, what changed in them, and your last five messages, whose language and form it follows.
  - If you have begun a message, it goes on from there: `fix(store):` is enough to say what you want.
  - The message replaces the text in the field, and nothing is committed until you do it.
  - Of many changes it gets the first lines of each file. Of files that hold secrets, such as `.env`, `*.pem`, and
    `*.key`, it gets only the names.
- The chosen files are committed as they are on the disk, whole. What you have staged in a terminal does not matter,
  and stays staged when you leave it out here.
- A file that has changed since the page showed it is not committed. The page shows it anew, and you decide again.
- The hooks of the repository run as they do in a terminal. When one refuses, its words are shown.

### Fetch, pull, and push

Ferrus asks the server only when you press one of these buttons.

- **Fetch** learns what is new there. Your files stay as they are.
- **Pull** fetches, and brings your branch and files to where the server is. It does not merge: when both sides have
  commits of their own it says so and changes nothing, and you merge or rebase in a terminal. Neither does it
  touch a file that you have changed or that Git ignores, such as `.env`: when the server has another version of it,
  commit yours or move it away first.
- **Push** sends the commits of the current branch, and of no other. A new branch gets a branch of the same name
  on the server. Ferrus never forces a push.

Git uses the sign-in that it has: an SSH key of your agent, or its credential helper. Ferrus never asks for a
password. When the server does not accept you, fetch once in a terminal.

### Branches

"Branches" lists those of the repository, the last changed first, and below them those of the server that you do
not have yet. The list of the server is as old as the last fetch.

- **Switch** checks a branch out. For one of the server it makes a branch here that follows it. A branch that
  another worktree has checked out cannot be used here, and its row says where it is.
- **Create and switch** makes a new branch. It begins where you are now, or at the branch whose "New from it" you
  pressed. It follows nothing until you push it, which gives it a branch of its own name on the server.
- Files that you have not committed come along. When the other branch has another version of one of them, or of a file
  that Git ignores, Git says so and nothing changes.
- When Nano has begun a task, the window asks first. The task goes on with the files it began with, and its changes come
  to the branch that is checked out when it is done.
- A branch without `ferrus.toml` can be looked at and changed, but Nano cannot work on tasks there.

### Worktrees

A worktree is another folder of the same repository, with another branch checked out. "Worktrees" lists them, and
makes a new one, so that you can work on two branches at once.

- **Create** takes the name of a branch. One that exists is checked out in the new folder, and one of the server
  gets a branch here that follows it. Any other name makes a new branch, which begins where you are now or, when
  Git knows it, at the main branch of the server. A branch can only be in one worktree.
- The folder is beside the main one, as `<repository>-<branch>`, unless you choose another place. Files that Git
  ignores, such as `.env`, are not in it.
- **Open** has the folder as a project of its own in the sidebar, after the same question as
  "Add a project". Its tasks, chats, and model servers are its own as well: add a server in its settings first.
- **Remove** deletes the folder, also what Git ignores in it, and leaves the branch. The window asks first. A folder
  with something that is not committed stays, and so does one whose project is at work or has text of yours
  that is not saved. The window only knows the projects that are open in it: end a `ferrus` that runs there in a
  terminal yourself.
- **Forget** is for a folder that was deleted or moved in another way. Git takes it out of its list.
- The folders in which Nano works on tasks are listed too, without buttons. Ferrus removes them itself.
- A worktree that was locked in a terminal can be opened, and has to be unlocked there before it can go.

### One thing at a time

"Stop" ends what Git is doing, except while it is changing your files, which takes a moment. A commit, a pull, or
another branch has to wait while Ferrus integrates a task, runs the checks in your files, or copies them for a new
task. New tasks wait for Git as well. Tasks that run in their own worktrees are not disturbed.

## Usage

The page of a task and the page of a specification show what Nano used: input and output tokens,
requests, tool calls, the largest request, and the time the model and the tools took. A specification
counts its tasks and the conversations that wrote, prepared, reviewed, and archived it.

"Where it went..." opens the details:

- What filled the requests: the descriptions of the tools, the instructions of Nano, the task, the answers
  of the model, its reasoning, and the results of each tool. Every request sends the whole history again,
  so the same text counts many times, until Nano takes [old results](ferrus-nano/ferrus-nano-compaction.md#old-results)
  out. A server reports only the sum, and the window divides it by the length of the text.
- Each run of the task, or each part of the work on the specification.

Some numbers depend on the server and the settings:

- The share that came from the cache, and the share of reasoning, appear when the server reports them.
- When the server leaves out its token counts, high estimates of Nano stand for them, and the page says so.
- The largest request is compared with the context window only when `context_tokens` is set in the
  [provider file](ferrus-nano/ferrus-nano-provider.md).
- Failed requests, answers with nothing in them, and runs without a journal of Nano are named, since the
  totals hide them.

## Settings

**Models.** Where this project has its models from, and which of them does what.

*Providers* are the accounts and servers with models. A project can have several, also of the same kind:

| Kind | What it needs | Notes |
|---|---|---|
| GitHub Copilot | A GitHub account with a Copilot subscription | [See below](#github-copilot) |
| Anthropic | An API key from the Claude Console | A Claude subscription cannot be used |
| OpenAI | An API key | A ChatGPT subscription cannot be used |
| Model server | An address, and a key if the server asks for one | Any OpenAI-compatible one, such as LM Studio or oMLX |

- Providers belong to one project. Another project has its own.
- Everything about them is stored encrypted: addresses, keys, and the lists of models. Where the key for that is
  depends on the system:
  - macOS: in your Keychain, under "Ferrus". Only `ferrus-keeper` in the application reads it there, and gives it to
    Ferrus and to no other program. If the key is from an earlier version, macOS asks once whether that may read it;
    choose "Always Allow". "Allow" is for one time only. An update does not ask again. An application that you have
    built yourself has no keeper: macOS asks after each build, unless you
    [build it with a certificate](#build-from-source).
  - Linux: in the keyring of your desktop, such as that of GNOME or KDE. If it is locked, the desktop asks for its
    password. Without a keyring, or with a key from an earlier version, it is in the file below.
  - Windows: in the Credential Manager, or in the file below if it has a key from an earlier version.
  - Elsewhere: in `~/.ferrus/vault.key`, readable only by you.
- The window shows that there is a key, never the key itself. A key is for one address: saving another address
  without a new key removes it.
- The lists of models come from the providers when you open the page. The button at the top asks again. A provider
  that does not answer says why, and keeps the list it had.
- A provider whose model is in use cannot be removed until you choose another model.
- Until you change something here, a project has the server of
  [`~/.ferrus/nano.toml`](ferrus-nano/ferrus-nano-provider.md), which the terminal uses. The first change gives the
  project settings of its own. That file stays as it is.

*Models of Nano* are for the two roles:

- The Executor works on tasks and answers in chats. The Supervisor writes specifications and tasks with
  you, reviews, archives, and answers the questions of the Executor. It uses the model of the Executor
  until you choose another one, which can be from another provider.
- A model that a server does not list can be entered by its ID.
- The reasoning levels are those the provider names for the model, or all of them if it names none.
- Saved models are for what starts afterwards. A live conversation keeps the one it has.
- A session has no limit of time, tokens, or requests unless you set one. The time Nano waits for you
  counts, and so does the history, which every request sends again. For a provider that costs money, set a
  limit. A task that reaches one fails, and can be started again. The [other limits of a
  session](ferrus-nano/ferrus-nano-sessions.md#budgets) stay.

*Suggestions in the editor* have a model of their own, which [writes ahead of you](#suggestions):

- It answers while you write, so it has to be small and fast. Best is a model for code that fills in the middle,
  such as Qwen2.5-Coder with 1.5 or 3 billion parameters, on a model server.
- "By its name" recognizes Qwen Coder, CodeQwen, StarCoder, Code Llama, DeepSeek Coder, Codestral, and CodeGemma,
  and asks any other one as a chat model. That is slower and less reliable. "Fills in the middle" is for a model
  with another name. It needs a server that takes `suffix` in `/v1/completions`, as Ollama does. The services
  are always asked as chat models.
- "Try it" has the model complete a short example, and shows the answer and how long it took. It saves nothing.

**Tasks.** How Nano works on the tasks of this project, and where its specifications are. All of it is in
`ferrus.toml`. Change a number with its buttons or write another one. It is saved by itself, in its place in the
file, and counts for what starts after that.

| Setting | In `ferrus.toml` | At first | Range |
|---|---|---|---|
| Tasks at the same time | `limits.max_parallel_tasks` | 1 | 1 to 16 |
| Failed checks in a row, with which a task fails | `limits.max_check_retries` | 20 | 1 to 100 |
| Returns to Nano, with which a task fails | `limits.max_review_cycles` | 3 | 1 to 100 |
| Starts of Nano without getting to the end of a task | `limits.max_executor_dispatches` | 6 | 0 to 100, 0 is no limit |
| Lines of a failed check that Nano reads | `limits.max_feedback_lines` | 30 | 1 to 200 |
| Seconds to wait after a crash | `lease.ttl_secs` | 90 | 30 to 3600 |
| Folder of the specifications | `spec.directory` | `docs/specs` | In the project |

- Several at a time are faster only if the model server answers several requests at once. Otherwise the tasks
  wait for each other, and Nano waits longer for an answer before it gives up.
- Tasks that change the same places take longer. The one that ends last goes back to Nano, which merges
  them.
- "Start all" on a specification starts only milestones that do not depend on each other. For tasks that you
  write yourself, keep to one at a time if they do.
- Another folder for the specifications moves no files. Those that stay in the old one are no longer listed.

The [other settings](cli-and-runtime.md#configuration) of `ferrus.toml` are for HQ and for agents other than Nano, or
fine-tune the repository graph. Change them in the file.

**Checks.** The commands that test the work of each task in this project: the `[checks]` table of
`ferrus.toml`, with its comments. Saving replaces only that table, and refuses a text that is not one.

- "Suggest" has the model of the Supervisor write the commands, in one short request with reasoning off.
  Nano goes by the names of the files in the project and the beginning of those that say how it is built,
  such as `Cargo.toml`, `go.mod`, or a `.csproj`.
- A comment says what you want instead. Write `# Rust checks` in the field, for example for a project that
  is still empty, and press "Suggest".
- A suggestion replaces the text in the field, and nothing is saved or run until you do it. Read it first:
  these commands run on your computer.

**Repository graph.** An index of the files of the project, and for Rust also of what is in the code. With it Nano
[finds its way](ferrus-nano/ferrus-nano-context.md) without reading many files. It is the `[repository_graph]` table of
`ferrus.toml`, and is off at first.

- "New files", "Folders of builds", and "Code of others" say what is in it: `include_untracked`, `include_generated`,
  and `include_vendor` of `[repository_graph.source]`. Only the first is on at first.
- What Git ignores is never in it.

**Language servers.** The programs that show [errors and hints](#errors-and-hints) in the files of this project,
find [definitions and uses](#definitions-and-uses), and [complete names](#completions). The page has those for
the languages of the project:

| Language | Server |
|---|---|
| Rust | `rust-analyzer` |
| Go | `gopls` |
| TypeScript, JavaScript | `typescript-language-server` |
| Python | `basedpyright` |

- Ferrus finds a server on this computer and does not install it. If it is missing, the page shows the command
  that installs it. Run that yourself, and press "Look again".
- A server can run code of the project with your rights: `rust-analyzer` runs build scripts and macros. The page
  says for each what it does. Turn it on in projects you trust. The choice stays on this computer, so a
  repository cannot turn it on.
- It ends when nobody has used it for 20 minutes. If it ends three times in five minutes by itself, it stays
  off, and the page says why. "Start again" tries once more.
- For Rust, "All features" gives help for code behind the features of the crates. Features that exclude each
  other then cause errors that a build does not have. The `cargo check` of the server works in
  `target/rust-analyzer` and does not hold up other builds.
- `basedpyright` uses the rules of Pyright, unless `pyproject.toml` or `pyrightconfig.json` chooses others, and
  the packages in `.venv` of the project.
- `typescript-language-server` works with the compiler before TypeScript 7.

"Add a server..." is for any other program that speaks the Language Server Protocol, or for another one in the
place of a server above. For C, for example:

| Field | Example |
|---|---|
| Command | `clangd --background-index` |
| Files | `.c .h` |

- The command is one line. Put a path with spaces in quotes. It runs without a shell, and has to speak over its
  standard input and output: `vtsls`, for example, needs `--stdio`.
- For its files, a server you have added comes before one that Ferrus knows, while it is on.
- It is added to this project only, and gets no settings of its own from Ferrus.

**MCP servers.** Servers for this project, over HTTP or as a program on this computer. "Check"
connects and lists the tools, and you choose which of them Nano may call. The
[MCP page](ferrus-nano/ferrus-nano-mcp.md) has the rules and limits.

**Skills.** The skills in `.agents/skills` of the repository. Install one from an HTTPS URL that serves
a `SKILL.md` or a ZIP archive:

- The window shows the description, the files, and the instructions first, and installs exactly the
  version it showed.
- `scripts/` and binary files are left out, and the preview lists them.
- "Check for update" reads the same URL again. A skill you edited is marked, and replacing or removing
  one moves the old copy to `skills-trash/` in the project's machine-local directory.
- The skills Ferrus ships are updated by `ferrus init` and cannot be removed here.

Changes to servers and skills apply to conversations and runs that start after them.

### GitHub Copilot

What Nano asks counts against the plan of the account. Ferrus tells Copilot which requests answer a message of
yours, and which are steps of Nano on the way.

GitHub supports this way of using a subscription for tools it has [an agreement
with](https://github.blog/changelog/2026-01-16-github-copilot-now-supports-opencode/). Ferrus is not one of
them. It signs in under its own name and asks at the same addresses, with the ID that GitHub gives to programs on its
Copilot SDK: without it, Copilot lists only a few old models. So GitHub may refuse Ferrus, or restrict an account
that uses it. That risk is yours.

There are two ways to connect an account:

- **Sign in with GitHub** shows a code to enter on github.com, where you allow the app "Ferrus" to see who you
  are. You can take that back in the [settings of your account](https://github.com/settings/applications).
- **A token**: a [fine-grained personal access
  token](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/authenticate-copilot-cli) of
  your account with the permission "Copilot Requests". GitHub documents such tokens for its own command line, and
  this way has not been tried with a real account.

The list has the models that your account, or its organization, allows. A model that has to be turned on first is
turned on in the [Copilot settings](https://github.com/settings/copilot) on GitHub. For the subscription of a company,
the organization may also have to [allow Copilot
CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli/administer-copilot-cli-for-your-enterprise).

The provider shows the address that GitHub names for your plan, such as `api.business.githubcopilot.com` or
`api.enterprise.githubcopilot.com` for the subscription of a company. If it has `individual` in it, GitHub sees a
personal plan: github.com was probably open with another account when you entered the code. Sign in there with the
one of the company, and connect it again. A company that filters its network has to let `api.github.com` and that
address through.

"Auto" leaves the choice to Copilot, which picks a model by your first message and keeps it for the conversation.
Some plans, such as Free and Student, have the newer models only this way. For them the list has "Auto" and the
older models that still answer when they are asked.

## Not included

There is no Ferrus account, and no list of providers that several projects share. MCP servers have no sign-in: one
that asks for authorization cannot be added.
