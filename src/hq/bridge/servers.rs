//! The MCP servers of a project: listed with the user's own, edited in the project's file.

use crate::nano::{
    agent::host_config_path,
    config::Config,
    mcp::{
        config::{self as mcp, MAX_SERVERS, ServerConfig, project_config},
        probe::probe as list_tools,
    },
    private::replace as replace_private,
};
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{Endpoint, McpServer, McpTool};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const PROBE_TIMEOUT_MS: u64 = 30_000;
const CALL_TIMEOUT_MS: u64 = 60_000;

pub(super) fn list(data_dir: &Path) -> Result<Vec<McpServer>> {
    let project = own(data_dir)?;
    Ok(global()?
        .into_iter()
        .map(|server| shown(server, true))
        .chain(project.into_iter().map(|server| shown(server, false)))
        .collect())
}

pub(super) fn save(
    data_dir: &Path,
    server: McpServer,
    replaces: Option<&str>,
) -> Result<Vec<McpServer>> {
    save_with(data_dir, &global()?, server, replaces)?;
    list(data_dir)
}

fn save_with(
    data_dir: &Path,
    global: &[ServerConfig],
    server: McpServer,
    replaces: Option<&str>,
) -> Result<()> {
    let mut servers = own(data_dir)?;
    let position = replaces
        .map(|id| {
            servers
                .iter()
                .position(|server| server.id == id)
                .with_context(|| format!("MCP server {id} does not exist"))
        })
        .transpose()?;
    let mut server = configured(server, position.map(|index| &servers[index]))?;
    server.timeout_ms = CALL_TIMEOUT_MS;
    match position {
        Some(index) => servers[index] = server,
        None => servers.push(server),
    }

    // The files are read together, so names and the total are checked together.
    let all: Vec<_> = global.iter().chain(&servers).collect();
    ensure!(
        all.len() <= MAX_SERVERS,
        "At most {MAX_SERVERS} MCP servers"
    );
    for (index, server) in all.iter().enumerate() {
        ensure!(
            !all[..index].iter().any(|other| other.id == server.id),
            "There is already an MCP server named {}",
            server.id
        );
    }

    mcp::validate(&servers)?;
    write(data_dir, servers)
}

pub(super) fn remove(data_dir: &Path, id: &str) -> Result<Vec<McpServer>> {
    let mut servers = own(data_dir)?;
    let before = servers.len();
    servers.retain(|server| server.id != id);
    ensure!(servers.len() < before, "MCP server {id} does not exist");
    write(data_dir, servers)?;
    list(data_dir)
}

pub(super) async fn probe(data_dir: &Path, server: McpServer) -> Result<Vec<McpTool>> {
    let existing = own(data_dir)?;
    let existing = existing.iter().find(|known| known.id == server.id);
    let mut server = configured(server, existing)?;
    server.timeout_ms = PROBE_TIMEOUT_MS;
    Ok(list_tools(data_dir, server)
        .await?
        .into_iter()
        .map(|tool| McpTool {
            name: tool.name,
            description: tool.description,
            problem: tool.problem,
        })
        .collect())
}

fn write(data_dir: &Path, servers: Vec<ServerConfig>) -> Result<()> {
    let text = mcp::to_toml(servers)?;
    replace_private(&project_config(data_dir), text.as_bytes())
}

fn own(data_dir: &Path) -> Result<Vec<ServerConfig>> {
    let path = project_config(data_dir);
    if path.symlink_metadata().is_err() {
        return Ok(Vec::new());
    }

    mcp::read(&path).with_context(|| format!("Cannot read {}", path.display()))
}

/// The servers of `mcp_config_file`, the user's own file for every project.
fn global() -> Result<Vec<ServerConfig>> {
    let path = host_config_path()?;
    if !path.try_exists()? {
        return Ok(Vec::new());
    }

    match Config::load(&path)?.mcp_config_file {
        Some(path) => mcp::read(&path),
        None => Ok(Vec::new()),
    }
}

fn shown(server: ServerConfig, global: bool) -> McpServer {
    let endpoint = match (server.url, server.command) {
        (Some(url), _) => Endpoint::Http { url },
        (None, command) => Endpoint::Stdio {
            command: command
                .map(|command| command.display().to_string())
                .unwrap_or_default(),
            args: server.args,
            env: server
                .env
                .into_keys()
                .map(|key| (key, String::new()))
                .collect(),
        },
    };
    McpServer {
        id: server.id,
        endpoint,
        enabled: server.enabled,
        allow: server.allow,
        global,
    }
}

