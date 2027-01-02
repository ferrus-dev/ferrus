# ferrus

**Deterministic orchestration of AI coding agents.**

[![Ferrus version](https://img.shields.io/badge/ferrus-0.7.1--alpha.3-orange)](https://crates.io/crates/ferrus)
[![Rust version](https://img.shields.io/badge/rustc-1.95+-964B00)](https://releases.rs/docs/1.95.0/)
[![License](https://img.shields.io/badge/license-Apache%202.0-blue.svg)](https://github.com/ferrus-dev/ferrus/blob/main/LICENSE)
[![Rust](https://github.com/ferrus-dev/ferrus/actions/workflows/rust.yml/badge.svg)](https://github.com/ferrus-dev/ferrus/actions/workflows/rust.yml)
[![Publish](https://github.com/ferrus-dev/ferrus/actions/workflows/publish.yml/badge.svg)](https://github.com/ferrus-dev/ferrus/actions/workflows/publish.yml)

Ferrus runs the coding agents you already use through a Supervisor -> Executor -> Reviewer loop over
your repository. The loop is a state machine: tasks are planned, implemented, checked, and reviewed
in explicit steps that survive a crash or a restart.

> **Status**: Ferrus is in alpha and not ready for production.

[Tutorial](https://ferrus.dev) | [Documentation](docs/README.md) | [Roadmap](docs/milestones.md)

## Quick start

Install on Linux or macOS:

```sh
curl -fsSL https://ferrus.dev/cli/install.sh | sh
```

On Windows:

```powershell
iwr https://ferrus.dev/cli/install.ps1 -useb | iex
```

Or with Cargo, `cargo install ferrus --locked`. [Installation](docs/installation.md) covers
platforms, Cargo features, and installing a single binary.

Then, in your project:

```sh
ferrus init                                                # create ferrus.toml and .ferrus/
ferrus register --supervisor claude-code --executor codex  # choose the agents
ferrus                                                     # open HQ
```

Type `/task` and describe what you want. The rest of the loop runs on its own:

```text
/task -> Supervisor defines the task
           -> Executor implements it, runs your checks, and submits
                -> Reviewer approves, or rejects with notes and the Executor resumes
```

`/status` shows where every task is, and `/help` lists the other commands.

## Desktop application

Ferrus also comes as a window. On Linux, and on a Mac with Apple Silicon:

```sh
curl -fsSL https://ferrus.dev/cli/install.sh | sh -s -- --components desktop
```

On Windows:

```powershell
& ([scriptblock]::Create((iwr https://ferrus.dev/cli/install.ps1 -useb).Content)) -Components desktop
```

Open a project, talk to Nano about it, write specifications, queue their milestones as tasks, and comment on
the changes. The models are yours to choose, from a server such as LM Studio, or from GitHub Copilot, Anthropic,
or OpenAI. The application is experimental, brings its own `ferrus`, and works with Nano only. The
[guide](docs/desktop.md) has the rest.

## Supported agents

| Agent | Supervisor and Reviewer | Executor |
|---|---|---|
| Claude Code | yes | yes |
| Codex | yes | yes |
| Nano, built into Ferrus, for models served by LM Studio | yes | yes |
| Qwen Code | experimental | experimental |
| goose | experimental | experimental |
| opencode | experimental | no |

Roles are independent: plan with one agent and implement with another. The
[adapter notes](docs/cli-and-runtime.md#agent-adapters) list the limits of each. Nano needs a model
server and a short [setup](docs/ferrus-nano/ferrus-nano-launch.md); it also runs without Ferrus HQ, as
[`ferrus-nano`](docs/ferrus-nano/ferrus-nano-standalone.md), or in the
[desktop application](docs/desktop.md).

## What you get

- **Explicit state.** Tasks, runs, and leases live in SQLite, and the task text, submissions, and
  reviews in Markdown you can read. `ferrus doctor` and `ferrus recover` handle what a crash leaves.
- **Isolated work.** In a Git project each task gets its own worktree, and several can run in parallel.
- **Checks before review.** Your lint and test commands gate every submission; retries and review
  cycles are bounded.
- **Specs and milestones.** `/spec` drafts a specification, and `/run` queues its ready milestones.
- **Repository context.** Optional local indexes give agents
  [code structure](docs/repository_graph/repository-graph-retrieval.md) and
  [project history](docs/project_memory/project-memory.md), without a network service.

## Contributing

Try Ferrus on your project and [tell us](https://github.com/ferrus-dev/ferrus/issues) what breaks or
feels unnatural: at this stage that is worth more than code. For code, start with
[CONTRIBUTING.md](CONTRIBUTING.md). Ferrus is partly developed with its own workflow.

## License

Licensed under [Apache 2.0](LICENSE).
