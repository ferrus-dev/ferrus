//! Put a newer release in the place of this application.
//!
//! The install script of the repository downloads and checks it, into a folder next to the application. At the end
//! the two change places. A program goes on when its file is moved, on Windows too.

use crate::locate::{Ferrus, last_line};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// What the install scripts call the application, and where its programs are in it.
const LAYOUT: [&str; 2] = if cfg!(target_os = "macos") {
    ["Ferrus.app", "Contents/MacOS"]
} else if cfg!(windows) {
    ["Ferrus", ""]
} else {
    ["ferrus-desktop", "bin"]
};
/// The one of this version, so that nothing else has to be trusted.
#[cfg(windows)]
const SCRIPT: &str = include_str!("../../install.ps1");
#[cfg(not(windows))]
const SCRIPT: &str = include_str!("../../install.sh");

/// Both are next to the application: only there a move is certain to copy nothing.
const FRESH: &str = ".ferrus-update";
const PREVIOUS: &str = ".ferrus-previous";

/// The application where the install scripts have put it. One that Cargo has built is none.
#[derive(Clone, Debug)]
pub struct Installed {
    app: PathBuf,
}

impl Installed {
    pub fn find() -> Option<Self> {
        Self::around(&std::env::current_exe().ok()?)
    }

    fn around(program: &Path) -> Option<Self> {
        let [name, programs] = LAYOUT.map(Path::new);
        let folder = program.parent()?;
        let app = folder.ancestors().nth(programs.components().count())?;
        (app.file_name()? == name && folder == app.join(programs)).then(|| Self { app: app.into() })
    }

    /// What opens the application.
    pub fn entry(&self) -> PathBuf {
        match cfg!(target_os = "macos") {
            true => self.app.clone(),
            false => program(&self.app, "ferrus-desktop"),
        }
    }

    /// Delete what an update has left. Windows keeps a program until it has ended.
    pub fn clean(&self) {
        for name in [FRESH, PREVIOUS] {
            let _ = remove(&self.app.with_file_name(name));
        }
    }

    /// Download a release, and see that it runs on this computer. Nothing changes for the application.
    pub fn download(&self, ferrus: &Ferrus, version: &str) -> Result<()> {
        let folder = self.app.with_file_name(FRESH);
        let result = self.download_with(ferrus, version, SCRIPT);
        if result.is_err() {
            let _ = remove(&folder);
        }
        result
    }

    fn download_with(&self, ferrus: &Ferrus, version: &str, script: &str) -> Result<()> {
        let folder = self.app.with_file_name(FRESH);
        remove(&folder)
            .and_then(|()| fs::create_dir(&folder))
            .with_context(|| format!("Cannot write to {}", folder.display()))?;
        let file = folder.join("install");
        fs::write(&file, script)?;
        let output = installer(ferrus, &file)
            .current_dir(&folder)
            .env("FERRUS_INSTALL_COMPONENTS", "desktop")
            .env("FERRUS_INSTALL_VERSION", format!("v{version}"))
            .env("FERRUS_INSTALL_DIR", &folder)
            .env("FERRUS_INSTALL_MENU", "0")
            .stdin(Stdio::null())
            .output()
            .context("Cannot run the install script")?;
        if !output.status.success() {
            bail!("{}", problem(&String::from_utf8_lossy(&output.stderr)));
        }

        // A release can need a newer system than this one, and then the old one has to stay.
        let fresh = program(&folder.join(LAYOUT[0]), "ferrus");
        let output = ferrus
            .program_in(&folder, fresh.as_ref())
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .context("The new version does not run on this computer")?;
        ensure!(
            output.status.success(),
            "The new version does not run on this computer. {}",
            last_line(&String::from_utf8_lossy(&output.stderr)).unwrap_or_default()
        );
        let said = String::from_utf8_lossy(&output.stdout);
        ensure!(
            said.trim() == format!("ferrus {version}"),
            "The release has another version than {version}: {}",
            said.trim()
        );
        Ok(())
    }

    /// Put what was downloaded in the place of the application. The programs that run go on from the old files.
    pub fn replace(&self) -> Result<()> {
        // Windows moves a program that runs, but no folder that has one in it.
        self.replace_by(cfg!(windows))
    }

    fn replace_by(&self, each_file: bool) -> Result<()> {
        let fresh = self.app.with_file_name(FRESH).join(LAYOUT[0]);
        let previous = self.app.with_file_name(PREVIOUS);
        remove(&previous)
            .and_then(|()| fs::create_dir(&previous))
            .with_context(|| format!("Cannot write to {}", previous.display()))?;
        let moves = if each_file {
            let mut moves = contents(&self.app, &previous)?;
            moves.extend(contents(&fresh, &self.app)?);
            moves
        } else {
            let old = (self.app.clone(), previous.join(LAYOUT[0]));
            vec![old, (fresh, self.app.clone())]
        };
        move_all(&moves).with_context(|| format!("Cannot replace {}", self.app.display()))
    }
}

fn program(app: &Path, name: &str) -> PathBuf {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    app.join(LAYOUT[1]).join(name)
}

/// The install script as a process. It gets its settings from the environment.
fn installer(ferrus: &Ferrus, script: &Path) -> Command {
    let folder = script.parent().unwrap_or(script);
    if !cfg!(windows) {
        let mut command = ferrus.program_in(folder, "sh".as_ref());
        command.arg(script);
        return command;
    }

    // Windows may forbid files with a script, but not a script as text, which the documentation has too. Drawing
    // the progress makes a download many times slower.
    const RUN: &str = "$ProgressPreference = 'SilentlyContinue'; \
        try { & ([scriptblock]::Create((Get-Content -Raw -LiteralPath $env:FERRUS_INSTALL_SCRIPT))); exit 0 } \
        catch { [Console]::Error.WriteLine('error: ' + $_.Exception.Message); exit 1 }";
    let mut command = ferrus.program_in(folder, "powershell.exe".as_ref());
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", RUN])
        .env("FERRUS_INSTALL_SCRIPT", script);
    command
}

/// What the install script says is wrong. A hint for a terminal can follow.
fn problem(errors: &str) -> String {
    let said = errors.lines().find_map(|line| line.strip_prefix("error: "));
    let said = said.map(ToOwned::to_owned).or_else(|| last_line(errors));
    said.unwrap_or_else(|| "The install script failed and did not say why".into())
}

/// Nothing is there afterwards, and that it was not there before is fine.
fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

type Move = (PathBuf, PathBuf);

/// The moves that bring all that is in one folder into another.
fn contents(from: &Path, to: &Path) -> Result<Vec<Move>> {
    let entries = fs::read_dir(from).with_context(|| format!("Cannot read {}", from.display()))?;
    entries
        .map(|entry| {
            let entry = entry?;
            Ok((entry.path(), to.join(entry.file_name())))
        })
        .collect()
}

/// All of them, or none.
fn move_all(moves: &[Move]) -> Result<()> {
    for (done, (from, to)) in moves.iter().enumerate() {
        let Err(error) = fs::rename(from, to) else {
            continue;
        };
        for (from, to) in moves[..done].iter().rev() {
            fs::rename(to, from).with_context(|| {
                format!(
                    "{} is now at {}, move it back",
                    from.display(),
                    to.display()
                )
            })?;
        }
        return Err(error).with_context(|| format!("Cannot move {}", from.display()));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "update_tests.rs"]
pub mod tests;
