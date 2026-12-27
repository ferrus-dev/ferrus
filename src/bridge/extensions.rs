//! What a project gives to Nano beside its own tools: MCP servers and skills.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    pub endpoint: Endpoint,
    pub enabled: bool,
    /// The tools the model may call.
    pub allow: Vec<String>,
    /// Configured for every project in the user's own file, and read-only here.
    #[serde(default)]
    pub global: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum Endpoint {
    Http {
        url: String,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        /// The names are shown; the values stay in the owner-only file and read back empty.
        env: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    /// Why Nano cannot use it, when it cannot.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub source: Option<String>,
    /// Installed by `ferrus init`, and neither updated nor removed here.
    pub builtin: bool,
    /// Edited since it was installed from its source.
    pub modified: bool,
    pub problem: Option<String>,
}

/// What a skill URL serves, before anything is written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillPackage {
    pub url: String,
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub files: Vec<String>,
    /// Paths left out, each with the reason.
    pub skipped: Vec<(String, String)>,
    pub instructions: String,
    pub digest: String,
    pub installed: Installed,
}

/// How a package compares to the skill of the same name in the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Installed {
    No,
    Same,
    /// The package would replace the installed copy.
    Different,
}
