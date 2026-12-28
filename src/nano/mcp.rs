//! Explicit external tools over stdio or HTTP. Ferrus tools stay native and retain their names.

use super::{session::GraphPeerMode, tools::*};
use anyhow::{Context as _, Result, ensure};
use neva::client::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

pub(crate) mod config;
#[cfg(feature = "bridge")]
pub(crate) mod probe;
use config::Config;

/// How long a session without a task waits for one server: someone is waiting to type.
const DIRECT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Diagnostic code for the servers a direct conversation goes on without.
pub(crate) const UNAVAILABLE: &str = "mcp_unavailable:";
/// Stands in for the allowlist of a server whose tools are not known yet.
#[cfg(feature = "bridge")]
const UNCHECKED_TOOL: &str = "-";
/// Tools one session offers the model, over all servers.
const MAX_TOOLS: usize = 64;
const MAX_PAGE_TOOLS: usize = 256;
const MAX_SCHEMA_BYTES: usize = 16 * 1024;
const MAX_DESCRIPTION_CHARS: usize = 1024;
// Leave room for ToolOutcome framing in the engine's 32 KiB journal cap.
const MAX_RESULT_BYTES: usize = 24 * 1024;
const CUT_RESULT_BYTES: usize = 16 * 1024;
// Graph results are bounded to 24 KiB before encoding; the MCP envelope
// escapes that JSON text again and needs separate transport headroom.
const MAX_GRAPH_TRANSPORT_BYTES: usize = 64 * 1024;
const MAX_ARGUMENT_BYTES: usize = 16 * 1024;
// Catalog pages can contain up to 32 tool schemas. The result of a call is read whole, so that a
// long one is known to be done, and is cut after that.
const MAX_CATALOG_FRAME_BYTES: usize = 512 * 1024;
const MAX_CALL_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_REQUEST_FRAME_BYTES: usize = 64 * 1024;

/// The opt-in Ferrus graph peer uses MCP as transport while the model sees
/// the same typed graph result shape as the native adapter.
fn graph_response(name: &str, value: &Value) -> Result<Value> {
    use crate::repository_graph::query;
    let content = value["content"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Missing graph content"))?;
    ensure!(content.len() == 1, "Expected one Ferrus graph response");
    let text = content[0]["text"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Missing graph text"))?;
    ensure!(
        text.len() <= MAX_RESULT_BYTES,
        "Graph response exceeds limit"
    );
    let parsed: Value = serde_json::from_str(text)?;
    let response = match name {
        "repository_graph_status" => {
            super::context_request::Response::RepositoryStatus(serde_json::from_value(parsed)?)
        }
        "repository_search" => {
            let result = serde_json::from_value::<query::SearchResponse>(parsed.clone())
                .map(Ok)
                .or_else(|_| serde_json::from_value::<query::QueryError>(parsed).map(Err))?;
            super::context_request::Response::RepositorySearch(result)
        }
        "repository_context" => {
            let result = serde_json::from_value::<query::ContextResponse>(parsed.clone())
                .map(Ok)
                .or_else(|_| serde_json::from_value::<query::QueryError>(parsed).map(Err))?;
            super::context_request::Response::RepositoryContext(result)
        }
        _ => anyhow::bail!("Unsupported graph peer tool"),
    };
    Ok(serde_json::to_value(response)?)
}

/// neva 0.6.1 owns process creation and inherits the caller environment. This
/// private peer replaces that environment and bounds stdout frames before
/// neva's stdio transport reads and deserializes them.
pub(crate) fn run_peer(config_path: &Path, server_id: &str) -> Result<()> {
    run_peer_scoped(config_path, server_id, false)
}

pub(crate) fn run_taskless_peer(config_path: &Path, server_id: &str) -> Result<()> {
    run_peer_scoped(config_path, server_id, true)
}

fn run_peer_scoped(config_path: &Path, server_id: &str, taskless: bool) -> Result<()> {
    let config = Config::load_scoped(config_path, taskless)?;
    let server = config
        .servers
        .iter()
        .find(|s| s.id == server_id)
        .ok_or_else(|| anyhow::anyhow!("Unknown MCP server"))?;
    let program = server
        .command
        .as_ref()
        .context("Only a stdio server runs as a process")?;
    let mut command = Command::new(program);
    command
        .args(&server.args)
        .env_clear()
        .envs(&server.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if server.inherit_managed_binding {
        for name in [
            crate::agent_id::ENV_PROJECT_ROOT,
            crate::agent_id::ENV_AGENT_ID,
            crate::agent_id::ENV_TASK_ID,
            crate::agent_id::ENV_RUN_ID,
        ] {
            command.env(
                name,
                std::env::var_os(name)
                    .ok_or_else(|| anyhow::anyhow!("Missing managed graph peer binding"))?,
            );
        }

        if let Some(tree) = std::env::var_os(crate::agent_id::ENV_BASELINE_TREE) {
            command.env(crate::agent_id::ENV_BASELINE_TREE, tree);
        }
    }

    if let Some(cwd) = &server.cwd {
        command.current_dir(cwd);
    }

    let mut child = command.spawn()?;
    let child_stdin = child.stdin.take().context("Missing piped MCP stdin")?;
    let child_stdout = child.stdout.take().context("Missing piped MCP stdout")?;
    let frame_limit = Arc::new(AtomicUsize::new(MAX_CATALOG_FRAME_BYTES));
    let input_limit = Arc::clone(&frame_limit);
    std::thread::spawn(move || {
        let _ = forward_peer_requests(io::stdin(), child_stdin, input_limit);
    });
    let output = forward_peer_responses(child_stdout, io::stdout().lock(), &frame_limit);
    if output.is_err() {
        let _ = child.kill();
    }

    let status = child.wait()?;
    output?;
    ensure!(status.success(), "MCP peer exited unsuccessfully");
    Ok(())
}

fn read_frame(reader: &mut impl BufRead, limit: impl Fn() -> usize) -> io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if frame.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Incomplete MCP stdio frame",
                ))
            };
        }

        let take = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |index| index + 1);
        if take > limit().saturating_sub(frame.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MCP stdio frame exceeds limit",
            ));
        }

        frame.extend_from_slice(&available[..take]);
        reader.consume(take);
        if frame.last() == Some(&b'\n') {
            return Ok(Some(frame));
        }
    }
}

