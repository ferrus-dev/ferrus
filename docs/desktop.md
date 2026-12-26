# Desktop application

A window over your Ferrus projects: pick one on the left, talk to Nano about it, and queue tasks that
Nano implements and reviews. The application is experimental, is built from source, and works with
[Nano](ferrus-nano/ferrus-nano-launch.md) only. External agents stay in [HQ](cli-and-runtime.md).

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
offers to run `ferrus init` in one that Ferrus does not know yet.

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
- The queue is off each time a project is opened. The agents registered for HQ are not changed.
- Closing the window stops the agents it started, after a question if any is working. Unfinished
  tasks stay in the queue.
- Planning, specifications, and milestones are not in the window yet. Use HQ for them.

## Settings

**Model.** The server, model, and reasoning effort Nano uses, shared by every project on this
computer. This is Nano's [provider file](ferrus-nano/ferrus-nano-provider.md); the window keeps the
settings in it that it does not show, such as the key file.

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
