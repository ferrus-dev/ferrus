//! The skills of a workspace, as a direct conversation is told about them.
//!
//! The model sees each name and description, and loads the instructions of the one a task calls for
//! with `load_instructions`. A managed run is not offered them: its task names what it needs.

use super::workspace::instruction_file;
use anyhow::{Context, Result};
use std::{collections::BTreeMap, path::Path};

/// What the Agent Skills format allows.
const MAX_DESCRIPTION_CHARS: usize = 1024;
const MAX_VERSION_CHARS: usize = 64;
const DIRECTORY: &str = ".agents/skills";
const MAX_LISTED: usize = 48;
const LISTED_DESCRIPTION_CHARS: usize = 400;
/// Instructions for managed roles, which a direct conversation does not have.
const MANAGED: [&str; 2] = ["ferrus-executor", "ferrus-supervisor"];

/// One line for each skill that can be loaded, or `None` when there are none.
pub(super) fn catalog(workspace: &Path, file_bytes: usize) -> Option<String> {
    let mut names: Vec<_> = std::fs::read_dir(workspace.join(DIRECTORY))
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && !MANAGED.contains(&name.as_str()))
        .collect();
    names.sort_unstable();
    let skills: Vec<_> = names
        .into_iter()
        .filter_map(|name| {
            let path = format!("{DIRECTORY}/{name}/SKILL.md");
            let (text, _) = instruction_file(workspace, &path, file_bytes).ok()??;
            let header = Header::parse(&text).ok()?;
            let words: Vec<_> = header.description.split_whitespace().collect();
            Some(format!(
                "- {name}: {}",
                shorten(&words.join(" "), LISTED_DESCRIPTION_CHARS)
            ))
        })
        .take(MAX_LISTED)
        .collect();
    (!skills.is_empty()).then(|| {
        format!(
            "Skills of this workspace. When a request matches a description, load that skill by name with load_instructions before you start. Files a skill refers to are under {DIRECTORY}/<name>/.\n{}",
            skills.join("\n")
        )
    })
}

/// The frontmatter fields Ferrus uses.
#[derive(Debug, PartialEq)]
pub(crate) struct Header {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) version: Option<String>,
}

/// The frontmatter and the instructions after it.
pub(crate) fn split(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }

    None
}

impl Header {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let (yaml, _) = split(text).context(
            "SKILL.md does not start with frontmatter between --- lines. For a file on GitHub, give the URL of the raw file",
        )?;
        let mut fields = fields(yaml);
        let mut take = |name: &str| fields.remove(name).filter(|value| !value.is_empty());
        let name = take("name").context("SKILL.md has no name")?;
        let description = take("description").context("SKILL.md has no description")?;
        let version = take("version")
            .or_else(|| take("metadata.version"))
            .or_else(|| {
                fields
                    .into_iter()
                    .find(|(key, value)| {
                        key.starts_with("metadata.")
                            && key.ends_with("-version")
                            && !value.is_empty()
                    })
                    .map(|(_, value)| value)
            });
        Ok(Self {
            name,
            description: shorten(&description, MAX_DESCRIPTION_CHARS),
            version: version.map(|version| shorten(&version, MAX_VERSION_CHARS)),
        })
    }
}

fn shorten(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

/// The scalar fields of the YAML that skill files use: `key: value` lines, quoted or folded over
/// indented lines, and one level of nesting, reported as `parent.key`.
fn fields(yaml: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let mut lines = yaml.lines().peekable();
    let mut parent = None;
    while let Some(line) = lines.next() {
        let indent = indent(line);
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', '-']) {
            continue;
        }

        let Some((key, value)) = line
            .split_once(": ")
            .or_else(|| line.strip_suffix(':').map(|key| (key, "")))
        else {
            continue;
        };
        let value = value.trim();
        if indent == 0 {
            parent = None;
            if value.is_empty() {
                parent = Some(key.to_owned());
                continue;
            }
        }

        let block = value.starts_with(['|', '>']);
        let mut parts = if block { Vec::new() } else { vec![value] };
        while let Some(next) = lines.next_if(|next| self::indent(next) > indent) {
            parts.push(next.trim());
        }

        let value = parts.join(if value.starts_with('|') { "\n" } else { " " });
        let key = match (&parent, indent) {
            (Some(parent), 1..) => format!("{parent}.{key}"),
            _ => key.to_owned(),
        };
        fields.insert(key, if block { value } else { unquote(&value) });
    }

    fields
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn unquote(value: &str) -> String {
    let inside = |quote: char| {
        value
            .strip_prefix(quote)
            .and_then(|value| value.strip_suffix(quote))
    };
    if let Some(value) = inside('"') {
        value.replace("\\\"", "\"").replace("\\\\", "\\")
    } else if let Some(value) = inside('\'') {
        value.replace("''", "'")
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_is_read_in_the_forms_skills_use() {
        let text = "---\nname: demo\ndescription: >-\n  Folded over\n  two lines: yes\nlicense: MIT\nmetadata:\n  svir-version: \"0.2.5\"\n  edition: \"2024\"\n---\nBody";
        assert_eq!(
            Header::parse(text).unwrap(),
            Header {
                name: "demo".into(),
                description: "Folded over two lines: yes".into(),
                version: Some("0.2.5".into()),
            }
        );

        let quoted =
            "---\r\nname: \"demo\"\r\ndescription: 'It''s quoted: here'\r\n---\r\nBody\r\n";
        let header = Header::parse(quoted).unwrap();
        assert_eq!(header.description, "It's quoted: here");
        assert_eq!(header.version, None);
        assert!(Header::parse("---\nname: demo\n---\n").is_err());
        assert!(Header::parse("# No frontmatter").is_err());
    }

    #[test]
    fn the_catalog_lists_only_skills_that_can_be_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(catalog(&root, 1024), None);

        for (name, text) in [
            (
                "demo",
                "---\nname: demo\ndescription: Shows\n---\nBody".to_owned(),
            ),
            ("broken", "No frontmatter".to_owned()),
            (
                "long",
                format!("---\nname: long\ndescription: x\n---\n{}", "x".repeat(1024)),
            ),
            (
                "ferrus-executor",
                "---\nname: ferrus-executor\ndescription: x\n---\n".to_owned(),
            ),
        ] {
            let directory = root.join(DIRECTORY).join(name);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("SKILL.md"), text).unwrap();
        }

        let catalog = catalog(&root, 1024).unwrap();
        assert!(catalog.ends_with("\n- demo: Shows"), "{catalog}");
    }
}