fn forward_peer_requests(
    input: impl Read,
    mut peer: impl Write,
    frame_limit: Arc<AtomicUsize>,
) -> io::Result<()> {
    let mut input = io::BufReader::new(input);
    while let Some(frame) = read_frame(&mut input, || MAX_REQUEST_FRAME_BYTES)? {
        let request: Value = serde_json::from_slice(&frame)?;
        match request.get("method").and_then(Value::as_str) {
            Some("tools/call") => frame_limit.store(MAX_CALL_FRAME_BYTES, Ordering::Release),
            Some("initialize" | "server/discover" | "tools/list") => {
                frame_limit.store(MAX_CATALOG_FRAME_BYTES, Ordering::Release);
            }
            _ => {}
        }

        peer.write_all(&frame)?;
        peer.flush()?;
    }

    Ok(())
}

fn forward_peer_responses(
    peer: impl Read,
    mut output: impl Write,
    frame_limit: &AtomicUsize,
) -> io::Result<()> {
    let mut peer = io::BufReader::new(peer);
    loop {
        let Some(frame) = read_frame(&mut peer, || frame_limit.load(Ordering::Acquire))? else {
            return Ok(());
        };
        output.write_all(&frame)?;
        output.flush()?;
    }
}

struct Entry {
    server: usize,
    remote_name: String,
    descriptor: ToolDescriptor,
    input: jsonschema::Validator,
    output: Option<jsonschema::Validator>,
    schemas: (Value, Option<Value>),
    graph_equivalence: bool,
}

struct Server {
    id: String,
    client: Option<Client>,
    closing: Option<tokio::task::JoinHandle<Result<(), neva::error::Error>>>,
    timeout: Duration,
}

pub(crate) struct McpTools {
    servers: Vec<Server>,
    entries: BTreeMap<String, Entry>,
    active: Option<usize>,
}

impl Drop for McpTools {
    fn drop(&mut self) {
        // Managed startup can fail after discovery but before Engine owns the
        // tools (for example, while restoring an answer). Still close peers
        // before the Nano process and its Tokio runtime exit.
        let clients: Vec<_> = self
            .servers
            .iter_mut()
            .filter_map(|server| server.client.take())
            .collect();
        if clients.is_empty() {
            return;
        }

        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                let _ =
                    runtime.block_on(tokio::time::timeout(Duration::from_secs(2), async move {
                        for client in clients {
                            let _ = client.disconnect().await;
                        }
                    }));
            }

