//! List the tools of a server that is not configured yet, so that the user can choose from them.

use super::{
    Launch, UNCHECKED_TOOL, catalog,
    config::{ServerConfig, project_config, to_toml, validate},
    entry, open,
};
use crate::nano::{private, tools::Cancellation};
use anyhow::{Context, Result};
use std::{
    io::Write,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) problem: Option<String>,
}

pub(crate) async fn probe(data_dir: &Path, mut server: ServerConfig) -> Result<Vec<Listed>> {
    // The allowlist is what the answer is for; the proxy only needs it not to be empty.
    server.allow = vec![UNCHECKED_TOOL.into()];
    server.enabled = true;
    validate(std::slice::from_ref(&server))?;
    let draft = Draft::write(data_dir, &server)?;
    let cancellation = Cancellation::default();
    let launch = Launch::Peer { taskless: true };
    let timeout = Duration::from_millis(server.timeout_ms);
    let client = open(&draft.0, &server, &launch, timeout, &cancellation).await?;
    let listed = catalog(&client, timeout, &cancellation).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), client.disconnect()).await;
    Ok(listed?
        .into_iter()
        .map(|tool| Listed {
            name: tool.name.clone(),
            description: tool.descr.clone().unwrap_or_default(),
            problem: entry(0, &server, tool).err().map(|error| error.to_string()),
        })
        .collect())
}

/// The stdio proxy reads its server from a private file. This one lives as long as the probe.
struct Draft(std::path::PathBuf);

impl Draft {
    fn write(data_dir: &Path, server: &ServerConfig) -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = project_config(data_dir).with_extension(format!(
            "{}-{}-{}.probe",
            chrono::Utc::now().timestamp_micros(),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let text = to_toml(vec![server.clone()])?;
        let mut file = private::file(&path, true).context("Cannot prepare the check")?;
        let draft = Self(path);
        file.write_all(text.as_bytes())?;
        Ok(draft)
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