/// `known` is the saved server this one stands for: environment values read back empty, so an
/// empty value keeps the saved one.
fn configured(server: McpServer, known: Option<&ServerConfig>) -> Result<ServerConfig> {
    let mut config = ServerConfig {
        id: server.id.trim().into(),
        command: None,
        url: None,
        args: Vec::new(),
        cwd: None,
        enabled: server.enabled,
        inherit_managed_binding: false,
        allow: server.allow,
        timeout_ms: CALL_TIMEOUT_MS,
        env: BTreeMap::new(),
    };
    match server.endpoint {
        Endpoint::Http { url } => config.url = Some(url.trim().into()),
        Endpoint::Stdio { command, args, env } => {
            config.command = Some(resolve(command.trim())?);
            config.args = args;
            config.env = env;
            for (key, value) in &mut config.env {
                if value.is_empty()
                    && let Some(saved) = known.and_then(|known| known.env.get(key))
                {
                    value.clone_from(saved);
                }
            }

            // The process inherits nothing, and launchers such as npx need these two.
            for key in ["PATH", "HOME"] {
                if !config.env.contains_key(key)
                    && let Ok(value) = std::env::var(key)
                {
                    config.env.insert(key.into(), value);
                }
            }
        }
    }

    Ok(config)
}

/// The configuration names an absolute program; people name one they would type.
fn resolve(command: &str) -> Result<PathBuf> {
    ensure!(!command.is_empty(), "Enter the command of the MCP server");
    let path = Path::new(command);
    if path.is_absolute() {
        return Ok(path.into());
    }

    ensure!(
        path.components().count() == 1,
        "Enter a program name or its absolute path"
    );
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|directory| directory.is_absolute())
        .flat_map(|directory| {
            let plain = directory.join(command);
            let extensions: &[&str] = if cfg!(windows) { &["exe", "cmd"] } else { &[] };
            extensions
                .iter()
                .map(|extension| plain.with_extension(extension))
                .chain([plain.clone()])
                .collect::<Vec<_>>()
        })
        .find(|path| path.is_file())
        .with_context(|| format!("{command} is not on PATH"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(id: &str) -> McpServer {
        McpServer {
            id: id.into(),
            endpoint: Endpoint::Http {
                url: "http://localhost:3000/mcp".into(),
            },
            enabled: true,
            allow: vec!["lookup".into()],
            global: false,
        }
    }

    fn stdio(id: &str, token: &str) -> McpServer {
        McpServer {
            endpoint: Endpoint::Stdio {
                command: std::env::current_exe().unwrap().display().to_string(),
                args: vec!["--stdio".into()],
                env: BTreeMap::from([("TOKEN".into(), token.into())]),
            },
            ..http(id)
        }
    }

    #[test]
    fn servers_are_saved_renamed_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        save_with(&root, &[], http("docs"), None).unwrap();
        assert!(save_with(&root, &[], http("docs"), None).is_err());
        assert!(save_with(&root, &[], http("other"), Some("missing")).is_err());

        let taken = configured(http("shared"), None).unwrap();
        assert!(save_with(&root, &[taken], http("shared"), None).is_err());

        save_with(&root, &[], http("manual"), Some("docs")).unwrap();
        let ids: Vec<_> = own(&root).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["manual"]);
    }

    #[test]
    fn environment_values_stay_in_the_file_and_an_empty_one_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        save_with(&root, &[], stdio("local", "secret"), None).unwrap();

        let read = shown(own(&root).unwrap().remove(0), false);
        let Endpoint::Stdio { env, .. } = &read.endpoint else {
            panic!("expected a stdio server");
        };
        assert_eq!(env["TOKEN"], "");
        assert!(env.contains_key("PATH"));

        save_with(&root, &[], read, Some("local")).unwrap();
        assert_eq!(own(&root).unwrap()[0].env["TOKEN"], "secret");
        assert!(crate::nano::private::read_only_file(&project_config(&root)).is_ok());
    }

    #[test]
    fn a_program_is_found_by_name_and_a_relative_path_is_refused() {
        assert!(resolve("bin/server").is_err());
        assert!(resolve("").is_err());
        assert!(resolve("no-such-program-anywhere").is_err());
        #[cfg(unix)]
        assert!(resolve("sh").unwrap().is_absolute());
    }
}
