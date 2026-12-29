//! The language servers of a project: which of them the user turned on or added, and the texts they
//! get.
//!
//! The choice is kept with the machine-local data and never read from the repository. Otherwise a
//! project from somewhere else would choose which programs run.

mod watch;

use super::io::Output;
use crate::lsp::{Places, Question, Server, Session, Texts};
use crate::nano::private::replace as replace_private;
use anyhow::{Context, Result, ensure};
use ferrus::bridge::{
    AddedServer, Answer, Event, FoundServer, LanguageServer, Level, ProjectState, ServerChoice,
    Spot, is_outside,
};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use watch::Watch;

const FILE: &str = "language-servers.toml";
/// For all servers together. The window is closed, and waits.
const END: Duration = Duration::from_secs(4);

/// By the names of the servers. Those that this Ferrus does not know are kept.
type Choices = BTreeMap<String, Kept>;

/// What the file has about a server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    enabled: bool,
    all_features: bool,
    /// Only for one that the user has added.
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
}

impl Kept {
    fn choice(&self) -> ServerChoice {
        ServerChoice {
            enabled: self.enabled,
            all_features: self.all_features,
        }
    }
}

pub(super) struct Code {
    root: PathBuf,
    file: PathBuf,
    output: Output,
    choices: Choices,
    /// Of the servers that are on.
    sessions: BTreeMap<String, Session>,
    /// The files outside of the project that a server has named.
    named: Arc<Mutex<HashSet<String>>>,
    watch: Watch,
    /// How many tasks were complete. Each changes files of the project.
    complete: usize,
    /// The commit that was checked out. Another one can bring other files.
    head: Option<String>,
}

impl Code {
    pub(super) fn open(root: PathBuf, data_dir: &Path, output: Output) -> Self {
        let file = data_dir.join(FILE);
        let choices = read(&file).unwrap_or_else(|error| {
            output.notice(Level::Error, format!("{error:#}"));
            Choices::new()
        });
        let mut code = Self {
            root,
            file,
            output,
            choices,
            sessions: BTreeMap::new(),
            named: Arc::default(),
            watch: Watch::default(),
            complete: 0,
            head: None,
        };
        for server in code.all() {
            code.start(server, Texts::new());
        }
        code
    }

    /// Those that Ferrus knows, and then those that the user has added.
    fn all(&self) -> Vec<Server> {
        let added = self.choices.iter().filter_map(|(name, kept)| {
            // The file is for people as well. What is wrong in it does not run.
            Server::added(&AddedServer {
                name: name.clone(),
                command: kept.command.clone()?,
                files: kept.files.clone(),
            })
            .ok()
        });
        Server::known().chain(added).collect()
    }

    fn choice(&self, name: &str) -> ServerChoice {
        self.choices.get(name).map(Kept::choice).unwrap_or_default()
    }

    /// Nothing runs before the first text of its language, or when it is off.
    fn start(&mut self, server: Server, texts: Texts) {
        let choice = self.choice(&server.name);
        if !choice.enabled {
            return;
        }

        let output = self.output.clone();
        let report = move |path, version, items| {
            output.send(Event::Diagnostics {
                path,
                version,
                items,
            });
        };
        let name = server.name.clone();
        let session = Session::start(server, choice, self.root.clone(), texts, Box::new(report));
        self.sessions.insert(name, session);
    }

    pub(super) fn servers(&self) -> Vec<LanguageServer> {
        let servers = self.all().into_iter().map(|server| {
            let session = self.sessions.get(&server.name);
            let kept = self.choices.get(&server.name);
            LanguageServer {
                choice: self.choice(&server.name),
                state: session.map(Session::state).unwrap_or_default(),
                command: kept
                    .filter(|_| server.known.is_none())
                    .and_then(|kept| kept.command.clone()),
                name: server.name,
                files: server.files,
            }
        });
        servers.collect()
    }

    fn keep(&mut self, choices: Choices) -> Result<()> {
        replace_private(&self.file, toml::to_string(&choices)?.as_bytes())?;
        self.choices = choices;
        Ok(())
    }

    async fn end(&mut self, name: &str) -> Texts {
        match self.sessions.remove(name) {
            Some(session) => session.stop(END).await,
            None => Texts::new(),
        }
    }

