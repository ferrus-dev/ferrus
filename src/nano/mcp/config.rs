//! Owner-only configuration of external MCP servers: one file for the user, one for each project.

use crate::nano::private;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

use super::MAX_TOOLS;

/// Servers one session connects to, over both files.
pub(crate) const MAX_SERVERS: usize = 16;
const MAX_CONFIG_BYTES: usize = 64 * 1024;
const PROJECT_FILE: &str = "nano-mcp.toml";

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    #[serde(default)]
    pub(crate) servers: Vec<ServerConfig>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ServerConfig {
    pub(crate) id: String,
    /// The program of a stdio server. Exactly one of `command` and `url` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) command: Option<PathBuf>,
    /// The endpoint of a Streamable HTTP server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cwd: Option<PathBuf>,
    /// A disabled server stays configured and is not connected to.
    #[serde(default = "enabled", skip_serializing_if = "is_true")]
    pub(crate) enabled: bool,
    /// Explicit test-only Ferrus graph peer with the current managed binding.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) inherit_managed_binding: bool,
    /// Names explicitly granted by the host. MCP annotations grant nothing.
    pub(crate) allow: Vec<String>,
    #[serde(default = "default_timeout")]
    pub(crate) timeout_ms: u64,
    // Last: TOML writes a table after the plain values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) env: BTreeMap<String, String>,
}

pub(crate) fn default_timeout() -> u64 {
    10_000
}

fn enabled() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The servers of one project. The file is machine-local: a repository cannot bring its own.
pub(crate) fn project_config(data_dir: &Path) -> PathBuf {
    data_dir.join(PROJECT_FILE)
}

/// The configured files that exist, the user's own first.
pub(crate) fn sources(global: Option<PathBuf>, data_dir: Option<&Path>) -> Vec<PathBuf> {
    global
        .into_iter()
        .chain(
            data_dir
                .map(project_config)
                .filter(|path| path.symlink_metadata().is_ok()),
        )
        .collect()
}

/// Parse a file without judging its servers, so that a broken one can still be shown and fixed.
pub(crate) fn read(path: &Path) -> Result<Vec<ServerConfig>> {
    ensure!(path.is_absolute(), "MCP config path must be absolute");
    let mut bytes = Vec::new();
    private::read_only_file(path)
        .map_err(|_| anyhow::anyhow!("MCP config must be an owner-only regular file"))?
        .take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Cannot read MCP config"))?;
    ensure!(
        bytes.len() <= MAX_CONFIG_BYTES,
        "MCP config exceeds size limit"
    );
    let text = std::str::from_utf8(&bytes).map_err(|_| anyhow::anyhow!("Invalid MCP config"))?;
    // TOML diagnostics may quote a secret from the environment of a server.
    let config: Config = toml::from_str(text).map_err(|_| anyhow::anyhow!("Invalid MCP config"))?;
    Ok(config.servers)
}

#[cfg(feature = "bridge")]
pub(crate) fn to_toml(servers: Vec<ServerConfig>) -> Result<String> {
    toml::to_string(&Config { servers }).context("Cannot write MCP config")
}

pub(crate) fn validate(servers: &[ServerConfig]) -> Result<()> {
    ensure!(servers.len() <= MAX_SERVERS, "Too many MCP servers");
    let mut ids = BTreeSet::new();
    for server in servers {
        ensure!(ids.insert(&server.id), "Duplicate MCP server id");
        server
            .validate()
            .with_context(|| format!("MCP server {:?}", server.id))?;
    }

    Ok(())
}

pub(crate) fn validate_config(path: &Path) -> Result<()> {
    Config::load_scoped(path, false).map(|_| ())
}

impl Config {
    pub(super) fn load_scoped(path: &Path, taskless: bool) -> Result<Self> {
        let mut servers = read(path)?;
        if taskless {
            servers.retain(|peer| !peer.inherit_managed_binding);
        }

        validate(&servers)?;
        servers.retain(|server| server.enabled);
        Ok(Self { servers })
    }
}