            let _ = done.send(());
        });
        // A stalled transport or runtime teardown must not block managed exit.
        let _ = finished.recv_timeout(Duration::from_secs(2));
    }
}

enum Launch {
    Peer {
        taskless: bool,
    },
    #[cfg(test)]
    Direct {
        command: &'static str,
        args: Vec<&'static str>,
    },
}

impl McpTools {
    pub(crate) fn catalog_counts(&self) -> (usize, usize) {
        (self.servers.len(), self.entries.len())
    }

    pub(crate) fn graph_peer_id(&self) -> Option<&str> {
        if self.graph_peer_mode() != GraphPeerMode::Complete {
            return None;
        }

        self.entries
            .values()
            .find(|entry| entry.graph_equivalence)
            .map(|entry| self.servers[entry.server].id.as_str())
    }

    pub(crate) fn graph_peer_timeout_ms(&self) -> Option<u64> {
        if self.graph_peer_mode() != GraphPeerMode::Complete {
            return None;
        }

        self.entries
            .values()
            .find(|entry| entry.graph_equivalence)
            .map(|entry| self.servers[entry.server].timeout.as_millis() as u64)
    }

    pub(crate) fn graph_remote_name(&self, name: &str) -> Option<&str> {
        self.entries
            .get(name)
            .filter(|entry| entry.graph_equivalence)
            .map(|entry| entry.remote_name.as_str())
    }

    pub(crate) fn graph_peer_mode(&self) -> GraphPeerMode {
        let graph_tools: Vec<_> = self
            .entries
            .values()
            .filter(|entry| entry.graph_equivalence)
            .collect();
        if graph_tools.is_empty() {
            GraphPeerMode::Absent
        } else if graph_tools.len() == 3
            && graph_tools
                .iter()
                .all(|entry| entry.server == graph_tools[0].server)
            && graph_tools
                .iter()
                .map(|entry| entry.remote_name.as_str())
                .collect::<BTreeSet<_>>()
                == BTreeSet::from([
                    "repository_graph_status",
                    "repository_search",
                    "repository_context",
                ])
        {
            GraphPeerMode::Complete
        } else {
            GraphPeerMode::Partial
        }
    }

    /// Connect every configured server, or fail: a managed run gets exactly the tools it was
    /// configured with.
    pub(crate) async fn connect(
        sources: &[PathBuf],
        native: &[ToolDescriptor],
        cancellation: &Cancellation,
    ) -> Result<Self> {
        Self::connect_scoped(sources, native, cancellation, false).await
    }

    pub(crate) async fn connect_taskless(
        sources: &[PathBuf],
        native: &[ToolDescriptor],
        cancellation: &Cancellation,
    ) -> Result<Self> {
        Self::connect_scoped(sources, native, cancellation, true).await
    }