    pub(super) async fn set(&mut self, name: &str, choice: ServerChoice) -> Result<Answer> {
        let mut servers = self.all().into_iter();
        let server = servers.find(|server| server.name == name);
        let server = server.with_context(|| format!("There is no language server {name}"))?;
        let mut choices = self.choices.clone();
        let kept = choices.entry(name.into()).or_default();
        (kept.enabled, kept.all_features) = (choice.enabled, choice.all_features);
        self.keep(choices)?;
        let texts = self.end(name).await;
        self.start(server, texts);
        Ok(Answer::Done)
    }

    /// Add a server, or change the one that it `replaces`.
    pub(super) async fn save(
        &mut self,
        added: &AddedServer,
        replaces: Option<&str>,
    ) -> Result<Answer> {
        let server = Server::added(added)?;
        let mut choices = self.choices.clone();
        let last = match replaces {
            Some(last) => Some(take(&mut choices, last)?),
            None => None,
        };
        ensure!(
            !choices.contains_key(&server.name),
            "There is a language server {} already",
            server.name
        );
        let kept = Kept {
            enabled: last.is_none_or(|last| last.enabled),
            all_features: false,
            command: Some(added.command.trim().to_owned()),
            files: server.files.clone(),
        };
        choices.insert(server.name.clone(), kept);
        self.keep(choices)?;
        let mut texts = self.end(replaces.unwrap_or(&server.name)).await;
        texts.retain(|path, _| server.takes(path));
        self.start(server, texts);
        Ok(Answer::Done)
    }

    pub(super) async fn remove(&mut self, name: &str) -> Result<Answer> {
        let mut choices = self.choices.clone();
        take(&mut choices, name)?;
        self.keep(choices)?;
        self.end(name).await;
        Ok(Answer::Done)
    }

    /// Look for the servers. This takes a moment, so it is not done here.
    pub(super) fn find(&self) -> impl Future<Output = Result<Answer>> + Send + use<> {
        let root = self.root.clone();
        let outside = self.file.parent().map(Path::to_owned);
        let servers = self.all();
        async move {
            let outside = outside.context("The project has no data directory")?;
            let listed = root.clone();
            let files = tokio::task::spawn_blocking(move || super::changes::files(&listed)).await?;
            // Without a repository nobody knows. The user does.
            let files = match files {
                Ok(Answer::Files { files, .. }) => Some(files),
                _ => None,
            };
            let found = servers.iter().map(async |server| {
                let fits = |files: &Vec<String>| files.iter().any(|path| server.takes(path));
                let known = server.known;
                FoundServer {
                    name: server.name.clone(),
                    title: known.map_or(&*server.name, |known| known.title).into(),
                    fits: files.as_ref().is_none_or(fits),
                    version: server.look(&root, &outside).await,
                    install: known.map(|known| known.install.into()),
                    about: server.about().into(),
                }
            });
            let servers = join_all(found).await;
            Ok(Answer::LanguageServers { servers })
        }
    }

    /// The server for this file, if one is on, chosen as in [`LanguageServer::of`].
    fn session(&self, path: &str) -> Option<&Session> {
        let sessions = self.sessions.values();
        let sessions = sessions.filter(|session| session.server().takes(path));
        sessions.min_by_key(|session| session.server().known.is_some())
    }

    /// Tell the servers what has changed on the disk. The one for Rust looks by itself.
    fn look_around(&self) {
        let sessions = self.sessions.values();
        let sessions = sessions.filter(|session| !session.server().is_rust());
        let tellers: Vec<_> = sessions.map(Session::teller).collect();
        if tellers.is_empty() {
            return;
        }

        let (watch, root) = (self.watch.clone(), self.root.clone());
        tokio::spawn(async move {
            let changes = watch.look(root).await;
            if !changes.is_empty() {
                tellers.iter().for_each(|tell| tell(changes.clone()));
            }
        });
    }

    pub(super) fn open_text(&self, path: String, version: i32, text: String) {
        if let Some(session) = self.session(&path) {
            // Another one had it if the user has just changed which server is for this file.
            let others = self.sessions.values();
            others
                .filter(|other| !std::ptr::eq(*other, session))
                .for_each(|other| other.close(path.clone()));
            session.open(path, version, text);
            self.look_around();
        }
    }

