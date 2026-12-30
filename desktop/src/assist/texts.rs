//! Which text of a file the language server has. It knows one for each file, but several editors may show
//! the same file, such as the page with the files and the changes of a task.

use std::collections::HashMap;

#[derive(Default)]
pub struct Texts(HashMap<String, Shown>);

struct Shown {
    editors: usize,
    /// Of the text that was sent last, by any of them.
    version: i32,
}

impl Texts {
    /// Another editor shows the file, and sends its text.
    pub fn open(&mut self, path: &str, version: i32) {
        let shown = self.0.entry(path.to_owned()).or_insert(Shown {
            editors: 0,
            version,
        });
        shown.editors += 1;
        shown.version = version;
    }

    pub fn send(&mut self, path: &str, version: i32) {
        if let Some(shown) = self.0.get_mut(path) {
            shown.version = version;
        }
    }

    /// Whether the server has this text, and not that of another editor.
    pub fn has(&self, path: &str, version: i32) -> bool {
        self.0
            .get(path)
            .is_some_and(|shown| shown.version == version)
    }

    /// An editor no longer shows the file. Returns whether it was the last one.
    pub fn close(&mut self, path: &str) -> bool {
        let Some(shown) = self.0.get_mut(path) else {
            return true;
        };
        shown.editors -= 1;
        let is_last = shown.editors == 0;
        if is_last {
            self.0.remove(path);
        }
        is_last
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Two real editors with one file, and a `ferrus` that only writes down what it is told.
    #[cfg(unix)]
    #[gpui::test]
    fn the_server_has_the_text_of_the_editor_that_stays(cx: &mut gpui::TestAppContext) {
        use crate::{assist::Assist, locate::Ferrus, project::Project};
        use ferrus::bridge::{Command, LanguageServer, ProjectState, Request, ServerChoice};
        use gpui::AppContext as _;
        use gpui_component::input::EditorState;
        use std::{
            os::unix::fs::PermissionsExt,
            time::{Duration, Instant},
        };

        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("ferrus");
        std::fs::write(&program, "#!/bin/sh\nexec cat > told\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        cx.update(crate::app::prepare);
        let project = cx.new(|cx| {
            let info = ferrus::bridge::Project {
                id: "p".into(),
                name: "p".into(),
                workspace: folder.path().to_str().unwrap().into(),
                last_opened_at: None,
                available: true,
            };
            let mut project = Project::open(info, Ferrus::at(program), cx);
            project.state = Some(ProjectState {
                language_servers: vec![LanguageServer {
                    name: "rust-analyzer".into(),
                    files: vec!["rs".into()],
                    command: None,
                    choice: ServerChoice {
                        enabled: true,
                        all_features: false,
                    },
                    state: Default::default(),
                }],
                ..ProjectState::default()
            });
            project
        });
        let cx = cx.add_empty_window();
        let mut open = || {
            cx.update(|window, cx| {
                let editor = cx.new(|cx| EditorState::new(window, cx));
                editor.update(cx, |editor, cx| editor.set_value("one", window, cx));
                let (project, shown) = (project.clone(), editor.clone());
                let assist =
                    cx.new(|cx| Assist::new(project, shown, "src/a.rs".into(), window, cx));
                assist.update(cx, |assist, cx| {
                    assist.follow_server(cx);
                    assist.loaded(cx);
                });
                (editor, assist)
            })
        };
        let stays = open();
        let leaves = open();
        cx.run_until_parked();
        cx.update(|window, cx| {
            let editor = &leaves.0;
            editor.update(cx, |editor, cx| editor.insert("two ", window, cx));
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|_, _| drop(leaves));
        cx.run_until_parked();
        cx.update(|_, _| drop(stays));
        cx.run_until_parked();

        let told = folder.path().join("told");
        let deadline = Instant::now() + Duration::from_secs(10);
        let told = loop {
            let text = std::fs::read_to_string(&told).unwrap_or_default();
            if text.ends_with('\n') && text.contains("close_document") {
                break text;
            }
            assert!(Instant::now() < deadline, "{text}");
            std::thread::sleep(Duration::from_millis(20));
        };
        let told = told.lines().filter_map(|line| {
            match serde_json::from_str::<Request>(line).unwrap().command {
                Command::OpenDocument { text, .. } => Some(format!("open {text}")),
                Command::ChangeDocument { text, .. } => Some(format!("change {text}")),
                Command::CloseDocument { .. } => Some("close".into()),
                _ => None,
            }
        });
        let told: Vec<_> = told.collect();
        assert_eq!(told.first().unwrap(), "open one");
        assert_eq!(told[1], "open one");
        assert!(
            told[2].starts_with("change ") && told[2].contains("two"),
            "{told:?}"
        );
        assert_eq!(told[3..], ["change one", "close"]);
    }

    #[test]
    fn a_file_is_closed_with_its_last_editor() {
        let mut texts = Texts::default();
        texts.open("a", 1);
        texts.open("a", 2);
        texts.open("b", 3);
        assert!(texts.has("a", 2) && !texts.has("a", 1));
        // The one that stays has to send its text again.
        assert!(!texts.close("a"));
        assert!(!texts.has("a", 1));
        texts.send("a", 4);
        assert!(texts.has("a", 4) && texts.has("b", 3));
        assert!(texts.close("a"));
        assert!(!texts.has("a", 4) && texts.has("b", 3));
        texts.send("a", 5);
        assert!(!texts.has("a", 5));
    }
}
