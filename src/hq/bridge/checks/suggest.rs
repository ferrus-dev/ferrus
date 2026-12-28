//! A proposal for the checks: one short request to the model of the Supervisor, without tools.

use crate::{
    git,
    nano::{
        agent::{Role, config_path, load_config},
        provider::{
            FinishReason, Message, ModelChoice, ModelRequest, Provider, ProviderError,
            ProviderErrorKind, ProviderEvent, ReasoningEffort,
        },
        providers::client::ModelClient,
    },
};
use anyhow::{Context, Result, bail};
use std::{fmt::Write, io::Read, path::Path, time::Duration};

/// Thinking is asked to be off. A server that thinks anyway needs room for it.
const OUTPUT_TOKENS: u64 = 8_000;
const TIMEOUT: Duration = Duration::from_secs(180);
const ATTEMPTS: usize = 2;
const PATHS: usize = 80;
const MANIFESTS: usize = 8;
const MANIFEST_BYTES: u64 = 3 * 1024;

const PROMPT: &str = r#"You write the checks of a software project. After each change of a coding agent, these commands run in the root of the project, in this order. A command that fails sends the change back.

Answer with TOML and nothing else, in this form:

# <what they check, in a few words>
[checks]
commands = [
  "<command>",
]

- What the user wrote comes first: a comment there says which checks they want. Keep their comments
- Otherwise go by the files of the project
- Two to five commands, the fastest first: formatting, lint, build or types, tests
- Use tools that come with the language or that the project already has
- A command ends by itself, changes no file, and asks for nothing. Formatting is only checked
- With neither a wish nor a known language, the list is empty"#;

/// Checks for this project, or for what the comments in `written` ask for. Nothing is saved.
pub(in crate::hq::bridge) async fn suggest(root: &Path, written: &str) -> Result<String> {
    let project = {
        let root = root.to_path_buf();
        tokio::task::spawn_blocking(move || describe(&root)).await?
    };
    let request = format!("What the user wrote:\n{}\n\n{project}", written.trim());
    match tokio::time::timeout(TIMEOUT, ask(&request)).await {
        Ok(table) => table,
        Err(_) => bail!("The model did not answer in {} seconds", TIMEOUT.as_secs()),
    }
}

async fn ask(request: &str) -> Result<String> {
    let config = load_config(&config_path(None)?, Role::Supervisor, None)
        .context("Set up the model in Settings first")?;
    let own = ModelChoice {
        provider: config.access.id.clone(),
        model: config.model.clone(),
        reasoning_effort: config.reasoning_effort,
    };
    let mut provider = ModelClient::new(config)?;
    let mut quick = true;
    let mut correction = String::new();
    let mut attempt = 0;
    loop {
        provider.choose(ModelChoice {
            reasoning_effort: if quick {
                Some(ReasoningEffort::None)
            } else {
                own.reasoning_effort
            },
            ..own.clone()
        });
        let text = match complete(&mut provider, format!("{request}{correction}")).await {
            Ok(text) => text,
            // Not every server lets a model answer without thinking.
            Err(error) if quick && may_be_the_effort(&error) => {
                quick = false;
                continue;
            }
            Err(error) => bail!("The model did not answer: {}", words(&error)),
        };
        let table = table_in(&text);
        match super::commands(table) {
            Ok(_) => return Ok(format!("{}\n", table.trim())),
            Err(error) => {
                attempt += 1;
                if attempt == ATTEMPTS {
                    bail!("The model did not write checks that can be used: {error}");
                }
                correction =
                    format!("\n\nYour last answer was refused:\n{text}\n\nThe reason: {error}");
            }
        }
    }
}

async fn complete(provider: &mut ModelClient, request: String) -> Result<String, ProviderError> {
    provider
        .start(ModelRequest {
            messages: vec![
                Message::System {
                    text: PROMPT.into(),
                },
                Message::User { text: request },
            ],
            tools: Vec::new(),
            max_output_tokens: OUTPUT_TOKENS,
        })
        .await?;
    while let Some(event) = provider.next_event().await? {
        if let ProviderEvent::Completed { response, .. } = event {
            return match response.finish {
                FinishReason::Length => {
                    Err(ProviderError::new(ProviderErrorKind::ResponseLimit, false))
                }
                _ => Ok(response.text),
            };
        }
    }
    Err(ProviderError::new(
        ProviderErrorKind::TruncatedStream,
        false,
    ))
}

