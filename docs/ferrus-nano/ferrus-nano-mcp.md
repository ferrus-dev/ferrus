# Nano external MCP tools

Prebuilt release archives include `nano-openai,nano-mcp`; Cargo source builds and installations
require `--features nano-openai,nano-mcp`. External MCP tools are
opt-in through an absolute, owner-only `mcp_config_file` path in Nano's provider
settings file:

```toml
base_url = "http://127.0.0.1:1234/v1"
model = "local-model"
mcp_config_file = "/home/user/.ferrus/nano-mcp.toml"
```

A project can have servers of its own in `~/.ferrus/projects/<project-id>/nano-mcp.toml`, with the same
format. The [desktop application](../desktop.md#settings) edits this file. It is machine-local, so that a
repository cannot bring a server with it. Both files apply, and a server ID appears in one of them only.
Up to 16 servers connect in one session.

The MCP file lists explicit peers and the exact tools Nano may call:

```toml
[[servers]]
id = "local"
command = "/usr/local/bin/my-mcp-server"
args = ["--stdio"]
cwd = "/home/user/project"
allow = ["lookup"]
timeout_ms = 10000

[servers.env]
PATH = "/usr/local/bin:/usr/bin"
```

A server is reached over stdio (`command`) or Streamable HTTP (`url`):

```toml
[[servers]]
id = "docs"
url = "https://mcp.example.com/mcp"
allow = ["search"]
```

A URL needs HTTPS, or HTTP on this machine, and takes no credentials, query, or fragment. `enabled = false`
keeps a server configured without connecting to it.

The command must be absolute. If `cwd` is set, it must be absolute; otherwise
the peer inherits Nano's working directory. The child receives only
the configured environment, so credentials from the Nano provider or HQ are
not inherited. Put any credential the peer needs in this owner-only file;
Nano does not add its contents to model requests. Peer stderr is discarded,
and its stdout is used only for the MCP protocol. Nano stdout remains the
versioned JSONL stream.

Nano connects to each peer and discovers its allowed tools before inference.
The provider sees names prefixed with `mcp_` and the configured server ID;
unusual or long tool names receive a stable hash suffix. Native Ferrus tools
retain their names and cannot be replaced by an MCP peer. Tool annotations do
not grant permission. Arguments are checked against the pinned input schema;
a changed schema fails the call before execution. A session offers up to 64 external tools, with schemas
of up to 16 KiB each. A result over 24 KiB is cut to its first 16 KiB, with the number of bytes left
out, and the session goes on. One over 4 MiB from a stdio server is not read, and leaves the call
unconfirmed.
An unconfirmed call is recorded as an unknown effect and the connection is
closed, preventing automatic replay.

For the opt-in transport comparison in [Nano evaluation](ferrus-nano-evaluation.md),
an owner-only peer file may bind the current managed task to the same Ferrus
executable. This mode accepts exactly `ferrus serve --role executor`, no
explicit peer `cwd`, and an allowlist drawn only from the three read-only
repository graph tools:

```toml
[[servers]]
id = "graph"
command = "/absolute/path/to/the/running/ferrus"
args = ["serve", "--role", "executor"]
allow = ["repository_graph_status", "repository_search", "repository_context"]
inherit_managed_binding = true
```

The wrapper forwards only the managed project, agent, task, run, and optional
baseline-tree identifiers. It still clears all other inherited variables and
uses the explicit tool allowlist. The test adapter presents the native graph
argument/result shape to the model while the call itself crosses MCP. Its
provider-visible tool names use `mcp_<peer-id>_*` (`mcp_graph_*` in this example), so name-token differences
must be reported. Ordinary peers cannot request this binding mode.

Tools are supported over stdio and Streamable HTTP, using Ferrus's existing neva
legacy protocol profile. Sampling, elicitation, OAuth and other authorization, MCP resources,
and prompts are unsupported. Peers must handle unsupported client requests
without expecting Nano to answer them. A stdio server is a trusted
local executable with the operating-system permissions of its user, and an HTTP server
sees the arguments of every call; the allowlist controls which tools the model can invoke.
