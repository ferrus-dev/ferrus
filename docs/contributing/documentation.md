# Documentation

Where each kind of documentation lives. Each fact lives in one place, and the others link to it.

| Reader | What | Where |
|---|---|---|
| Someone deciding whether to use Ferrus | What it is, a first run, links | `README.md`, which crates.io shows as well |
| Someone using Ferrus | Installation, commands, configuration, Nano | `docs/`, and the [tutorial](https://ferrus.dev) |
| An agent in a Ferrus project | Tools, states, resources | `.agents/skills/ferrus*` |
| Someone working on Ferrus | How we work; the rules each part keeps | `docs/contributing/`, `docs/architecture.md`, `docs/design/` |
| Someone changing a contract | The normative contract and its measurements | `docs/repository_graph/`, `docs/project_memory/`, `docs/ferrus-nano/` |
| An agent working on this repository | Where to read, and agent-only rules | `AGENTS.md` |

- A change to user-facing behavior updates the documentation in the same pull request. A change to a
  design rule updates its file in `docs/design/`.
- A new command, tool, resource, or setting is added to the
  [runtime reference](../cli-and-runtime.md) and to the
  [ferrus skill](development.md#agent-skills).
- Specifications in `docs/specs/` are written and archived through Ferrus. Do not edit an approved
  Outcome by hand.
- The allowed characters are in [Code style](code-style.md#characters).
