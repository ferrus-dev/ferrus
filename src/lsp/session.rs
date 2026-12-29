//! A language server at work in one project: the texts it has, and what it says about them.

use super::{
    completions::{best, completion, is_import, is_open},
    known::{Server, language, nearest_manifest, workspace_manifest},
    places::{Places, found, listed},
    process::Connection,
    wire::{Message, Units, relative, uri},
};
use anyhow::Result;
use ferrus::bridge::{Completion, Diagnostic, Hover, ServerChoice, ServerState, Spot};
use futures_util::future::join_all;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};

/// A large project takes this long to be read only after the server has answered.
const START: Duration = Duration::from_secs(60);
/// Without an order for this long, the memory of the server is worth more than its answers.
const IDLE: Duration = Duration::from_secs(20 * 60);
/// So many ends in this time, and the server stays off.
const CRASHES: usize = 3;
const CRASHES_WITHIN: Duration = Duration::from_secs(5 * 60);
const PROBLEM_CHARS: usize = 500;

/// Gets the path, the version of the text, and all that is said about it.
pub(crate) type Report = Box<dyn Fn(String, i32, Vec<Diagnostic>) + Send + Sync>;

/// The server is started by the first text, and again after it crashed.
pub(crate) struct Session {
    server: Server,
    root: PathBuf,
    orders: mpsc::UnboundedSender<Order>,
    state: Arc<Mutex<ServerState>>,
    work: JoinHandle<Texts>,
}

enum Order {
    Open {
        path: String,
        document: Document,
    },
    Change {
        path: String,
        document: Document,
        saved: bool,
    },
    Close {
        path: String,
    },
    Ask {
        question: Question,
        path: String,
        at: Spot,
        answer: oneshot::Sender<Said>,
    },
    /// Say all about an item of the last completions.
    Fill {
        path: String,
        item: Value,
        answer: oneshot::Sender<Said>,
    },
    /// Files of the project have changed on the disk.
    Changed(Vec<(String, Change)>),
    /// Look at the project again.
    Check,
    Stop,
}

/// What happened to a file, as the protocol counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Created = 1,
    Written = 2,
    Deleted = 3,
}

/// What can be asked about a place in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Question {
    Hover,
    Definitions,
    Uses,
    Completions,
    /// What an item of them changes elsewhere.
    Item,
}

impl Question {
    fn method(self) -> &'static str {
        match self {
            Self::Hover => "textDocument/hover",
            Self::Definitions => "textDocument/definition",
            Self::Uses => "textDocument/references",
            Self::Completions => "textDocument/completion",
            Self::Item => "completionItem/resolve",
        }
    }

    fn patience(self) -> Duration {
        match self {
            Self::Hover => Duration::from_secs(5),
            Self::Definitions => Duration::from_secs(10),
            // The server looks through the whole project.
            Self::Uses => Duration::from_secs(30),
            Self::Completions => Duration::from_secs(5),
            Self::Item => Duration::from_millis(500),
        }
    }
}

/// An answer of the server, and what is needed to read it.
struct Said {
    result: Value,
    units: Units,
    /// The open texts that it is about.
    texts: HashMap<String, String>,
}

/// The texts in the editors, by their paths.
pub(crate) type Texts = BTreeMap<String, Document>;

pub(crate) struct Document {
    version: i32,
    text: String,
}

impl Session {
    /// With `texts` of the session before it starts at once.
    pub(crate) fn start(
        server: Server,
        choice: ServerChoice,
        root: PathBuf,
        texts: Texts,
        report: Report,
    ) -> Self {
        let (orders, queue) = mpsc::unbounded_channel();
        let state = Arc::new(Mutex::new(ServerState::Idle));
        let place = root.clone();
        let worker = Worker {
            address: uri(&root.to_string_lossy()),
            server: server.clone(),
            choice,
            root,
            report,
            state: state.clone(),
            documents: texts,
            said: HashMap::new(),
            manifests: Vec::new(),
            seen: HashSet::new(),
        };
        Self {
            server,
            root: place,
            work: tokio::spawn(worker.work(queue)),
            orders,
            state,
        }
    }

    pub(crate) fn server(&self) -> &Server {
        &self.server
    }