    async fn connect_scoped(
        sources: &[PathBuf],
        native: &[ToolDescriptor],
        cancellation: &Cancellation,
        taskless: bool,
    ) -> Result<Self> {
        let mut this = Self::empty();
        for path in sources {
            let result = match Config::load_scoped(path, taskless) {
                Ok(config) => {
                    this.discover(
                        path,
                        config,
                        native,
                        Launch::Peer { taskless },
                        cancellation,
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                let _ = this.shutdown().await;
                return Err(error);
            }
        }

        Ok(this)
    }

    /// Connect the servers of a direct conversation that can be reached, and name the others. The
    /// user is there to see the notice, and one stopped server should not take the chat with it.
    pub(crate) async fn connect_available(
        sources: &[PathBuf],
        native: &[ToolDescriptor],
        cancellation: &Cancellation,
    ) -> Result<(Self, Vec<String>)> {
        let mut this = Self::empty();
        let mut unavailable = Vec::new();
        for path in sources {
            let servers = config::read(path)?;
            for server in servers {
                if !server.enabled || server.inherit_managed_binding {
                    continue;
                }

                let id = server.id.clone();
                let result = match config::validate(std::slice::from_ref(&server)) {
                    Ok(()) => {
                        let config = Config {
                            servers: vec![server],
                        };
                        let launch = Launch::Peer { taskless: true };
                        this.discover(path, config, native, launch, cancellation)
                            .await
                    }
                    Err(error) => Err(error),
                };
                if cancellation.is_cancelled() {
                    let _ = this.shutdown().await;
                    anyhow::bail!("MCP discovery interrupted");
                }

                if let Err(error) = result {
                    tracing::warn!(server = id, error = ?error, "MCP server left out");
                    this.forget(&id).await;
                    unavailable.push(id);
                }
            }
        }

        Ok((this, unavailable))
    }

    fn empty() -> Self {
        Self {
            servers: Vec::new(),
            entries: BTreeMap::new(),
            active: None,
        }
    }

    /// Withdraw a server that failed half way, with the tools it already listed.
    async fn forget(&mut self, id: &str) {
        let Some(index) = self.servers.iter().position(|server| server.id == id) else {
            return;
        };
        self.entries.retain(|_, entry| entry.server != index);
        let _ = self.disconnect(index).await;
    }

    async fn discover(
        &mut self,
        path: &Path,
        config: Config,
        native: &[ToolDescriptor],
        launch: Launch,
        cancellation: &Cancellation,
    ) -> Result<()> {
        let mut reserved: BTreeSet<_> = native.iter().map(|tool| tool.name.as_str()).collect();
        reserved.extend(super::descriptors::MANAGED_NAMES.iter().copied());
        for peer in config.servers {
            ensure!(
                self.servers.len() < config::MAX_SERVERS,
                "Too many MCP servers"
            );
            ensure!(
                !self.servers.iter().any(|server| server.id == peer.id),
                "Duplicate MCP server id"
            );
            let timeout = Duration::from_millis(peer.timeout_ms);
            let patience = match launch {
                Launch::Peer { taskless: true } => timeout.min(DIRECT_CONNECT_TIMEOUT),
                _ => timeout,
            };
            let client = open(path, &peer, &launch, patience, cancellation).await?;
            let index = self.servers.len();
            self.servers.push(Server {
                id: peer.id.clone(),
                client: Some(client),
                closing: None,
                timeout,
            });
            let client = self.servers[index]
                .client
                .as_ref()
                .context("MCP client is unavailable")?;
            let catalog = catalog(client, timeout, cancellation).await?;
            let allowed: BTreeSet<_> = peer.allow.iter().cloned().collect();
            let mut found = BTreeSet::new();
            for tool in catalog {
                if !allowed.contains(&tool.name) {
                    continue;
                }

                ensure!(
                    !reserved.contains(tool.name.as_str()),
                    "Native Ferrus tool cannot be configured through MCP"
                );
                ensure!(found.insert(tool.name.clone()), "Duplicate MCP tool name");
                let entry = entry(index, &peer, tool)?;
                let name = entry.descriptor.name.clone();
                ensure!(
                    !reserved.contains(name.as_str()) && !self.entries.contains_key(&name),
                    "MCP name collision"
                );
                ensure!(self.entries.len() < MAX_TOOLS, "MCP catalog exceeds limit");
                self.entries.insert(name, entry);
            }

            ensure!(found == allowed, "Configured MCP tool is unavailable");
        }

        Ok(())
    }

    pub(crate) fn descriptors(&self) -> Vec<ToolDescriptor> {
        self.entries
            .values()
            .map(|entry| ToolDescriptor {
                name: entry.descriptor.name.clone(),
                description: entry.descriptor.description.clone(),
                input_schema: entry.descriptor.input_schema.clone(),
            })
            .collect()
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub(crate) fn validate(&self, name: &str, arguments: &Value) -> Result<(), ToolError> {
        let entry = self.entries.get(name).ok_or(ToolError::UnknownTool)?;
        if !arguments.is_object()
            || serde_json::to_vec(arguments).map_or(true, |v| v.len() > MAX_ARGUMENT_BYTES)
            || !entry.input.is_valid(arguments)
        {
            return Err(ToolError::InvalidArguments);
        }

        Ok(())
    }

    pub(crate) async fn execute(
        &mut self,
        call: &ValidatedCall,
        cancellation: &Cancellation,
    ) -> ToolOutcome {
        let Some(entry) = self.entries.get(&call.name) else {
            return ToolOutcome::Failed(ToolError::UnknownTool);
        };
        if self.validate(&call.name, &call.arguments).is_err() {
            return ToolOutcome::Failed(ToolError::InvalidArguments);
        }

        let server_index = entry.server;
        let remote_name = entry.remote_name.clone();
        let expected_schemas = entry.schemas.clone();
        let timeout = self.servers[server_index].timeout;
        self.active = Some(server_index);
        // Fail closed on a changed declaration. The provider's schema stays
        // pinned to the one that was advertised for this session.
        let result = async {
            let client = self.servers[server_index]
                .client
                .as_mut()
                .ok_or(ToolOutcome::Failed(ToolError::Failed))?;
            let current = current_schema(client, &remote_name)
                .await
                .map_err(ToolOutcome::Failed)?;
            if current.as_ref() != Some(&expected_schemas) {
                return Err(ToolOutcome::Failed(ToolError::Mcp(
                    json!({"code":"schema_changed"}),
                )));
            }

            let args: HashMap<String, Value> = if self.entries[&call.name].graph_equivalence
                && remote_name != "repository_graph_status"
            {
                [("input".into(), call.arguments.clone())].into()
            } else {
                call.arguments
                    .as_object()
                    .ok_or(ToolOutcome::Failed(ToolError::InvalidArguments))?
                    .clone()
                    .into_iter()
                    .collect()
            };
            client
                .tools()
                .call(remote_name.clone(), args)
                .await
                .map_err(|_| {
                    ToolOutcome::Unknown(ToolError::Mcp(json!({"code":"call_unconfirmed"})))
                })
        };
        let outcome = tokio::select! {
            biased;
            _ = cancellation.cancelled() => ToolOutcome::Unknown(ToolError::Interrupted),
            result = tokio::time::timeout(timeout, result) => match result {
                Ok(Ok(response)) => {
                    let graph = self.entries[&call.name].graph_equivalence;
                    let output = serde_json::to_value(&response).map(|value| if graph { value } else { bounded(value) });
                    match output {
                        Ok(value) if !graph || serde_json::to_vec(&value).is_ok_and(|bytes| bytes.len() <= MAX_GRAPH_TRANSPORT_BYTES) => {
                            if response.is_error { ToolOutcome::Failed(ToolError::Mcp(json!({"code":"remote_error", "result":value}))) }
                            else if self.entries[&call.name].output.as_ref().is_some_and(|schema| response.struct_content.as_ref().is_none_or(|v| !schema.is_valid(v))) {
                                ToolOutcome::Unknown(ToolError::Mcp(json!({"code":"invalid_output"})))
                            } else if self.entries[&call.name].graph_equivalence {
                                match graph_response(&remote_name, &value) {
                                    Ok(value) => ToolOutcome::Success(value),
                                    Err(_) => ToolOutcome::Unknown(ToolError::Mcp(json!({"code":"invalid_graph_response"}))),
                                }
                            } else { ToolOutcome::Success(value) }
                        },
                        _ => ToolOutcome::Unknown(ToolError::OutputLimit),
                    }
                },
                Ok(Err(outcome)) => outcome,
                Err(_) => ToolOutcome::Unknown(ToolError::Mcp(json!({"code":"timeout"}))),
            }
        };
        if matches!(outcome, ToolOutcome::Unknown(_)) {
            let _ = self.disconnect(server_index).await;
        }

        self.active = None;
        outcome
    }

    async fn disconnect(&mut self, index: usize) -> bool {
        let server = &mut self.servers[index];
        if let Some(client) = server.client.take() {
            // The task owns teardown even if the engine drops this future at
            // its own deadline. Dropping a JoinHandle does not cancel it.
            server.closing = Some(tokio::spawn(async move { client.disconnect().await }));
        }

        let Some(closing) = &mut server.closing else {
            return true;
        };
        match tokio::time::timeout(Duration::from_secs(2), closing).await {
            Ok(result) => {
                server.closing = None;
                matches!(result, Ok(Ok(())))
            }
            Err(_) => false,
        }
    }

    pub(crate) async fn interrupted(&mut self) -> Option<ToolOutcome> {
        let index = self.active.take()?;
        let _ = self.disconnect(index).await;
        Some(ToolOutcome::Unknown(ToolError::Interrupted))
    }

    pub(crate) async fn shutdown(&mut self) -> bool {
        self.active = None;
        let mut clean = true;
        for index in 0..self.servers.len() {
            clean &= self.disconnect(index).await;
        }

        clean
    }
}

/// A long result is cut to its start. The call is done, and the model can ask for less.
fn bounded(result: Value) -> Value {
    if serde_json::to_vec(&result).is_ok_and(|bytes| bytes.len() <= MAX_RESULT_BYTES) {
        return result;
    }

    let texts: Vec<_> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
        .collect();
    let text = if texts.is_empty() {
        result.to_string()
    } else {
        texts.join("\n")
    };
    let (start, used) = super::commands::output::fit(text.as_bytes(), CUT_RESULT_BYTES, false);
    json!({
        "note":"The result was too long, and this is its start. Ask the tool for less.",
        "omitted_bytes":text.len() - used,
        "text":start,
    })
}

/// Connect to one server: through the bounded stdio proxy, or directly over HTTP.
async fn open(
    path: &Path,
    peer: &config::ServerConfig,
    launch: &Launch,
    patience: Duration,
    cancellation: &Cancellation,
) -> Result<Client> {
    ensure!(!cancellation.is_cancelled(), "MCP discovery interrupted");
    let timeout = Duration::from_millis(peer.timeout_ms);
    let client = Client::new();
    let mut client = match &peer.url {
        Some(url) => {
            let url = config::http_url(url)?;
            let host = url.host_str().context("Invalid MCP server URL")?;
            let port = url
                .port_or_known_default()
                .context("Invalid MCP server URL")?;
            // neva reports a refused connection only when the wait is over, and a local server that
            // is not running is the common case.
            if config::is_loopback(&url) {
                tokio::net::TcpStream::connect((host.trim_matches(['[', ']']), port))
                    .await
                    .with_context(|| format!("Cannot connect MCP server {} (refused)", peer.id))?;
            }

            client.with_options(|options| {
                options.with_timeout(timeout).with_http(|http| {
                    let http = http
                        .bind(format!("{host}:{port}"))
                        .with_endpoint(url.path());
                    if url.scheme() == "https" {
                        http.with_tls(|tls| tls)
                    } else {
                        http
                    }
                })
            })
        }
        None => {
            // neva's stdio API takes static strings. These bounded, non-secret
            // launcher arguments live until this Nano process exits.
            let (command, args): (&'static str, Vec<&'static str>) = match launch {
                Launch::Peer { taskless } => {
                    let command = std::env::current_exe()?;
                    let command =
                        Box::leak(command.to_string_lossy().into_owned().into_boxed_str());
                    let config_arg =
                        Box::leak(path.to_string_lossy().into_owned().into_boxed_str());
                    let id_arg = Box::leak(peer.id.clone().into_boxed_str());
                    let mut args = vec![
                        "nano", "mcp-peer", "--config", config_arg, "--server", id_arg,
                    ];
                    if *taskless {
                        args.push("--taskless");
                    }

                    (command, args)
                }
                #[cfg(test)]
                Launch::Direct { command, args } => (*command, args.clone()),
            };
            client.with_options(|options| options.with_stdio(command, args).with_timeout(timeout))
        }
    };

    let connected = tokio::select! {
        biased;
        _ = cancellation.cancelled() => {
            let _ = tokio::time::timeout(Duration::from_secs(1), client.disconnect()).await;
            anyhow::bail!("MCP discovery interrupted");
        }
        result = tokio::time::timeout(patience, client.connect()) => result,
    };
    let reason = match connected {
        Ok(Ok(())) => return Ok(client),
        Ok(Err(_)) => "transport",
        Err(_) => "timeout",
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), client.disconnect()).await;
    anyhow::bail!("Cannot connect MCP server {} ({reason})", peer.id)
}

/// Every tool a server lists, over a bounded number of pages.
async fn catalog(
    client: &Client,
    timeout: Duration,
    cancellation: &Cancellation,
) -> Result<Vec<neva::types::Tool>> {
    let mut found = Vec::new();
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    let tools = client.tools();
    for _ in 0..8 {
        let page = tokio::select! {
            biased;
            _ = cancellation.cancelled() => anyhow::bail!("MCP discovery interrupted"),
            result = tokio::time::timeout(timeout, tools.list(cursor)) => result??,
        };
        ensure!(
            page.tools.len() <= MAX_PAGE_TOOLS,
            "MCP catalog exceeds limit"
        );
        found.extend(page.tools);
        cursor = page.next_cursor;
        let Some(next) = cursor else {
            return Ok(found);
        };
        ensure!(cursors.insert(next), "MCP catalog cursor loop");
    }

    anyhow::bail!("MCP catalog pagination exceeds limit")
}

/// Pin a listed tool, or say why the model cannot be offered it.
fn entry(server: usize, peer: &config::ServerConfig, tool: neva::types::Tool) -> Result<Entry> {
    let name = provider_name(&peer.id, &tool.name);
    let schema = serde_json::to_value(&tool.input_schema)?;
    ensure!(
        schema.is_object()
            && serde_json::to_vec(&schema)?.len() <= MAX_SCHEMA_BYTES
            && safe_schema(&schema, 0),
        "Invalid MCP input schema"
    );
    let descriptor = if peer.inherit_managed_binding {
        let mut descriptor = super::descriptors::descriptor(&tool.name);
        descriptor.name = name;
        descriptor
    } else {
        ToolDescriptor {
            name,
            description: tool
                .descr
                .unwrap_or_default()
                .chars()
                .take(MAX_DESCRIPTION_CHARS)
                .collect(),
            input_schema: schema.clone(),
        }
    };
    let input = jsonschema::validator_for(&descriptor.input_schema)
        .map_err(|_| anyhow::anyhow!("Invalid MCP input schema"))?;
    let output_schema = tool
        .output_schema
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?;
    let output = match &output_schema {
        Some(schema) => {
            ensure!(
                serde_json::to_vec(schema)?.len() <= MAX_SCHEMA_BYTES && safe_schema(schema, 0),
                "Invalid MCP output schema"
            );
            Some(
                jsonschema::validator_for(schema)
                    .map_err(|_| anyhow::anyhow!("Invalid MCP output schema"))?,
            )
        }
        None => None,
    };
    Ok(Entry {
        server,
        remote_name: tool.name,
        descriptor,
        input,
        output,
        schemas: (schema, output_schema),
        graph_equivalence: peer.inherit_managed_binding,
    })
}

async fn current_schema(
    client: &mut Client,
    name: &str,
) -> Result<Option<(Value, Option<Value>)>, ToolError> {
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    let mut result = None;
    for _ in 0..8 {
        let page = client
            .tools()
            .list(cursor)
            .await
            .map_err(|_| ToolError::Failed)?;
        if page.tools.len() > MAX_PAGE_TOOLS {
            return Err(ToolError::Failed);
        }

        for tool in page.tools {
            if tool.name == name {
                if result.is_some() {
                    return Err(ToolError::Failed);
                }

                result = Some((
                    serde_json::to_value(tool.input_schema).map_err(|_| ToolError::Failed)?,
                    tool.output_schema
                        .map(|schema| serde_json::to_value(schema).map_err(|_| ToolError::Failed))
                        .transpose()?,
                ));
            }
        }

        cursor = page.next_cursor;
        if let Some(next) = cursor {
            if !cursors.insert(next) {
                return Err(ToolError::Failed);
            }
        } else {
            return Ok(result);
        }
    }

    Err(ToolError::Failed)
}

fn safe_schema(value: &Value, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }

    match value {
        Value::Object(fields) => fields.iter().all(|(key, value)| {
            if matches!(key.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef") {
                value
                    .as_str()
                    .is_some_and(|reference| reference.starts_with('#'))
            } else {
                safe_schema(value, depth + 1)
            }
        }),
        Value::Array(values) => values.iter().all(|value| safe_schema(value, depth + 1)),
        _ => true,
    }
}

fn provider_name(server: &str, tool: &str) -> String {
    let simple = format!("mcp_{server}_{tool}");
    if simple.len() <= 64
        && simple
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return simple;
    }

    let digest = Sha256::digest([server.as_bytes(), b"\0", tool.as_bytes()].concat());
    let mut suffix = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(suffix, "{byte:02x}");
    }

    format!("mcp_{server}_{suffix}")
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
