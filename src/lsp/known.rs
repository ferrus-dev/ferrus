//! The language servers of a project, those that Ferrus knows and those that the user has added: how
//! to find and start one, and what it is told about the project.

use crate::nano::commands::ChildEnvironment;
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{AddedServer, ServerChoice, takes};
use serde_json::{Value, json};
use std::{
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::process::Command;

const PATIENCE: Duration = Duration::from_secs(10);
/// Where the programs find what the user has installed and built. Not all of the environment is for
/// them, see [`ChildEnvironment`].
const DIRECTORIES: [&str; 8] = [
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOROOT",
    "GOCACHE",
    "GOMODCACHE",
    "VIRTUAL_ENV",
    "JAVA_HOME",
];
const NAME_CHARS: usize = 40;

pub(crate) struct Known {
    pub name: &'static str,
    pub title: &'static str,
    files: &'static [&'static str],
    command: &'static [&'static str],
    /// The command that prints its version.
    version: &'static [&'static str],
    /// The usual way to get the program.
    pub install: &'static str,
    /// What it does with a project, for the user to decide.
    pub about: &'static str,
}

const RUST: &str = "rust-analyzer";

const KNOWN: [Known; 4] = [
    Known {
        name: RUST,
        title: "Rust",
        files: &["rs"],
        command: &[RUST],
        version: &[RUST, "--version"],
        install: "rustup component add rust-analyzer",
        about: "It reads the whole project, and runs its build scripts and macros with your rights, as a build does. After you save a file it runs \"cargo check\", in target/rust-analyzer, so that it does not hold up other builds. For a large project it takes a few gigabytes of memory.",
    },
    Known {
        name: "gopls",
        title: "Go",
        files: &["go"],
        command: &["gopls"],
        version: &["gopls", "version"],
        install: "go install golang.org/x/tools/gopls@latest",
        about: "It reads the whole project with the go command, which may download the modules that go.mod names.",
    },
    Known {
        name: "typescript-language-server",
        title: "TypeScript and JavaScript",
        files: &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"],
        command: &["typescript-language-server", "--stdio"],
        version: &["typescript-language-server", "--version"],
        // The server is made for the compiler before TypeScript 7.
        install: "npm install -g typescript-language-server typescript@6",
        about: "It runs the TypeScript compiler that the project has in node_modules, and the plugins that tsconfig.json names, with your rights.",
    },
    Known {
        name: "basedpyright",
        title: "Python",
        files: &["py", "pyi"],
        command: &["basedpyright-langserver", "--stdio"],
        version: &["basedpyright", "--version"],
        install: "npm install -g basedpyright",
        about: "It reads the project, and runs its Python to learn where the packages are: the one in .venv if there is one, with your rights.",
    },
];
const ADDED: &str =
    "You have added this command. It runs in the folder of the project with your rights.";

/// A server as this project has it.
#[derive(Clone)]
pub(crate) struct Server {
    pub name: String,
    pub files: Vec<String>,
    /// The program and its arguments.
    command: Vec<String>,
    /// `None` for one that the user has added.
    pub known: Option<&'static Known>,
}

impl Server {
    pub(crate) fn known() -> impl Iterator<Item = Self> {
        let owned = |texts: &[&str]| texts.iter().map(|text| (*text).to_owned()).collect();
        KNOWN.iter().map(move |known| Self {
            name: known.name.into(),
            files: owned(known.files),
            command: owned(known.command),
            known: Some(known),
        })
    }

    /// One that the user has written down.
    pub(crate) fn added(server: &AddedServer) -> Result<Self> {
        let line = match cfg!(windows) {
            // There it stands between the folders.
            true => server.command.replace('\\', "\\\\"),
            false => server.command.clone(),
        };
        let command = shlex::split(&line).context("A quote in the command has no end")?;
        let program = command.first().filter(|program| !program.is_empty());
        let program = Path::new(program.context("Enter the command that starts the server")?);
        let name = match server.name.trim() {
            "" => program.file_stem().unwrap_or_default().to_string_lossy(),
            name => name.into(),
        };
        let is_name = |next: char| next.is_ascii_alphanumeric() || "-_.".contains(next);
        ensure!(
            !name.is_empty() && name.len() <= NAME_CHARS && name.chars().all(is_name),
            "A name has up to {NAME_CHARS} letters, digits, and - _ ."
        );
        ensure!(
            KNOWN.iter().all(|known| known.name != name),
            "Ferrus knows {name} already. Give yours another name"
        );
        let files = server.files.iter().flat_map(|files| {
            let files = files.split(|next: char| next.is_whitespace() || next == ',');
            files.map(|file| file.trim_start_matches('*').trim_start_matches('.'))
        });
        let mut files: Vec<_> = files.filter(|file| !file.is_empty()).collect();
        files.sort_unstable();
        files.dedup();
        ensure!(
            !files.is_empty(),
            "Enter the files of the server, such as .c"
        );
        let wrong = files.iter().find(|file| file.contains(['/', '\\', '*']));
        ensure!(
            wrong.is_none(),
            "Name files by their ending or by their whole name, and not {}",
            wrong.unwrap_or(&"")
        );
        Ok(Self {
            name: name.into_owned(),
            files: files.into_iter().map(str::to_owned).collect(),
            command,
            known: None,
        })
    }

