# Desktop application

A window over your Ferrus projects: pick one on the left, talk to Nano about it, write and archive
specifications, and queue tasks that Nano implements. The application is experimental, is
built from source, and works with [Nano](ferrus-nano/ferrus-nano-launch.md) only. External agents stay
in [HQ](cli-and-runtime.md).

## Build and run

On macOS, build `Ferrus.app` and open it, or move it to Applications:

```sh
desktop/bundle-macos.sh
open desktop/target/Ferrus.app
```

It contains the window and the `ferrus` it starts for each project, and does not touch an installed one.
It is signed for this computer only: another Mac needs its own build.

Without the bundle, the window needs a `ferrus` built with the `bridge` feature:

```sh
cargo install --path . --locked --features bridge
cargo run --manifest-path desktop/Cargo.toml --release
```

`ferrus` is looked for in `FERRUS_BIN`, next to the application, on the `PATH` of your login shell, and
in the usual install directories. An older one, or one without the feature, is reported in the window.

macOS is the platform the application is developed and tested on. GPUI also supports Linux and
Windows; the application has not been run there. The [development notes](contributing/development.md#desktop)
have the build requirements.

## Projects

The left panel lists the projects registered on this computer. A project opens with its specifications.
"Add a project" takes a folder, and offers to set up what it lacks: `ferrus init` where Ferrus does not
know it yet, and `git init` where it is not in a Git repository. You can go on without Git, and the page
with the tasks then offers it again.

Opening a project only reads it. Nothing calls a model until you send a message or turn on the queue.
The page of a conversation and the settings only ask the server for its list of models.
Projects stay connected after you switch to another one, and a dot marks those where Nano is working.

## Getting around

The buttons at the top left hide the sidebar and go back and forward through the pages you visited, over
all open projects. The View menu has the same commands.

| Action | macOS | Linux and Windows |
|---|---|---|
| Show or hide the sidebar | Cmd+B | Ctrl+B |
| Back, forward | Cmd+[, Cmd+] | Alt+Left, Alt+Right |
| New chat | Cmd+N | Ctrl+N |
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

- If the changes conflict with your files, or the checks fail there, your files stay as they were and the
  task goes back to Nano with the report, up to `limits.max_review_cycles` times.
- If Ferrus itself cannot take the changes over, the task fails and says why. The work stays in its
  worktree.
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
  turns the queue on. Nano does what they ask and answers questions in its submission.
- **Ask the Supervisor** starts a conversation in which Nano reads the code and answers what you ask. If the
  comments want something changed, it proposes the task, and nothing is queued until you approve it. It costs
  one session.

Either task belongs to the specification of what you commented on, unless that one is archived. A sent
comment stays at its lines, and leads to the task or the conversation. "Write again" makes it a new one.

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
files](#editing-files). The page follows the work: when a task has changed the project, the tree and the open
file are read again, but never over text you have not saved.

To comment, put the cursor on a line or choose several, and press "Comment on line". The comments stand
beside the text and stay at their lines while the file changes. If the lines themselves were rewritten, the
comment says so and keeps its old number. You can comment on several files, and send all of it together:

- **Ask the Supervisor** to have something explained or discussed. A task comes out of it only if you want
  something changed.
- **Send to Nano** to have it done.

Below the tree is a list of the files with comments. Comments that were sent stay until you delete them.

### Failed tasks and conditions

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

## Usage

The page of a task and the page of a specification show what Nano used: input and output tokens,
requests, tool calls, the largest request, and the time the model and the tools took. A specification
counts its tasks and the conversations that wrote, prepared, reviewed, and archived it.

"Where it went..." opens the details:

- What filled the requests: the descriptions of the tools, the instructions of Nano, the task, the answers
  of the model, its reasoning, and the results of each tool. Every request sends the whole history again,
  so the same text counts many times. A server reports only the sum, and the window divides it by the
  length of the text.
- Each run of the task, or each part of the work on the specification.

Some numbers depend on the server and the settings:

- The share that came from the cache, and the share of reasoning, appear when the server reports them.
- When the server leaves out its token counts, high estimates of Nano stand for them, and the page says so.
- The largest request is compared with the context window only when `context_tokens` is set in the
  [provider file](ferrus-nano/ferrus-nano-provider.md).
- Failed requests, answers with nothing in them, and runs without a journal of Nano are named, since the
  totals hide them.

## Settings

**Model.** The server, its API key, the models with their reasoning effort, and the session limits
Nano uses, shared by every project on this computer. This is Nano's [provider
file](ferrus-nano/ferrus-nano-provider.md); the window keeps the settings in it that it does not show.

- The Executor works on tasks and answers in chats. The Supervisor writes specifications and tasks with
  you, reviews, archives, and answers the questions of the Executor. It uses the model of the Executor
  until you choose another one.
- The lists of models come from the server when you open the page. The button beside them asks again, for
  example after you changed the address. A model the server does not list can be entered by its ID.
- Saved models are for what starts afterwards. A live conversation keeps the one it has.
- An API key goes into a file of its own beside the provider file, readable only by you. The window shows
  that there is one, never the key, and it is not sent before you save or refresh the list of models. A
  key is for one server: saving another address without a new key removes it.
- A session has no limit of time, tokens, or requests unless you set one. The time Nano waits for you
  counts, and so does the history, which every request sends again. For a server that costs money, set a
  limit. A task that reaches one fails, and can be started again. The [other limits of a
  session](ferrus-nano/ferrus-nano-sessions.md#budgets) stay.

**Checks.** The commands that test the work of each task in this project: the `[checks]` table of
`ferrus.toml`, with its comments. Saving replaces only that table, and refuses a text that is not one.

- "Suggest" has the model of the Supervisor write the commands, in one short request with reasoning off.
  Nano goes by the names of the files in the project and the beginning of those that say how it is built,
  such as `Cargo.toml`, `go.mod`, or a `.csproj`.
- A comment says what you want instead. Write `# Rust checks` in the field, for example for a project that
  is still empty, and press "Suggest".
- A suggestion replaces the text in the field, and nothing is saved or run until you do it. Read it first:
  these commands run on your computer.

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

## Not included

There are no accounts and no sign-in, for the application or for MCP servers. An MCP server that asks
for authorization cannot be added.
