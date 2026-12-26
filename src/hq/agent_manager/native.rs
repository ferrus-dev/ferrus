//! Nano conversations without a task, served over pipes.

use super::*;

pub(in crate::hq) async fn spawn_native_interactive_executor_with_env(
    agent: &dyn ExecutorAgent,
    name: &str,
    index: u32,
    debug: bool,
    env: Vec<(&'static str, String)>,
    workspace: Option<HeadlessWorkspace>,
) -> Result<HeadlessHandle> {
    anyhow::ensure!(
        agent.capabilities().native && agent.capabilities().interactive,
        "Native interactive Executor is unavailable"
    );
    agent.validate_interactive_launch(ROLE_EXECUTOR, index)?;
    let mut command = agent.spawn_with_index(AgentRunMode::Interactive { prompt: None }, index)?;
    if !env
        .iter()
        .any(|(key, value)| *key == ENV_TASK_ID && !value.is_empty())
    {
        command.arg("--taskless");
        command
            .env_remove(ENV_TASK_ID)
            .env_remove(ENV_BASELINE_TREE);
    }

    spawn_headless(HeadlessSpawn {
        agent_type: agent.name(),
        command,
        prompt_transport: HeadlessPromptTransport::Jsonl,
        role: ROLE_EXECUTOR,
        name,
        prompt: "",
        debug,
        env,
        workspace,
    })
    .await
}

/// Start a session that proposes definitions and waits for the user's decision on each.
#[cfg(feature = "bridge")]
pub(in crate::hq) async fn spawn_native_definition(
    agent: &dyn SupervisorAgent,
    mode: crate::agents::DefinitionMode,
    prompt: &str,
    spec: Option<&str>,
    name: &str,
    debug: bool,
    root: PathBuf,
) -> Result<HeadlessHandle> {
    anyhow::ensure!(
        agent.native_definition(),
        "Native definition sessions are unavailable"
    );
    let mut command = agent.spawn_definition(mode, Some(prompt), 1)?;
    command.arg("--stdio");
    if let Some(spec) = spec {
        command.arg("--spec").arg(spec);
    }

    spawn_headless(HeadlessSpawn {
        agent_type: agent.name(),
        command,
        prompt_transport: HeadlessPromptTransport::Jsonl,
        role: ROLE_SUPERVISOR,
        name,
        prompt: "",
        debug,
        env: vec![(crate::agent_id::ENV_AGENT_ID, name.to_owned())],
        workspace: Some(HeadlessWorkspace {
            workspace_dir: root.clone(),
            project_root: root,
        }),
    })
    .await
}