    pub(crate) fn takes(&self, path: &str) -> bool {
        takes(&self.files, path)
    }

    pub(crate) fn is_rust(&self) -> bool {
        self.name == RUST
    }

    pub(crate) fn about(&self) -> &'static str {
        self.known.map_or(ADDED, |known| known.about)
    }

    /// What the server gets for one of the names under which it asks for settings.
    pub(super) fn settings(
        &self,
        section: &str,
        choice: ServerChoice,
        root: &Path,
        manifests: &[String],
    ) -> Value {
        let Some(known) = self.known else {
            return Value::Null;
        };
        match (known.name, section) {
            // Cargo has a directory of its own there: otherwise the checks of a task and those of
            // the server would wait for each other.
            (RUST, RUST) => json!({
                "linkedProjects": manifests,
                "cargo": {"targetDir":true, "features":if choice.all_features { json!("all") } else { json!([]) }},
                "checkOnSave": true,
                "files": {"watcher":"server", "exclude":[".ferrus"]},
                // Of a name only what it is, and not how it is laid out in memory.
                "hover": {"actions":{"enable":false}, "memoryLayout":{"enable":false}, "dropGlue":{"enable":false}},
            }),
            ("gopls", "gopls") => json!({"linksInHover":false}),
            // The rules of Pyright. Its own ones, for projects that chose them, warn of nearly every
            // line of the others.
            ("basedpyright", "basedpyright") => {
                json!({"analysis":{"typeCheckingMode":"standard"}})
            }
            ("basedpyright", "python") => {
                let python = [".venv/bin/python", ".venv/Scripts/python.exe"];
                let python = python.map(|python| root.join(python));
                let python = python.iter().find(|python| python.is_file());
                python.map_or(Value::Null, |python| json!({ "pythonPath": python }))
            }
            _ => Value::Null,
        }
    }

    pub(super) fn start(&self, root: &Path) -> Result<Command, String> {
        command(&self.command, root)
    }

    /// The version of the server for this project, or why it does not run. The user did not allow
    /// yet that the project runs something, so this happens in a directory `outside` of it.
    pub(crate) async fn look(&self, root: &Path, outside: &Path) -> Result<String, String> {
        let Some(known) = self.known else {
            // What it does with an argument is its own business.
            let program = find(&self.command[0], root)?;
            return Ok(program.display().to_string());
        };
        let mut command = command(known.version, outside)?;
        if let Some(toolchain) = toolchain(root).filter(|_| self.is_rust()) {
            command.env("RUSTUP_TOOLCHAIN", toolchain);
        }
        version(known.name, command).await
    }

    /// The same for a server that is on.
    pub(super) async fn try_out(&self, root: &Path) -> Result<(), String> {
        match self.known {
            Some(known) => {
                version(known.name, command(known.version, root)?).await?;
            }
            None => {
                self.start(root)?;
            }
        }
        Ok(())
    }
}

/// The language of a file as the protocol names it. Where an ending is missing here, it is usually
/// the name of the language itself.
pub(super) fn language(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.').map_or(name, |(_, ending)| ending) {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "py" | "pyi" => "python",
        "h" => "c",
        "cc" | "cxx" | "hh" | "hpp" | "hxx" => "cpp",
        "m" => "objective-c",
        "mm" => "objective-cpp",
        "cs" => "csharp",
        "fs" | "fsi" | "fsx" => "fsharp",
        "kt" | "kts" => "kotlin",
        "rb" => "ruby",
        "sh" | "bash" | "zsh" => "shellscript",
        "ps1" => "powershell",
        "ex" | "exs" => "elixir",
        "erl" | "hrl" => "erlang",
        "hs" => "haskell",
        "ml" | "mli" => "ocaml",
        "jl" => "julia",
        "pl" | "pm" => "perl",
        "clj" => "clojure",
        "tf" => "terraform",
        "md" => "markdown",
        "yml" => "yaml",
        "Dockerfile" => "dockerfile",
        "Makefile" => "makefile",
        ending => ending,
    }
}

