# Desktop application

A window over your Ferrus projects: pick one on the left, talk to Nano about it, write and archive
specifications, and queue tasks that Nano implements and reviews. The application is experimental, is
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

The left panel lists the projects registered on this computer. "Add a project" takes a folder, and
offers to set up what it lacks: `ferrus init` where Ferrus does not know it yet, and `git init` where it
is not in a Git repository. You can go on without Git, and the page with the tasks then offers it again.

Opening a project only reads it. Nothing calls a model until you send a message or turn on the queue.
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

## Specifications

The page lists the specifications in the spec directory of the project, and below them the archive.
An archived one is marked with the date, and is shown as it was archived, with its Outcome. Open a
specification to see its milestones, the tasks of each, and the whole text.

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

### Starting milestones

A milestone whose dependencies are done has a "Start" button, on the page of its specification and,
for the current specification, on the page with the tasks. "Start all" takes every milestone that is
ready. This is `/run` of HQ, for any specification that is not archived.

- Nano reads the specification and proposes one task for each milestone. Nothing is queued until you
  approve it, and a message asks for another text, as with a draft.
- "Add and start" also turns the queue on. "Add to the queue" leaves it as it is.
- Once the task is reviewed and integrated, its milestone is done, and those that depend on it can start.
- A milestone with an unfinished task has no button. After a failed task it can be started again.
- Preparing tasks uses the live conversation about specifications: starting ends another one, after a
  question.

## Tasks

Describe a task and add it to the queue. While the queue is on, Nano works on each task in its own
worktree, runs the configured checks, submits, and reviews the submission in a separate session.
An approved change is integrated into your working copy. A question from Nano appears above the queue.

Open a task to see its text, its runs, the submission, the review, and the files it changed. A click on
a file opens the changes there, in one column or side by side. They come from the patch Ferrus saved
with the submission, so a task without one has no list of files. Of a very long patch, the window shows
the first 4 MiB and says so.

- Nano reviews frozen submissions, which needs the
  [repository graph](cli-and-runtime.md#repository-graph-and-project-memory). When it is off, the
  window offers to turn it on in `ferrus.toml`.
- Tasks need a Git repository, with or without commits, since each has a worktree. In a folder that is in
  none, the queue does not start, and the window offers to run `git init`.
- The queue is off each time a project is opened. The agents registered for HQ are not changed.
- Closing the window stops the agents it started, after a question if any is working. Unfinished
  tasks stay in the queue.

## Settings

**Model.** The server, its API key, the model, reasoning effort, and session time limit Nano uses,
shared by every project on this computer. This is Nano's [provider
file](ferrus-nano/ferrus-nano-provider.md); the window keeps the settings in it that it does not show.

- The list of models comes from the server when you open the page. The button beside it asks again, for
  example after you changed the address. A model the server does not list can be entered by its ID.
- An API key goes into a file of its own beside the provider file, readable only by you. The window shows
  that there is one, never the key, and it is not sent before you save or refresh the list of models. A
  key is for one server: saving another address without a new key removes it.
- There is no session time limit unless you set one. The time Nano waits for you counts as well. The
  [other limits of a session](ferrus-nano/ferrus-nano-sessions.md#budgets) stay.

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
