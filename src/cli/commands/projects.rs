//! List the projects of the machine-local Ferrus registry, and delete one.

use anyhow::Result;
use clap::Subcommand;

use crate::{project, runtime_table};

#[derive(Debug, Subcommand)]
pub enum ProjectsCommand {
    /// List projects registered under ~/.ferrus/projects.
    List {
        /// Print one JSON array instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Delete what Ferrus keeps about a project, for good. Its files stay.
    ///
    /// Nothing asks for confirmation: that is for the desktop application, which runs this.
    #[command(hide = true)]
    Delete { id: String },
}

pub async fn run(command: ProjectsCommand) -> Result<()> {
    match command {
        ProjectsCommand::List { json: false } => list().await,
        ProjectsCommand::List { json: true } => list_json().await,
        ProjectsCommand::Delete { id } => {
            println!("Deleted {}", project::delete_project(&id).await?);
            Ok(())
        }
    }
}

async fn list() -> Result<()> {
    let projects = project::list_registered_projects().await?;
    for line in runtime_table::project_lines(&projects) {
        println!("{line}");
    }

    Ok(())
}

/// Entries whose metadata cannot be read are left out: there is no workspace to open.
async fn list_json() -> Result<()> {
    let mut projects = Vec::new();
    for project in project::list_registered_projects().await? {
        let (Some(name), Some(workspace)) = (project.name, project.workspace_dir) else {
            continue;
        };
        projects.push(ferrus::bridge::Project {
            id: project.id,
            name,
            available: tokio::fs::metadata(&workspace)
                .await
                .is_ok_and(|metadata| metadata.is_dir()),
            workspace,
            last_opened_at: project.last_opened_at,
        });
    }

    println!("{}", serde_json::to_string(&projects)?);
    Ok(())
}
