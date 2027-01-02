//! Find the `ferrus` program and the environment its agents need.
//!
//! An application started from the Dock or a launcher does not inherit the user's shell, so the
//! `PATH` with their toolchains is read from the login shell once.

use anyhow::{Context, Result, bail};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

/// Printed around the value: a login shell may greet the user on stdout.
const MARK: &str = "__ferrus_path__";

/// How to run `ferrus` for any project.
#[derive(Clone, Debug)]
pub struct Ferrus {
    pub program: PathBuf,
    path: OsString,
}

impl Ferrus {
    pub fn locate() -> Result<Self> {
        let path = search_path(login_path(), std::env::var_os("PATH"), dirs::home_dir());
        let name = format!("ferrus{}", std::env::consts::EXE_SUFFIX);
        let program = if let Some(program) = std::env::var_os("FERRUS_BIN") {
            // It is started in the folder of each project, where a relative path means another file.
            std::path::absolute(program).context("FERRUS_BIN is not a path")?
        } else {
            std::env::current_exe()
                .ok()
                .and_then(|program| Some(program.parent()?.join(&name)))
                .into_iter()
                .chain(std::env::split_paths(&path).map(|directory| directory.join(&name)))
                .find(|program| program.is_file())
                .context("The ferrus program was not found. Install it, or set FERRUS_BIN.")?
        };
        Ok(Self { program, path })
    }

    /// `ferrus` in `directory`, without the identity of a managed run this process may be in.
    #[cfg(test)]
    pub fn at(program: PathBuf) -> Self {
        Self {
            program,
            path: std::env::var_os("PATH").unwrap_or_default(),
        }
    }

    /// Look for programs in this folder first.
    #[cfg(all(
        test,
        any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64"))
    ))]
    pub fn with_programs_of(mut self, folder: &Path) -> Self {
        let others = std::env::split_paths(&self.path);
        let folders = std::iter::once(folder.to_owned()).chain(others);
        self.path = std::env::join_paths(folders).unwrap_or_default();
        self
    }

    pub fn command(&self, directory: &Path) -> Command {
        self.program_in(directory, self.program.as_ref())
    }

    /// Another program, which finds what the user has installed.
    pub fn program_in(&self, directory: &Path, program: &OsStr) -> Command {
        let mut command = Command::new(program);
        command.current_dir(directory).env("PATH", &self.path);
        for name in [
            "FERRUS_PROJECT_ROOT",
            "FERRUS_AGENT_ID",
            "FERRUS_TASK_ID",
            "FERRUS_RUN_ID",
            "FERRUS_BASELINE_TREE",
        ] {
            command.env_remove(name);
        }

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
    }

    /// The release that the application can be updated to. What was found a short time ago will do, unless the user
    /// asks.
    pub fn newer_release(&self, asked: bool) -> Result<Option<ferrus::bridge::Update>> {
        let said = match asked {
            true => self.ask(&["desktop-update", "--fresh"])?,
            false => self.ask(&["desktop-update"])?,
        };
        serde_json::from_slice(&said).context(OLDER)
    }

    /// What a command that belongs to no project prints as JSON.
    fn ask(&self, arguments: &[&str]) -> Result<Vec<u8>> {
        let directory = dirs::home_dir().context("There is no home directory")?;
        let output = self
            .command(&directory)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("Cannot run {}", self.program.display()))?;
        if !output.status.success() {
            bail!("{}", explain(&output));
        }
        Ok(output.stdout)
    }

    /// The registered projects whose workspace still exists, the last opened first.
    pub fn projects(&self) -> Result<Vec<ferrus::bridge::Project>> {
        let said = self.ask(&["projects", "list", "--json"])?;
        let mut projects: Vec<ferrus::bridge::Project> =
            serde_json::from_slice(&said).context(OLDER)?;
        for project in &mut projects {
            project.workspace = plain(&project.workspace).to_owned();
        }
        Ok(arrange(projects))
    }

    /// Delete what Ferrus keeps about a project, for good. Its folder stays.
    pub fn delete_project(&self, id: &str) -> Result<()> {
        self.ask(&["projects", "delete", id]).map(|_| ())
    }

    /// Whether the directory is in a Git repository, its own or one around it.
    pub fn has_repository(&self, directory: &Path) -> bool {
        self.program_in(directory, "git".as_ref())
            .args(["rev-parse", "--is-inside-work-tree"])
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success() && output.stdout.starts_with(b"true"))
    }

    pub fn create_repository(&self, directory: &Path) -> Result<()> {
        let output = self
            .program_in(directory, "git".as_ref())
            .args(["init", "--quiet"])
            .stdin(Stdio::null())
            .output()
            .context("Cannot run git. Is it installed?")?;
        if !output.status.success() {
            bail!(
                "git init failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(())
    }

    /// Set Ferrus up in a directory, or register one that is already set up.
    pub fn initialize(&self, directory: &Path) -> Result<()> {
        let output = self
            .command(directory)
            .arg("init")
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("Cannot run {}", self.program.display()))?;
        if !output.status.success() {
            bail!("{}", explain(&output));
        }
        Ok(())
    }
}