    pub(super) fn change_text(&self, path: String, version: i32, text: String, saved: bool) {
        if let Some(session) = self.session(&path) {
            session.change(path, version, text, saved);
            if saved {
                self.look_around();
            }
        }
    }

    pub(super) fn close_text(&self, path: String) {
        // Another one may have had it before the user turned this one on.
        for session in self.sessions.values() {
            session.close(path.clone());
        }
    }

    pub(super) fn hover(
        &self,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Result<Answer>> + Send + use<> {
        let hover = self.session(&path).map(|session| session.hover(path, at));
        async move {
            let hover = match hover {
                Some(hover) => hover.await,
                None => None,
            };
            Ok(Answer::Hover { hover })
        }
    }

    pub(super) fn places(
        &self,
        question: Question,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Result<Answer>> + Send + use<> {
        let session = self.session(&path);
        let places = session.map(|session| session.places(question, path, at));
        let named = self.named.clone();
        async move {
            let places = places.context("The language server of this file is off")?;
            let Places { name, places, cut } = places.await.context(
                "The language server does not answer. It may still be reading the project",
            )?;
            let outside = places.iter().filter(|place| is_outside(&place.path));
            let outside = outside.map(|place| place.path.clone());
            named
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(outside);
            Ok(Answer::Places { name, places, cut })
        }
    }

    pub(super) fn complete(
        &self,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Result<Answer>> + Send + use<> {
        let session = self.session(&path);
        let items = session.map(|session| session.completions(path, at));
        async move {
            let items = match items {
                Some(items) => items.await,
                None => None,
            };
            let items = items.unwrap_or_default();
            Ok(Answer::Completions { items })
        }
    }

    /// The text of a library, for example. Nothing else outside of the project is read.
    pub(super) fn source(
        &self,
        path: String,
    ) -> impl Future<Output = Result<Answer>> + Send + use<> {
        let named = self.named.lock().unwrap_or_else(PoisonError::into_inner);
        let is_named = named.contains(&path);
        async move {
            ensure!(is_named, "No language server has named {path}");
            let read = move || crate::nano::workspace::user::read_outside(Path::new(&path));
            let (text, digest) = tokio::task::spawn_blocking(read).await??;
            Ok(Answer::File { text, digest })
        }
    }

    /// Have the project checked again once a task or another commit has changed it.
    pub(super) fn follow(&mut self, state: &ProjectState) {
        let tasks = state.tasks.iter();
        let complete = tasks.filter(|task| task.status == "complete").count();
        let is_moved = self.head.is_some() && self.head != state.head;
        self.head.clone_from(&state.head);
        if complete > self.complete || is_moved {
            self.look_around();
            for session in self.sessions.values() {
                session.check();
            }
        }
        self.complete = complete;
    }

    pub(super) async fn stop(&mut self) {
        let sessions = std::mem::take(&mut self.sessions).into_values();
        join_all(sessions.map(|session| session.stop(END))).await;
    }
}

/// Take out one that the user has added.
fn take(choices: &mut Choices, name: &str) -> Result<Kept> {
    let is_added = choices.get(name).is_some_and(|kept| kept.command.is_some());
    let kept = choices.remove(name).filter(|_| is_added);
    kept.with_context(|| format!("You have added no language server {name}"))
}

fn read(file: &Path) -> Result<Choices> {
    if file.symlink_metadata().is_err() {
        return Ok(Choices::new());
    }

    let problem = || {
        format!(
            "Cannot read {}. All language servers are off",
            file.display()
        )
    };
    let text = std::fs::read_to_string(file).with_context(problem)?;
    ensure!(text.len() < 64 * 1024, "{} is too long", file.display());
    toml::from_str(&text).with_context(problem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_readable_choice_turns_servers_on() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join(FILE);
        assert!(read(&file).unwrap().is_empty());
        std::fs::write(&file, "[rust-analyzer]\nenabled = true\n\n[later]\n").unwrap();
        let choices = read(&file).unwrap();
        assert!(choices["rust-analyzer"].enabled && !choices["rust-analyzer"].all_features);
        assert!(!choices["later"].enabled);
        std::fs::write(&file, "rust-analyzer = true").unwrap();
        let problem = format!("{:#}", read(&file).unwrap_err());
        assert!(problem.contains("are off"), "{problem}");
    }
}