    pub(crate) fn state(&self) -> ServerState {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn open(&self, path: String, version: i32, text: String) {
        let document = Document { version, text };
        self.order(Order::Open { path, document });
    }

    pub(crate) fn change(&self, path: String, version: i32, text: String, saved: bool) {
        let document = Document { version, text };
        self.order(Order::Change {
            path,
            document,
            saved,
        });
    }

    pub(crate) fn close(&self, path: String) {
        self.order(Order::Close { path });
    }

    pub(crate) fn check(&self) {
        self.order(Order::Check);
    }

    /// Tells the server which files have changed on the disk.
    pub(crate) fn teller(&self) -> impl Fn(Vec<(String, Change)>) + Send + use<> {
        let orders = self.orders.clone();
        move |changes| {
            let _ = orders.send(Order::Changed(changes));
        }
    }

    /// `None` when the server cannot say it in time.
    fn ask(
        &self,
        question: Question,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Option<Said>> + use<> {
        let (answer, said) = oneshot::channel();
        self.order(Order::Ask {
            question,
            path,
            at,
            answer,
        });
        async move { timeout(question.patience(), said).await.ok()?.ok() }
    }

    pub(crate) fn hover(
        &self,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Option<Hover>> + use<> {
        let said = self.ask(Question::Hover, path.clone(), at);
        async move {
            let said = said.await?;
            said.units.hover(said.texts.get(&path)?, &said.result)
        }
    }

    /// Where the name at this place is, by a question about places. `None` when the server cannot
    /// say it in time.
    pub(crate) fn places(
        &self,
        question: Question,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Option<Places>> + use<> {
        let said = self.ask(question, path.clone(), at);
        let root = self.root.clone();
        async move {
            let Said {
                result,
                units,
                texts,
            } = said.await?;
            let look = move || {
                let address = uri(&root.to_string_lossy());
                found(&result, units, &root, &address, &path, texts)
            };
            let places = tokio::task::spawn_blocking(look).await.ok()?;
            Some(match question {
                Question::Uses => places.sorted(),
                // The server knows best which one comes first.
                _ => places,
            })
        }
    }

    /// What the user may want to write at this place, the best first. `None` when the server cannot
    /// say it in time.
    pub(crate) fn completions(
        &self,
        path: String,
        at: Spot,
    ) -> impl Future<Output = Option<Vec<Completion>>> + use<> {
        let said = self.ask(Question::Completions, path.clone(), at);
        let orders = self.orders.clone();
        async move {
            let said = said.await?;
            let text = said.texts.get(&path)?;
            let items = best(&said.result, text, at).into_iter().map(|item| {
                let (orders, path) = (orders.clone(), path.clone());
                async move {
                    if !is_open(item) {
                        return Some(item.clone());
                    }
                    let (answer, full) = oneshot::channel();
                    let order = Order::Fill {
                        path,
                        item: item.clone(),
                        answer,
                    };
                    let _ = orders.send(order);
                    let full = timeout(Question::Item.patience(), full).await;
                    let full = full.ok().and_then(Result::ok).map(|full| full.result);
                    if !is_import(item) {
                        return full.or_else(|| Some(item.clone()));
                    }
                    // Without the import it would not be what the list says.
                    full.filter(|item| !is_open(item))
                }
            });
            let items = join_all(items).await.into_iter().flatten();
            let items =
                items.filter_map(|item| completion(&item, said.units, text, at, language(&path)));
            Some(items.collect())
        }
    }

    /// End the server, and wait until it is gone, but not longer than this. Returns the texts it
    /// had.
    pub(crate) async fn stop(mut self, patience: Duration) -> Texts {
        self.order(Order::Stop);
        match timeout(patience, &mut self.work).await {
            Ok(texts) => texts.unwrap_or_default(),
            Err(_) => {
                // The connection takes its processes along.
                self.work.abort();
                Texts::new()
            }
        }
    }

    fn order(&self, order: Order) {
        // After the end nobody waits for an answer.
        let _ = self.orders.send(order);
    }
}

struct Worker {
    server: Server,
    choice: ServerChoice,
    root: PathBuf,
    /// Of the root.
    address: String,
    report: Report,
    state: Arc<Mutex<ServerState>>,
    documents: Texts,
    /// What the server said last, also about files that are not open. It does not repeat itself.
    said: HashMap<String, Vec<Value>>,
    /// The Cargo workspaces of the files that were open.
    manifests: Vec<String>,
    /// The manifests whose workspace is known.
    seen: HashSet<PathBuf>,
}

enum End {
    Stopped,
    Idle,
    /// Another try would end in the same way.
    Unfit(String),
    Crashed(String),
}

/// A server that has started.
struct Running {
    connection: Connection,
    /// The request it has to answer first.
    hello: u64,
    /// How it counts, once it has answered.
    units: Option<Units>,
    /// At most one of each kind, but many items: a new question takes the place of the last one.
    asked: Vec<Asked>,
    progress: Progress,
}

/// A question that the server has not answered yet.
struct Asked {
    id: u64,
    question: Question,
    path: String,
    answer: oneshot::Sender<Said>,
}

/// What the server does, as it says itself.
#[derive(Default)]
struct Progress {
    under_way: BTreeMap<String, (String, Option<u64>)>,
    is_reading: bool,
    problem: Option<String>,
}

impl Worker {
    async fn work(mut self, mut orders: mpsc::UnboundedReceiver<Order>) -> Texts {
        let paths: Vec<_> = self.documents.keys().cloned().collect();
        for path in &paths {
            self.find_workspace(path).await;
        }
        let mut crashes = VecDeque::new();
        let mut has_reason = !paths.is_empty();
        loop {
            // Texts are kept while the server is off. Only new ones are a reason to start it.
            while !has_reason {
                let Some(order) = orders.recv().await else {
                    return self.documents;
                };
                let is_reason = match &order {
                    Order::Stop => return self.documents,
                    Order::Open { .. } | Order::Change { .. } | Order::Ask { .. } => true,
                    _ => false,
                };
                self.keep(order).await;
                has_reason = is_reason && !self.documents.is_empty();
            }

            self.show(ServerState::Starting);
            // It says better than a crash what is missing.
            let end = match self.server.try_out(&self.root).await {
                Ok(()) => self.serve(&mut orders).await,
                Err(problem) => return self.give_up(problem, orders).await,
            };
            match end {
                End::Stopped => return self.documents,
                End::Idle => {
                    self.show(ServerState::Idle);
                    has_reason = false;
                }
                End::Unfit(reason) => return self.give_up(reason, orders).await,
                End::Crashed(reason) => {
                    let now = Instant::now();
                    crashes.retain(|crash| now.duration_since(*crash) < CRASHES_WITHIN);
                    crashes.push_back(now);
                    tracing::warn!(server = self.server.name, reason, "language server ended");
                    if crashes.len() >= CRASHES {
                        let reason = format!("It ended {CRASHES} times, {reason}");
                        return self.give_up(reason, orders).await;
                    }
                    let pause = Duration::from_secs(crashes.len() as u64);
                    if self.pause(pause, &mut orders).await {
                        return self.documents;
                    }
                }
            }
        }
    }

    /// Returns whether the session ended meanwhile.
    async fn pause(
        &mut self,
        pause: Duration,
        orders: &mut mpsc::UnboundedReceiver<Order>,
    ) -> bool {
        let end = Instant::now() + pause;
        loop {
            tokio::select! {
                order = orders.recv() => match order {
                    None | Some(Order::Stop) => return true,
                    Some(order) => {
                        self.keep(order).await;
                    }
                },
                () = sleep_until(end) => return false,
            }
        }
    }

    /// The user starts a new session when the reason is gone.
    async fn give_up(
        mut self,
        reason: String,
        mut orders: mpsc::UnboundedReceiver<Order>,
    ) -> Texts {
        self.show(ServerState::Failed { reason });
        while let Some(order) = orders.recv().await {
            if matches!(order, Order::Stop) {
                break;
            }
            self.keep(order).await;
        }
        self.documents
    }

    fn show(&self, state: ServerState) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    async fn serve(&mut self, orders: &mut mpsc::UnboundedReceiver<Order>) -> End {
        self.said.clear();
        let mut connection = match Connection::open(&self.server, &self.root) {
            Ok(connection) => connection,
            Err(error) => return End::Unfit(format!("{error:#}")),
        };
        let hello = match connection.request("initialize", self.hello()) {
            Ok(hello) => hello,
            Err(_) => return End::Crashed(connection.reason().await),
        };
        let mut running = Running {
            connection,
            hello,
            units: None,
            asked: Vec::new(),
            progress: Progress::default(),
        };
        let mut limit = Instant::now() + START;
        loop {
            let served = tokio::select! {
                order = orders.recv() => match order {
                    None | Some(Order::Stop) => {
                        running.connection.close().await;
                        return End::Stopped;
                    }
                    Some(order) => {
                        if running.units.is_some() && !matches!(order, Order::Check | Order::Changed(_)) {
                            limit = Instant::now() + IDLE;
                        }
                        self.pass_on(order, &mut running).await
                    }
                },
                message = running.connection.next() => match message {
                    Some(Ok(message)) => {
                        let was_ready = running.units.is_some();
                        let taken = self.take(message, &mut running);
                        if !was_ready && running.units.is_some() {
                            limit = Instant::now() + IDLE;
                        }
                        taken
                    }
                    Some(Err(error)) => Err(error),
                    None => return End::Crashed(running.connection.reason().await),
                },
                () = sleep_until(limit) => {
                    if running.units.is_some() {
                        running.connection.close().await;
                        return End::Idle;
                    }
                    Err(anyhow::anyhow!("It did not start in {} seconds", START.as_secs()))
                }
            };
            if let Err(error) = served {
                return End::Crashed(format!("{error:#}"));
            }
            self.show(running.state());
        }
    }

    fn hello(&self) -> Value {
        json!({
            "processId": std::process::id(),
            "clientInfo": {"name":"Ferrus", "version":env!("CARGO_PKG_VERSION")},
            "rootUri": self.address,
            "workspaceFolders": [{"uri":self.address, "name":"project"}],
            "initializationOptions": self.settings(&self.server.name),
            "capabilities": {
                "general": {"positionEncodings":["utf-32", "utf-16"]},
                "window": {"workDoneProgress":true},
                "workspace": {"configuration":true},
                "textDocument": {
                    "synchronization": {"didSave":true},
                    "hover": {"contentFormat":["markdown", "plaintext"]},
                    "definition": {"linkSupport":true},
                    "references": {},
                    // What is not named in `resolveSupport` comes at once.
                    "completion": {"completionItem":{
                        "documentationFormat": ["markdown", "plaintext"],
                        "labelDetailsSupport": true,
                        "deprecatedSupport": true,
                        "tagSupport": {"valueSet":[1]},
                        "resolveSupport": {"properties":["additionalTextEdits"]},
                    }},
                    "publishDiagnostics": {"versionSupport":true, "tagSupport":{"valueSet":[1]}},
                },
                "experimental": {"serverStatusNotification":true},
            },
        })
    }

    fn settings(&self, section: &str) -> Value {
        let (root, manifests) = (&self.root, &self.manifests);
        self.server.settings(section, self.choice, root, manifests)
    }

    /// Remember an order for the server, which is not there yet. Returns whether it belongs to a
    /// workspace that is new.
    async fn keep(&mut self, order: Order) -> bool {
        match order {
            Order::Open { path, document } | Order::Change { path, document, .. } => {
                let is_new = self.find_workspace(&path).await;
                self.documents.insert(path, document);
                is_new
            }
            Order::Close { path } => {
                self.documents.remove(&path);
                false
            }
            _ => false,
        }
    }

    async fn find_workspace(&mut self, path: &str) -> bool {
        if !self.server.is_rust() {
            return false;
        }

        let nearest = nearest_manifest(&self.root, path);
        let Some(nearest) = nearest.filter(|manifest| !self.seen.contains(manifest)) else {
            return false;
        };
        let manifest = workspace_manifest(&nearest, &self.root).await;
        self.seen.insert(nearest);
        let is_new = !self.manifests.contains(&manifest);
        if is_new {
            self.manifests.push(manifest);
        }
        is_new
    }

    async fn pass_on(&mut self, order: Order, running: &mut Running) -> Result<()> {
        let Some(units) = running.units else {
            // It gets the texts once it has answered.
            self.keep(order).await;
            return Ok(());
        };
        let connection = &mut running.connection;
        match order {
            Order::Open { path, document } => {
                let version = document.version;
                let before = self.documents.get(&path).map(|known| known.text.as_str());
                // Another editor may show the same file, or have shown it before.
                let is_same = before.is_none_or(|text| text == document.text);
                self.update(&path, document, connection).await?;
                if is_same {
                    self.repeat(&path, version, units);
                }
            }
            Order::Change {
                path,
                document,
                saved,
            } => {
                self.update(&path, document, connection).await?;
                if saved {
                    let saved = json!({"textDocument":{"uri":self.uri(&path)}});
                    connection.notify("textDocument/didSave", saved)?;
                }
            }
            Order::Close { path } => {
                if self.documents.remove(&path).is_some() {
                    let closed = json!({"textDocument":{"uri":self.uri(&path)}});
                    connection.notify("textDocument/didClose", closed)?;
                }
            }
            Order::Changed(changes) => {
                let changes = changes
                    .iter()
                    .map(|(path, change)| json!({"uri":self.uri(path), "type":*change as u8}));
                let changes = json!({"changes":changes.collect::<Value>()});
                connection.notify("workspace/didChangeWatchedFiles", changes)?;
            }
            Order::Check => {
                // Saving any file has the server check all of them.
                if let Some(path) = self.documents.keys().next() {
                    let saved = json!({"textDocument":{"uri":self.uri(path)}});
                    connection.notify("textDocument/didSave", saved)?;
                }
            }
            Order::Ask {
                question,
                path,
                at,
                answer,
            } => {
                let Some(document) = self.documents.get(&path) else {
                    return Ok(());
                };
                // Nobody waits for the last one: the pointer, for example, is elsewhere now.
                let is_last = |asked: &mut Asked| {
                    let belongs = asked.question == Question::Item;
                    asked.question == question || belongs && question == Question::Completions
                };
                for Asked { id, .. } in running.asked.extract_if(.., is_last) {
                    connection.notify("$/cancelRequest", json!({ "id": id }))?;
                }
                let mut place = json!({
                    "textDocument": {"uri":self.uri(&path)},
                    "position": units.to_server(&document.text, at),
                });
                if question == Question::Uses {
                    place["context"] = json!({"includeDeclaration":true});
                }
                running.asked.push(Asked {
                    id: connection.request(question.method(), place)?,
                    question,
                    path,
                    answer,
                });
            }
            Order::Fill { path, item, answer } => {
                let question = Question::Item;
                running.asked.push(Asked {
                    id: connection.request(question.method(), item)?,
                    question,
                    path,
                    answer,
                });
            }
            Order::Stop => {}
        }
        Ok(())
    }

    fn uri(&self, path: &str) -> String {
        uri(&self.root.join(path).to_string_lossy())
    }

    fn open(&self, path: &str, connection: &Connection) -> Result<()> {
        let Some(document) = self.documents.get(path) else {
            return Ok(());
        };
        let opened = json!({"textDocument":{"uri":self.uri(path), "languageId":language(path), "version":document.version, "text":document.text}});
        connection.notify("textDocument/didOpen", opened)
    }

    async fn update(
        &mut self,
        path: &str,
        document: Document,
        connection: &Connection,
    ) -> Result<()> {
        if self.documents.contains_key(path) {
            // Without a range it is the whole text.
            let changed = json!({"textDocument":{"uri":self.uri(path), "version":document.version}, "contentChanges":[{"text":document.text}]});
            self.documents.insert(path.to_owned(), document);
            return connection.notify("textDocument/didChange", changed);
        }

        let path = path.to_owned();
        let order = Order::Open {
            path: path.clone(),
            document,
        };
        if self.keep(order).await {
            // The server asks for its settings again.
            let settings = json!({ "settings": null });
            connection.notify("workspace/didChangeConfiguration", settings)?;
        }
        self.open(&path, connection)
    }

    /// Say again what the server said about a file.
    fn repeat(&self, path: &str, version: i32, units: Units) {
        if let (Some(items), Some(document)) = (self.said.get(path), self.documents.get(path)) {
            let items = units.diagnostics(&document.text, items);
            (self.report)(path.to_owned(), version, items);
        }
    }

    fn take(&mut self, message: Message, running: &mut Running) -> Result<()> {
        let connection = &running.connection;
        match message {
            Message::Answer { id, result } if id == running.hello => {
                let hello = result.map_err(|error| anyhow::anyhow!("It did not start: {error}"))?;
                let encoding = hello["capabilities"]["positionEncoding"].as_str();
                running.units = Some(Units::named(encoding)?);
                connection.notify("initialized", json!({}))?;
                for path in self.documents.keys() {
                    self.open(path, connection)?;
                }
            }
            Message::Answer { id, result } => {
                let asked = running.asked.iter().position(|asked| asked.id == id);
                let asked = asked.map(|at| running.asked.swap_remove(at));
                if let (Some(asked), Some(units), Ok(result)) = (asked, running.units, result) {
                    let named = listed(&result).filter_map(|(uri, _)| relative(&self.address, uri));
                    let texts = named
                        .chain([asked.path])
                        .filter_map(|path| {
                            let text = self.documents.get(&path)?.text.clone();
                            Some((path, text))
                        })
                        .collect();
                    // The pointer may have left.
                    let _ = asked.answer.send(Said {
                        result,
                        units,
                        texts,
                    });
                }
            }
            Message::Request { id, method, params } => {
                let result = match method.as_str() {
                    "workspace/configuration" => {
                        let items = params["items"].as_array();
                        let settings = |item: &Value| {
                            self.settings(item["section"].as_str().unwrap_or_default())
                        };
                        Some(items.into_iter().flatten().map(settings).collect())
                    }
                    "workspace/applyEdit" => Some(json!({ "applied": false })),
                    "window/workDoneProgress/create"
                    | "window/showMessageRequest"
                    | "client/registerCapability"
                    | "client/unregisterCapability" => Some(Value::Null),
                    method if method.ends_with("/refresh") => Some(Value::Null),
                    _ => None,
                };
                connection.answer(id, result)?;
            }
            Message::Notification { method, params } => match method.as_str() {
                "textDocument/publishDiagnostics" => self.publish(params, running.units),
                "$/progress" => running.progress.follow(&params),
                "experimental/serverStatus" => {
                    let progress = &mut running.progress;
                    progress.is_reading = params["quiescent"] == false;
                    let message = params["message"].as_str().map(str::trim);
                    let message =
                        message.filter(|text| params["health"] != "ok" && !text.is_empty());
                    progress.problem =
                        message.map(|text| text.chars().take(PROBLEM_CHARS).collect());
                }
                _ => {}
            },
        }
        Ok(())
    }

    fn publish(&mut self, mut params: Value, units: Option<Units>) {
        let path = params["uri"].as_str();
        let path = path.and_then(|uri| relative(&self.address, uri));
        let (Some(path), Value::Array(items)) = (path, params["diagnostics"].take()) else {
            return;
        };
        if let (Some(document), Some(units)) = (self.documents.get(&path), units) {
            // It may still speak of an earlier text.
            let version = params["version"].as_i64();
            let version = version.and_then(|version| i32::try_from(version).ok());
            let found = units.diagnostics(&document.text, &items);
            (self.report)(path.clone(), version.unwrap_or(document.version), found);
        }
        if items.is_empty() {
            self.said.remove(&path);
        } else {
            self.said.insert(path, items);
        }
    }
}

impl Running {
    fn state(&self) -> ServerState {
        if self.units.is_none() {
            return ServerState::Starting;
        }
        match self.progress.now() {
            Some(with) => ServerState::Busy { with },
            None => ServerState::Ready {
                problem: self.progress.problem.clone(),
            },
        }
    }
}

impl Progress {
    fn follow(&mut self, params: &Value) {
        let token = params["token"].to_string();
        let value = &params["value"];
        let percentage = value["percentage"].as_u64();
        match value["kind"].as_str() {
            Some("begin") => {
                let title = value["title"].as_str().unwrap_or("Working");
                let title = title.chars().take(80).collect();
                self.under_way.insert(token, (title, percentage));
            }
            Some("report") => {
                if let Some((_, shown)) = self.under_way.get_mut(&token) {
                    *shown = percentage.or(*shown);
                }
            }
            Some("end") => {
                self.under_way.remove(&token);
            }
            _ => {}
        }
    }

    fn now(&self) -> Option<String> {
        // One with a number says more.
        let item = self
            .under_way
            .values()
            .max_by_key(|(_, percentage)| percentage.is_some());
        match item {
            Some((title, Some(percentage))) => Some(format!("{title} {percentage}%")),
            Some((title, None)) => Some(title.clone()),
            None => self.is_reading.then(|| "Reading the project".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_that_can_be_measured_is_shown_first() {
        let mut progress = Progress::default();
        assert_eq!(progress.now(), None);
        progress.is_reading = true;
        assert_eq!(progress.now().unwrap(), "Reading the project");
        let mut follow = |token: &str, value: Value| {
            progress.follow(&json!({"token":token, "value":value}));
            progress.now()
        };
        follow(
            "a",
            json!({"kind":"begin", "title":"Indexing", "percentage":0}),
        );
        let both = follow("b", json!({"kind":"begin", "title":"cargo check"}));
        assert_eq!(both.unwrap(), "Indexing 0%");
        let further = follow("a", json!({"kind":"report", "percentage":40}));
        assert_eq!(further.unwrap(), "Indexing 40%");
        assert_eq!(follow("a", json!({"kind":"end"})).unwrap(), "cargo check");
        follow("c", json!({"kind":"report", "percentage":1}));
        assert_eq!(
            follow("b", json!({"kind":"end"})).unwrap(),
            "Reading the project"
        );
    }
}