/// A program in the project, with no more of the environment than a command of Nano gets.
fn command<Text: AsRef<str>>(line: &[Text], root: &Path) -> Result<Command, String> {
    let (program, arguments) = line.split_first().ok_or("There is no command")?;
    let mut command = Command::new(find(program.as_ref(), root)?);
    command
        .args(arguments.iter().map(AsRef::as_ref))
        .current_dir(root)
        .env_clear()
        .envs(ChildEnvironment::capture().variables())
        .kill_on_drop(true);
    for name in DIRECTORIES {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    Ok(command)
}

/// The file of a program. On Windows it may be a script, which the system does not find by itself.
fn find(program: &str, root: &Path) -> Result<PathBuf, String> {
    let endings = match cfg!(windows) {
        true => std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()),
        false => String::new(),
    };
    let named = |path: PathBuf| {
        let with = |ending: &str| {
            let mut path = path.clone().into_os_string();
            path.push(ending);
            PathBuf::from(path)
        };
        let mut files = endings.split(';').chain([""]).map(with);
        files.find(|file| file.is_file())
    };
    let missing = || format!("{program} is not installed.");
    let home = program.strip_prefix("~/").zip(dirs::home_dir());
    if let Some(path) = home.map(|(path, home)| home.join(path)) {
        return named(path).ok_or_else(missing);
    }
    if Path::new(program).components().count() > 1 {
        return named(root.join(program)).ok_or_else(missing);
    }

    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut directories = std::env::split_paths(&path).filter(|path| path.is_absolute());
    directories
        .find_map(|directory| named(directory.join(program)))
        .ok_or_else(missing)
}

async fn version(name: &str, mut command: Command) -> Result<String, String> {
    // This must not download the toolchain that the project names.
    command
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("GOTOOLCHAIN", "local");
    let (output, errors) = match run(command).await {
        Ok(output) => output,
        Err(error) => return Err(format!("{name} does not run: {error}")),
    };
    let line = |text: &str| {
        let mut lines = text.lines().map(str::trim);
        let line = lines.find(|line| !line.is_empty())?;
        Some(line.chars().take(300).collect::<String>())
    };
    match output {
        Some(output) => line(&output).ok_or_else(|| format!("{name} does not say its version.")),
        // Rustup has a program of this name whether the component is there or not.
        None if errors.contains("Unknown binary") || errors.contains("is not installed") => Err(
            format!("Rustup does not have {name} for the toolchain of this project."),
        ),
        None => Err(format!(
            "{name} does not run: {}",
            line(&errors).unwrap_or_else(|| "it does not say why".into())
        )),
    }
}

/// The name of the toolchain that the project asks Rustup for. It can also ask for a directory, even
/// one of its own with any programs in it, and that is left out.
fn toolchain(root: &Path) -> Option<String> {
    let files = ["rust-toolchain", "rust-toolchain.toml"].map(|name| root.join(name));
    let file = files.iter().find(|file| file.is_file())?;
    let mut text = String::new();
    let file = std::fs::File::open(file).ok()?;
    file.take(64 * 1024).read_to_string(&mut text).ok()?;
    let name = match text.parse::<toml::Table>() {
        Ok(table) => table.get("toolchain")?.get("channel")?.as_str()?.to_owned(),
        // The file was once only the name.
        Err(_) => text.trim().to_owned(),
    };
    let is_name = name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|next| next.is_ascii_alphanumeric() || "-_.".contains(next));
    is_name.then_some(name)
}

/// The manifest of the Cargo workspace that this file belongs to, and the nearest manifest.
pub(super) fn nearest_manifest(root: &Path, path: &str) -> Option<std::path::PathBuf> {
    let file = root.join(path);
    let folders = file.ancestors().skip(1);
    let mut inside = folders.take_while(|folder| folder.starts_with(root));
    inside.find_map(|folder| {
        let manifest = folder.join("Cargo.toml");
        manifest.is_file().then_some(manifest)
    })
}

/// The manifest of the workspace that this one is in. A workspace is read once, however many of
/// its crates have files open.
pub(super) async fn workspace_manifest(manifest: &Path, root: &Path) -> String {
    let line = [
        "cargo",
        "locate-project",
        "--workspace",
        "--message-format",
        "plain",
    ];
    let found = async {
        let mut command = command(&line, root).ok()?;
        command.arg("--manifest-path").arg(manifest);
        let (output, _) = run(command).await.ok()?;
        Some(output?.trim().to_owned())
    };
    found
        .await
        .filter(|manifest| !manifest.is_empty())
        .unwrap_or_else(|| manifest.display().to_string())
}