fn may_be_the_effort(error: &ProviderError) -> bool {
    use ProviderErrorKind::*;
    !matches!(
        error.kind,
        Transport | Timeout | RateLimited | Authentication
    )
}

fn words(error: &ProviderError) -> &'static str {
    match error.kind {
        ProviderErrorKind::Transport => "its server cannot be reached",
        ProviderErrorKind::Timeout => "its server took too long",
        ProviderErrorKind::RateLimited => "its server is busy, try again later",
        ProviderErrorKind::Authentication => "its server did not accept the API key",
        ProviderErrorKind::ResponseLimit => "its answer was too long",
        ProviderErrorKind::TruncatedStream => "its answer broke off",
        ProviderErrorKind::ContextOverflow => "the request is too long for it",
        ProviderErrorKind::Protocol | ProviderErrorKind::Unsupported => {
            "its server refused the request"
        }
    }
}

/// Models put TOML in a fence, and some leave their thoughts above it.
fn table_in(text: &str) -> &str {
    let text = text.rsplit_once("</think>").map_or(text, |(_, text)| text);
    let Some((_, fenced)) = text.split_once("```") else {
        return text.trim();
    };
    let fenced = fenced.split_once('\n').map_or(fenced, |(_, text)| text);
    fenced.split("```").next().unwrap_or(fenced).trim()
}

/// The names of the files, and the beginning of those that say how the project is built.
fn describe(root: &Path) -> String {
    let mut paths = paths(root);
    paths.retain(|path| !path.starts_with('.') || path.starts_with(".github/workflows/"));
    paths.sort_by_key(|path| (path.matches('/').count(), path.clone()));
    let mut text = String::from("The files of the project:\n");
    for path in paths.iter().take(PATHS) {
        let _ = writeln!(text, "{path}");
    }
    if paths.is_empty() {
        text.push_str("none\n");
    } else if paths.len() > PATHS {
        let _ = writeln!(text, "and {} more", paths.len() - PATHS);
    }

    for path in paths
        .iter()
        .filter(|path| is_manifest(path))
        .take(MANIFESTS)
    {
        if let Some(beginning) = beginning(&root.join(path)) {
            let _ = write!(text, "\n{path}:\n{}\n", beginning.trim_end());
        }
    }
    text
}

fn paths(root: &Path) -> Vec<String> {
    let listed = [
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    if let Ok(listed) = git::output(root, &listed) {
        return String::from_utf8_lossy(&listed)
            .split_terminator('\0')
            .map(str::to_owned)
            .collect();
    }

    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

fn is_manifest(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let known = [
        "Cargo.toml",
        "CMakeLists.txt",
        "Gemfile",
        "Makefile",
        "build.gradle",
        "build.gradle.kts",
        "composer.json",
        "deno.json",
        "go.mod",
        "justfile",
        "mix.exs",
        "package.json",
        "pom.xml",
        "pyproject.toml",
        "tox.ini",
    ];
    known.contains(&name)
        || path.starts_with(".github/workflows/")
        || [".csproj", ".fsproj", ".sln", ".slnx"]
            .iter()
            .any(|ending| name.ends_with(ending))
}

fn beginning(path: &Path) -> Option<String> {
    // A link may lead out of the project.
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }

    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MANIFEST_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_with_or_without_a_fence() {
        let table = "# Rust\n[checks]\ncommands = [\"cargo test\"]";
        for answer in [
            table.to_owned(),
            format!("Here you are:\n```toml\n{table}\n```\nRun them often."),
            format!("<think>```\nHm\n```</think>\n{table}\n"),
        ] {
            assert_eq!(table_in(&answer), table);
        }
    }

    #[test]
    fn a_project_is_described_by_its_names_and_manifests_only() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for (path, text) in [
            ("Cargo.toml", "[package]\nname = \"app\""),
            ("src/main.rs", "fn secret() {}"),
            (".env", "KEY=secret"),
            (".ferrus/tasks/t-001.md", "secret"),
            (".github/workflows/ci.yml", "run: make test"),
            ("target/debug/app", "secret"),
            (".gitignore", "target\n"),
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git::output(root, &["init", "-q"]).unwrap();
        let text = describe(root);
        assert!(text.contains("name = \"app\"") && text.contains("make test"));
        assert!(text.contains("src/main.rs\n"));
        for hidden in ["secret", ".env", "target", ".ferrus"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
    }
}