impl ServerConfig {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 24
                && self
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "Invalid MCP server id: use up to 24 lowercase letters, digits, and underscores"
        );
        match (&self.command, &self.url) {
            (Some(command), None) => self.validate_process(command)?,
            (None, Some(url)) => {
                http_url(url)?;
                ensure!(
                    self.args.is_empty()
                        && self.cwd.is_none()
                        && self.env.is_empty()
                        && !self.inherit_managed_binding,
                    "An HTTP MCP server takes no process settings"
                );
            }
            _ => anyhow::bail!("Set either the command or the url of an MCP server"),
        }

        ensure!(
            (100..=120_000).contains(&self.timeout_ms),
            "Invalid MCP timeout"
        );
        ensure!(
            !self.allow.is_empty() && self.allow.len() <= MAX_TOOLS,
            "MCP tools must be explicitly allowed"
        );
        let mut allowed = BTreeSet::new();
        ensure!(
            self.allow
                .iter()
                .all(|name| !name.is_empty() && name.len() <= 256 && allowed.insert(name)),
            "Invalid MCP tool allowlist"
        );
        Ok(())
    }

    fn validate_process(&self, command: &Path) -> Result<()> {
        ensure!(
            command.is_absolute() && command.is_file(),
            "MCP command must be an absolute file"
        );
        ensure!(
            self.cwd
                .as_ref()
                .is_none_or(|cwd| cwd.is_absolute() && cwd.is_dir()),
            "MCP cwd must be an absolute directory"
        );
        ensure!(
            self.args.len() <= 32
                && self
                    .args
                    .iter()
                    .all(|arg| arg.len() <= 2048 && !arg.contains('\0')),
            "Invalid MCP arguments"
        );
        ensure!(
            self.env.len() <= 32
                && self.env.iter().all(|(key, value)| {
                    !key.is_empty()
                        && key.len() <= 128
                        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                        && value.len() <= 4096
                        && !value.contains('\0')
                }),
            "Invalid MCP environment"
        );
        if self.inherit_managed_binding {
            ensure!(
                command.canonicalize()? == std::env::current_exe()?.canonicalize()?
                    && self.args == ["serve", "--role", "executor"]
                    && self.cwd.is_none()
                    && self.allow.iter().all(|name| matches!(
                        name.as_str(),
                        "repository_graph_status" | "repository_search" | "repository_context"
                    ))
                    && [
                        crate::agent_id::ENV_PROJECT_ROOT,
                        crate::agent_id::ENV_AGENT_ID,
                        crate::agent_id::ENV_TASK_ID,
                        crate::agent_id::ENV_RUN_ID,
                        crate::agent_id::ENV_BASELINE_TREE
                    ]
                    .iter()
                    .all(|name| !self.env.contains_key(*name)),
                "Managed binding is only available to the read-only Ferrus graph peer"
            );
        }

        Ok(())
    }
}

/// The same rule as the model provider: HTTPS, or plain HTTP to this machine. A URL holds no
/// credentials, since there is nothing here to keep them out of errors and logs.
pub(super) fn http_url(raw: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(raw).map_err(|_| anyhow::anyhow!("Invalid MCP server URL"))?;
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)),
        "An MCP server needs HTTPS, or HTTP on this machine"
    );
    ensure!(
        url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "An MCP server URL takes no credentials, query, or fragment"
    );
    Ok(url)
}

pub(super) fn is_loopback(url: &reqwest::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(id: &str) -> ServerConfig {
        ServerConfig {
            id: id.into(),
            command: None,
            url: Some("http://localhost:3000/mcp".into()),
            args: Vec::new(),
            cwd: None,
            enabled: true,
            inherit_managed_binding: false,
            allow: vec!["lookup".into()],
            timeout_ms: default_timeout(),
            env: BTreeMap::new(),
        }
    }

    #[test]
    fn a_server_is_reached_one_way() {
        assert!(validate(&[http("docs")]).is_ok());
        assert!(validate(&[http("docs"), http("docs")]).is_err());

        let mut both = http("docs");
        both.command = std::env::current_exe().ok();
        assert!(validate(&[both]).is_err());

        let mut process_settings = http("docs");
        process_settings.env.insert("A".into(), "b".into());
        assert!(validate(&[process_settings]).is_err());
    }

    #[test]
    fn plain_http_stays_on_this_machine_and_urls_hold_no_secrets() {
        for url in ["http://127.0.0.1:3000/mcp", "https://mcp.example.com/mcp"] {
            assert!(http_url(url).is_ok(), "{url}");
        }

        for url in [
            "http://mcp.example.com/mcp",
            "https://user:pass@mcp.example.com/mcp",
            "https://mcp.example.com/mcp?key=1",
            "file:///etc/passwd",
            "localhost:3000",
        ] {
            assert!(http_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn a_saved_server_reads_back_the_same_and_disabled_ones_are_not_loaded() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = project_config(&dir.path().canonicalize().unwrap());
        assert!(sources(None, path.parent()).is_empty());

        let mut off = http("off");
        off.enabled = false;
        let text = toml::to_string(&Config {
            servers: vec![http("docs"), off],
        })
        .unwrap();
        private::file(&path, true)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        assert_eq!(read(&path).unwrap().len(), 2);
        let loaded = Config::load_scoped(&path, true).unwrap().servers;
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "docs");
        assert_eq!(sources(None, path.parent()), [path]);
    }
}