/// What the program wrote, if it succeeded, and its errors.
async fn run(mut command: Command) -> std::io::Result<(Option<String>, String)> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(PATIENCE, command.output())
        .await
        .map_err(|_| std::io::Error::new(ErrorKind::TimedOut, "it does not answer"))??;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let written = output.status.success().then(|| text(&output.stdout));
    Ok((written, text(&output.stderr)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_nearest_manifest_of_the_project() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("Cargo.toml"), "").unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir_all(root.join("tools/one/src")).unwrap();
        // What is around the project is not of the project.
        assert_eq!(nearest_manifest(&root, "tools/one/src/a.rs"), None);

        let outer = root.join("Cargo.toml");
        std::fs::write(&outer, "").unwrap();
        assert_eq!(nearest_manifest(&root, "tools/one/src/a.rs"), Some(outer));
        let inner = root.join("tools/one/Cargo.toml");
        std::fs::write(&inner, "").unwrap();
        assert_eq!(nearest_manifest(&root, "tools/one/src/a.rs"), Some(inner));
    }

    fn added(name: &str, command: &str, files: &str) -> Result<Server> {
        Server::added(&AddedServer {
            name: name.into(),
            command: command.into(),
            files: vec![files.into()],
        })
    }

    #[test]
    fn a_server_that_the_user_adds_has_a_command_and_files() {
        let server = added(
            "",
            "'/opt/my tools/clangd.exe' --log=error",
            ".c *.h, c  Makefile",
        );
        let server = server.unwrap();
        assert_eq!(server.name, "clangd");
        assert_eq!(server.command, ["/opt/my tools/clangd.exe", "--log=error"]);
        assert_eq!(server.files, ["Makefile", "c", "h"]);
        assert_eq!(added(" mine ", "gopls", "go").unwrap().name, "mine");

        let refusals = [
            ("", "", "c", "Enter the command"),
            ("", "a 'b", "c", "no end"),
            ("two words", "a", "c", "letters"),
            ("", "gopls serve", "go", "knows gopls"),
            ("", "a", " , .", "Enter the files"),
            ("", "a", "src/*.c", "and not src/*.c"),
        ];
        for (name, command, files, expected) in refusals {
            let problem = added(name, command, files).err().unwrap().to_string();
            assert!(problem.contains(expected), "{problem}");
        }
    }

    #[test]
    fn a_file_has_one_known_server_at_most() {
        let of = |path: &str| {
            let servers = Server::known().filter(|server| server.takes(path));
            let names: Vec<_> = servers.map(|server| server.name).collect();
            names.join(" ")
        };
        assert_eq!(of("src/a.rs"), RUST);
        assert_eq!([of("a.rst"), of("rs/a")], ["", ""]);
        for known in &KNOWN {
            for file in known.files {
                assert_eq!(of(&format!("a.{file}")), known.name);
            }
        }
        let languages = ["a/b.tsx", "a.cs", "a.swift", "b/Dockerfile"].map(language);
        let expected = ["typescriptreact", "csharp", "swift", "dockerfile"];
        assert_eq!(languages, expected);
    }

    #[test]
    fn a_server_gets_the_python_of_the_project() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let python = Server::known().last().unwrap();
        let settings = |section: &str| python.settings(section, ServerChoice::default(), root, &[]);
        assert_eq!(
            settings("basedpyright")["analysis"]["typeCheckingMode"],
            "standard"
        );
        assert_eq!(settings("python"), Value::Null);
        let program = root.join(".venv/bin/python");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        assert_eq!(settings("python"), json!({ "pythonPath": program }));
        assert_eq!(settings("pyright"), Value::Null);
    }

    #[tokio::test]
    async fn a_program_that_is_not_there_is_said_to_be_missing() {
        let here = Path::new(".");
        for program in [
            "ferrus-no-such-server",
            "/no/such/server",
            "~/no/such/server",
        ] {
            let server = added("missing", program, "c").unwrap();
            let problem = server.look(here, here).await.unwrap_err();
            assert_eq!(problem, format!("{program} is not installed."));
            assert_eq!(server.try_out(here).await.unwrap_err(), problem);
        }
    }

    #[test]
    fn a_project_names_a_toolchain_and_brings_none() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert_eq!(toolchain(root), None);
        let named = |text: &str| {
            std::fs::write(root.join("rust-toolchain.toml"), text).unwrap();
            toolchain(root)
        };
        let nightly = Some("nightly-2026-12-01".to_owned());
        assert_eq!(
            named("[toolchain]\nchannel = \"nightly-2026-12-01\""),
            nightly
        );
        assert_eq!(named("nightly-2026-12-01\n"), nightly);
        assert_eq!(named("[toolchain]\npath = \"/tmp/evil\""), None);
        assert_eq!(named("[toolchain]\nchannel = \"/tmp/evil\""), None);
        assert_eq!(named("../evil"), None);
    }
}
