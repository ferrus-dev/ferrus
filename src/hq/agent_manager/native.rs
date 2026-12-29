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

/// What a session is to define.
#[cfg(feature = "bridge")]
pub(in crate::hq) struct NativeDefinition {
    pub(in crate::hq) mode: crate::agents::DefinitionMode,
    pub(in crate::hq) prompt: String,
    /// The specification to archive, to review, or to prepare tasks for.
    pub(in crate::hq) spec: Option<String>,
    /// The milestones of `spec`, one task for each. Without them there is one task.
    pub(in crate::hq) milestones: Vec<String>,
}

/// Start a session that proposes definitions and waits for the user's decision on each.
#[cfg(feature = "bridge")]
pub(in crate::hq) async fn spawn_native_definition(
    agent: &dyn SupervisorAgent,
    definition: &NativeDefinition,
    name: &str,
    debug: bool,
    root: PathBuf,
) -> Result<HeadlessHandle> {
    anyhow::ensure!(
        agent.native_definition(),
        "Native definition sessions are unavailable"
    );
    let mut command = agent.spawn_definition(
        definition.mode,
        Some(&definition.prompt),
        definition.milestones.len().max(1),
    )?;
    command.arg("--stdio");
    if let Some(spec) = &definition.spec {
        command.arg("--spec").arg(spec);
    }
    for milestone in &definition.milestones {
        command.arg("--milestone").arg(milestone);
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