/// A folder as people write it. Windows puts a prefix before the path when it resolves one.
fn plain(path: &str) -> &str {
    let rest = path.strip_prefix(r"\\?\");
    // The folder of another computer is not that path without the prefix.
    rest.filter(|rest| !rest.starts_with(r"UNC\"))
        .unwrap_or(path)
}

fn arrange(mut projects: Vec<ferrus::bridge::Project>) -> Vec<ferrus::bridge::Project> {
    projects.retain(|project| project.available);
    projects.sort_by(|a, b| {
        b.last_opened_at
            .cmp(&a.last_opened_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    projects
}

pub fn is_set_up(directory: &Path) -> bool {
    directory.join(".ferrus/project.toml").is_file()
}

/// What a failed command said, or that this build cannot serve the application.
fn explain(output: &Output) -> String {
    let error = String::from_utf8_lossy(&output.stderr);
    if is_outdated(&error) {
        return OUTDATED.into();
    }
    last_line(&error).unwrap_or_else(|| format!("ferrus ended with {}", output.status))
}

const OLDER: &str = "This ferrus is older than the desktop application. Update it.";
pub const OUTDATED: &str = "This ferrus cannot serve the desktop application. Install a version built with the bridge feature.";

/// What the argument parser says about a command or an option it does not know.
pub fn is_outdated(error: &str) -> bool {
    error.contains("unrecognized subcommand") || error.contains("unexpected argument")
}

pub fn last_line(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches("Error: ").to_owned())
}

/// The login shell's directories come first, then ours, then where installers put programs.
fn search_path(
    login: Option<OsString>,
    inherited: Option<OsString>,
    home: Option<PathBuf>,
) -> OsString {
    let mut directories: Vec<PathBuf> = Vec::new();
    let known = [login, inherited]
        .into_iter()
        .flatten()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>());
    let usual = home
        .iter()
        .flat_map(|home| [".local/bin", ".cargo/bin", "go/bin"].map(|path| home.join(path)))
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    for directory in known.chain(usual) {
        if directory.is_absolute() && !directories.contains(&directory) {
            directories.push(directory);
        }
    }

    std::env::join_paths(directories).unwrap_or_default()
}

#[cfg(unix)]
fn login_path() -> Option<OsString> {
    // Version managers, such as that of Node, are often set up only for a shell that somebody uses.
    // In a terminal such a shell would take it over, and there `PATH` is inherited as it should be.
    let has_terminal = std::fs::File::open("/dev/tty").is_ok();
    let used = (!has_terminal).then(|| shell_path(&["-l", "-i", "-c"]));
    used.flatten().or_else(|| shell_path(&["-l", "-c"]))
}

#[cfg(unix)]
fn shell_path(options: &[&str]) -> Option<OsString> {
    use std::{
        io::Read,
        os::unix::ffi::OsStringExt,
        time::{Duration, Instant},
    };

    const TIMEOUT: Duration = Duration::from_secs(5);

    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    let mut child = Command::new(shell)
        .args(options)
        .arg(format!("printf '{MARK}%s{MARK}' \"$PATH\""))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + TIMEOUT;
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    let bytes = reader.join().ok()?.ok()?;
    marked(&bytes).map(|path| OsString::from_vec(path.to_vec()))
}

#[cfg(not(unix))]
fn login_path() -> Option<OsString> {
    None
}

#[cfg_attr(not(unix), allow(dead_code))]
fn marked(bytes: &[u8]) -> Option<&[u8]> {
    let mark = MARK.as_bytes();
    let find = |bytes: &[u8]| bytes.windows(mark.len()).position(|part| part == mark);
    let rest = &bytes[find(bytes)? + mark.len()..];
    let value = &rest[..find(rest)?];
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_shell_path_comes_first_and_nothing_repeats() {
        let path = search_path(
            Some("/tools:/usr/bin".into()),
            Some("/usr/bin:relative:/bin".into()),
            Some("/home/me".into()),
        );
        assert_eq!(
            path.to_str().unwrap(),
            "/tools:/usr/bin:/bin:/home/me/.local/bin:/home/me/.cargo/bin:/home/me/go/bin:/opt/homebrew/bin:/usr/local/bin"
        );
    }

    #[test]
    fn a_repository_is_found_from_the_folders_inside_it() {
        let ferrus = Ferrus::at("ferrus".into());
        let folder = tempfile::tempdir().unwrap();
        let inner = folder.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        assert!(!ferrus.has_repository(&inner));

        ferrus.create_repository(folder.path()).unwrap();
        assert!(ferrus.has_repository(folder.path()) && ferrus.has_repository(&inner));
        assert!(!inner.join(".git").exists());
    }

    #[test]
    fn a_greeting_does_not_hide_the_path() {
        let output = format!("Welcome!\n{MARK}/a:/b{MARK}");
        assert_eq!(marked(output.as_bytes()), Some(&b"/a:/b"[..]));
        assert_eq!(marked(b"Welcome!"), None);
        assert_eq!(marked(format!("{MARK}{MARK}").as_bytes()), None);
    }

    #[test]
    fn a_folder_is_shown_without_the_prefix_of_windows() {
        assert_eq!(plain(r"\\?\C:\work\shop"), r"C:\work\shop");
        let shared = r"\\?\UNC\server\shop";
        assert_eq!(plain(shared), shared);
        assert_eq!(plain("/work/shop"), "/work/shop");
    }

    #[test]
    fn missing_workspaces_are_left_out_and_the_latest_leads() {
        let project = |name: &str, at: Option<&str>, available| ferrus::bridge::Project {
            id: name.into(),
            name: name.into(),
            workspace: "/x".into(),
            last_opened_at: at.map(Into::into),
            available,
        };
        let names: Vec<_> = arrange(vec![
            project("never", None, true),
            project("old", Some("2026-01-01T00:00:00Z"), true),
            project("gone", Some("2026-12-01T00:00:00Z"), false),
            project("new", Some("2026-11-01T00:00:00Z"), true),
        ])
        .into_iter()
        .map(|project| project.name)
        .collect();
        assert_eq!(names, ["new", "old", "never"]);
    }

    #[test]
    fn errors_are_said_in_one_line() {
        assert_eq!(last_line("a\nError: no\n\n").as_deref(), Some("no"));
        assert_eq!(last_line("\n"), None);
        assert!(is_outdated("error: unrecognized subcommand 'bridge'"));
    }
}
