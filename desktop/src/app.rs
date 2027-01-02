//! The window: projects on the left, the chosen one on the right.

use crate::{
    assets::LOGO,
    assist::places::{FindUses, GoToDefinition},
    chats,
    files::Files,
    history::{History, Place},
    locate::Ferrus,
    project::{self, ProjectEvent},
    theme::{self, Colors, SIDEBAR_WIDTH, TOP_BAR_HEIGHT},
    ui,
    workspace::{Page, Workspace},
};
use ferrus::bridge::{ConversationKind, Project};
use gpui::{
    Action, AnyElement, App, AppContext, Context, Div, Entity, FontWeight, Hsla, KeyBinding, Menu,
    MenuItem, OsAction, PromptLevel, SharedString, Stateful, Subscription, Task, Window,
    WindowOptions, actions, div, img, prelude::*, px,
};
use gpui_component::{
    Disableable, Icon, Placement, Root, Sizable, TitleBar,
    button::{Button, ButtonVariants},
    input::{Backspace, Copy, Cut, Paste, Redo, Search, SelectAll, ShowCompletions, Undo},
    menu::{DropdownMenu, PopupMenuItem},
    scroll::ScrollableElement,
};
use gpui_kit_assets::IconName;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

mod about;
mod add;
mod close;
mod size;
mod update;
mod worktrees;

use crate::update::Installed;
use about::Look;
use add::Addition;
use size::Kept;
use update::Release;

actions!(
    ferrus_desktop,
    [
        About,
        Quit,
        NewChat,
        ToggleSidebar,
        CloseTab,
        SplitRight,
        SplitDown,
        GoBack,
        GoForward
    ]
);

/// Room for the buttons macOS draws in the window.
const WINDOW_BUTTONS: f32 = 86.;
/// The panel and history buttons at the start of the top bar, and where there is no menu bar that of "About".
const NAVIGATION_WIDTH: f32 = if cfg!(target_os = "macos") { 88. } else { 118. };
/// Where a key is for the editor of files, and not for a line of text.
const CODE: &str = "Input && mode == editor";

/// Everything the window needs before it opens.
pub fn prepare(cx: &mut App) {
    gpui_component::init(cx);
    theme::apply(cx.window_appearance(), cx);
    #[cfg(target_os = "linux")]
    cx.set_prompt_builder(crate::question::ask);
    // The keys of most editors.
    cx.bind_keys([
        KeyBinding::new("f12", GoToDefinition, None),
        KeyBinding::new("shift-f12", FindUses, None),
        KeyBinding::new("ctrl-space", ShowCompletions, Some(CODE)),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        // The other one often changes the keyboard layout there.
        KeyBinding::new("alt-escape", ShowCompletions, Some(CODE)),
        KeyBinding::new("cmd-n", NewChat, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-\\", SplitRight, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-n", NewChat, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-\\", SplitRight, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("alt-right", GoForward, None),
    ]);
    cx.set_menus(menus());
}

/// Only macOS shows them.
fn menus() -> Vec<Menu> {
    vec![
        Menu::new("Ferrus").items([
            MenuItem::action("About Ferrus", About),
            MenuItem::separator(),
            MenuItem::action("New Chat", NewChat),
            MenuItem::separator(),
            MenuItem::action("Quit Ferrus", Quit),
        ]),
        // The actions of the text that has the focus. The system knows some of them, for its own dialogs.
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            // `Delete` takes what is after the cursor, and the menu would still show the key of this one.
            MenuItem::action("Delete", Backspace),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find...", Search),
        ]),
        Menu::new("View").items([
            MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
            MenuItem::separator(),
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::separator(),
            MenuItem::action("Back", GoBack),
            MenuItem::action("Forward", GoForward),
        ]),
    ]
}

pub fn start(cx: &mut App) {
    prepare(cx);
    #[cfg(target_os = "macos")]
    crate::icon::show();

    let kept = Kept::find();
    let options = WindowOptions {
        window_bounds: Some(kept.bounds(cx)),
        window_min_size: Some(size::SMALLEST),
        // Linux finds the icon of a window by the name of its `.desktop` file.
        app_id: Some("dev.ferrus.Ferrus".into()),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("Ferrus".into()),
            traffic_light_position: Some(gpui::point(px(16.), px(18.))),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    let opened = cx.open_window(options, |window, cx| {
        let desktop = cx.new(|cx| Desktop::new(window, cx));
        desktop.update(cx, |desktop, cx| {
            desktop.kept = kept;
            desktop.update_in_place(Installed::find(), cx);
            desktop.reload(None, window, cx);
        });
        cx.new(|cx| Root::new(desktop, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(error) = opened.await {
            // Without a window nothing could end the process.
            eprintln!("Ferrus cannot open its window: {error:#}");
            std::process::exit(1);
        }
    })
    .detach();
    cx.activate(true);
}

pub struct Desktop {
    ferrus: Option<Ferrus>,
    projects: Vec<Project>,
    /// Projects stay connected after another is chosen: their agents may be working.
    opened: HashMap<String, Entity<Workspace>>,
    current: Option<String>,
    /// They are still listed until nothing of them is left.
    deleting: HashSet<String>,
    /// The project whose menu is open.
    project_menu: Option<String>,
    history: History,
    sidebar_hidden: bool,
    loading: bool,
    /// The question about quitting is on screen.
    asking: bool,
    problem: Option<SharedString>,
    /// Where this application is, if it can be updated there.
    installed: Option<Installed>,
    release: Option<Release>,
    /// What came out when the user asked for a release.
    look: Option<Look>,
    /// Looks for releases, as long as the window is open.
    following: Option<Task<()>>,
    /// The size of the window, for the next start.
    kept: Kept,
    /// Waits until that size stays the same.
    resizing: Option<Task<()>>,
    _subscriptions: [Subscription; 4],
}

/// Why the window closes.
#[derive(Clone, Copy, PartialEq)]
enum Leaving {
    Quit,
    /// The application was updated, and opens again.
    Restart,
}

impl Desktop {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
        shortcut(window, cx, |this, _: &Quit, window, cx| {
            this.may_close(window, cx);
        });
        shortcut(window, cx, |this, _: &About, window, cx| {
            this.show_about(window, cx);
        });
        shortcut(window, cx, |this, _: &NewChat, window, cx| {
            if let Some(workspace) = this.workspace().cloned() {
                workspace.update(cx, |workspace, cx| {
                    workspace.new_chat(ConversationKind::Work, window, cx);
                });
            }
        });
        shortcut(window, cx, |this, _: &ToggleSidebar, _, cx| {
            this.sidebar_hidden = !this.sidebar_hidden;
            cx.notify();
        });
        shortcut(window, cx, |this, _: &CloseTab, window, cx| {
            this.in_files(window, cx, Files::close_current);
        });
        shortcut(window, cx, |this, _: &SplitRight, window, cx| {
            this.in_files(window, cx, |files, window, cx| {
                files.split(Placement::Right, window, cx);
            });
        });
        shortcut(window, cx, |this, _: &SplitDown, window, cx| {
            this.in_files(window, cx, |files, window, cx| {
                files.split(Placement::Bottom, window, cx);
            });
        });
        shortcut(window, cx, |this, _: &GoBack, window, cx| {
            let place = this.history.back();
            this.go(place, window, cx);
        });
        shortcut(window, cx, |this, _: &GoForward, window, cx| {
            let place = this.history.forward();
            this.go(place, window, cx);
        });

        Self {
            ferrus: None,
            projects: Vec::new(),
            opened: HashMap::new(),
            current: None,
            deleting: HashSet::new(),
            project_menu: None,
            history: History::default(),
            sidebar_hidden: false,
            loading: true,
            asking: false,
            problem: None,
            installed: None,
            release: None,
            look: None,
            following: None,
            kept: Kept::default(),
            resizing: None,
            _subscriptions: [
                cx.observe_window_bounds(window, |this, window, cx| this.resized(window, cx)),
                cx.observe_window_visibility(window, |this, _, window, cx| {
                    this.resized(window, cx)
                }),
                cx.observe_window_appearance(window, |_, window, cx| {
                    theme::apply(window.appearance(), cx);
                }),
                // A project may have been set up in a terminal meanwhile.
                cx.observe_window_activation(window, |this, window, cx| {
                    if window.is_window_active() && !this.loading {
                        this.reload(None, window, cx);
                    }
                }),
            ],
        }
    }

    /// Read the registry again, after setting `add` up when it is given, and open that project.
    pub fn reload(&mut self, add: Option<Addition>, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        let known = self.ferrus.clone();
        let added = add.clone();
        let work = cx.background_spawn(async move {
            let ferrus = known.map_or_else(Ferrus::locate, Ok)?;
            if let Some(add) = &added {
                if add.create_repository {
                    ferrus.create_repository(&add.directory)?;
                }
                ferrus.initialize(&add.directory)?;
            }
            let projects = ferrus.projects()?;
            anyhow::Ok((ferrus, projects))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok((ferrus, projects)) => {
                        this.follow_releases(ferrus.clone(), cx);
                        this.ferrus = Some(ferrus);
                        this.projects = keep_order(&this.projects, projects);
                        this.problem = None;
                    }
                    Err(error) if this.ferrus.is_some() => {
                        ui::complain(format!("{error:#}"), window, cx);
                    }
                    Err(error) => this.problem = Some(format!("{error:#}").into()),
                }
                if let Some(add) = add
                    && let Some(project) = this.find(&add.directory)
                {
                    this.open(project, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn find(&self, directory: &std::path::Path) -> Option<Project> {
        let directory = directory.canonicalize().ok()?;
        self.projects
            .iter()
            .find(|project| {
                std::path::Path::new(&project.workspace)
                    .canonicalize()
                    .is_ok_and(|workspace| workspace == directory)
            })
            .cloned()
    }

    fn open(&mut self, info: Project, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ferrus) = self.ferrus.clone() else {
            return;
        };
        let id = info.id.clone();
        if self.deleting.contains(&id) {
            return;
        }
        if !self.opened.contains_key(&id) {
            let project = cx.new(|cx| project::Project::open(info, ferrus, cx));
            let of = id.clone();
            cx.subscribe(&project, move |this, project, event, cx| match event {
                ProjectEvent::Started(run_id) => {
                    let kind = project.read(cx).chat.kind;
                    this.history.name_chat(&of, kind, run_id);
                }
                ProjectEvent::Deleted { run_id, .. } => this.history.forget_chat(&of, run_id),
                _ => {}
            })
            .detach();
            let workspace = cx.new(|cx| Workspace::new(project, window, cx));
            cx.observe(&workspace, |this, _, cx| this.track(cx))
                .detach();
            cx.subscribe_in(&workspace, window, Self::on_worktree)
                .detach();
            self.opened.insert(id.clone(), workspace);
        }
        self.current = Some(id);
        self.track(cx);
    }

    /// Remember what is on screen. Every way there ends here, so none has to report itself.
    fn track(&mut self, cx: &mut Context<Self>) {
        if let (Some(project), Some(workspace)) = (&self.current, self.workspace()) {
            let place = Place {
                project: project.clone(),
                view: workspace.read(cx).view(cx),
            };
            self.history.visit(place);
        }
        cx.notify();
    }

    /// Show a place of the history again.
    fn go(&mut self, place: Option<Place>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Place { project, view }) = place else {
            return;
        };
        if let Some(workspace) = self.opened.get(&project) {
            workspace.update(cx, |workspace, cx| workspace.go(view, window, cx));
            self.current = Some(project);
        }
        cx.notify();
    }

    /// Do something with the files of the project, if their page is on screen.
    fn in_files(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Files, &mut Window, &mut Context<Files>),
    ) {
        let workspace = self.workspace().map(|workspace| workspace.read(cx));
        if let Some(workspace) = workspace.filter(|workspace| workspace.page == Page::Files) {
            let files = workspace.files.clone();
            files.update(cx, |files, cx| act(files, window, cx));
        }
    }

    fn workspace(&self) -> Option<&Entity<Workspace>> {
        self.opened.get(self.current.as_ref()?)
    }

    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.leave(Leaving::Quit, window, cx)
    }

    /// Closing the window ends every bridge, and with it the agents that are working. The result is whether nothing
    /// speaks against it. Otherwise the user is asked.
    fn leave(&mut self, way: Leaving, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let working: Vec<_> = self
            .opened
            .values()
            .map(|workspace| workspace.read(cx).project.read(cx))
            .filter(|project| project.is_working())
            .map(|project| project.info.name.clone())
            .collect();
        let unsaved: Vec<_> = self
            .opened
            .values()
            .map(|workspace| workspace.read(cx))
            .filter(|workspace| {
                // A restart can come while the user is writing, when a download ends.
                workspace.has_unsaved_text(cx) || way == Leaving::Restart && workspace.has_draft(cx)
            })
            .map(|workspace| workspace.project.read(cx).info.name.clone())
            .collect();
        if working.is_empty() && unsaved.is_empty() {
            self.end(way, window, cx);
            return true;
        }

        if std::mem::replace(&mut self.asking, true) {
            return false;
        }

        let mut losses = Vec::new();
        if !working.is_empty() {
            losses.push(format!(
                "{} stops Nano in: {}. Unfinished tasks stay in the queue.",
                match way {
                    Leaving::Quit => "Quitting",
                    Leaving::Restart => "Restarting",
                },
                working.join(", ")
            ));
        }
        if !unsaved.is_empty() {
            losses.push(format!(
                "Text you wrote is not saved in: {}.",
                unsaved.join(", ")
            ));
        }

        let (unsaved, answers) = match way {
            Leaving::Quit => ("Quit without saving?", ["Quit", "Cancel"]),
            Leaving::Restart => ("Restart without saving?", ["Restart", "Later"]),
        };
        let answer = window.prompt(
            PromptLevel::Warning,
            if working.is_empty() {
                unsaved
            } else {
                "Nano is still working"
            },
            Some(&losses.join("\n\n")),
            &answers,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let agreed = answer.await == Ok(0);
            let _ = this.update_in(cx, |this, window, cx| {
                this.asking = false;
                if agreed {
                    this.end(way, window, cx);
                }
            });
        })
        .detach();
        false
    }

    fn end(&mut self, way: Leaving, window: &mut Window, cx: &mut Context<Self>) {
        self.kept.keep(window);
        match way {
            Leaving::Quit => cx.quit(),
            Leaving::Restart => self.restart_updated(window, cx),
        }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        // The buttons over it belong to the window: they stay when the sidebar goes.
        let bar = TitleBar::new()
            .window_controls(false)
            .h(px(TOP_BAR_HEIGHT))
            .bg(colors.panel)
            .border_color(gpui::transparent_black());
        let rows: Vec<_> = self
            .projects
            .iter()
            .enumerate()
            .map(|(index, project)| self.project_row(index, project, cx))
            .collect();
        div()
            .id("sidebar")
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(colors.panel)
            .border_r_1()
            .border_color(colors.border)
            .child(bar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(18.))
                    .pr(px(10.))
                    .pt_2()
                    .pb_1()
                    .child(ui::caption("Projects", cx))
                    .child(
                        Button::new("add-project")
                            .icon(Icon::new(IconName::FolderPlus))
                            .ghost()
                            .small()
                            .tooltip("Add a project")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_directory(window, cx);
                            })),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    div()
                        .id("projects")
                        .size_full()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.))
                                .px(px(8.))
                                .pb_3()
                                .children(rows),
                        ),
                ),
            )
            .children(self.release_card(cx))
            .into_any_element()
    }

    fn project_row(&self, index: usize, project: &Project, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let current = self.current.as_ref() == Some(&project.id);
        let opened = self.opened.get(&project.id);
        let working =
            opened.is_some_and(|workspace| workspace.read(cx).project.read(cx).is_working());
        let deleting = self.deleting.contains(&project.id);
        let place = match deleting {
            true => "Deleting...".into(),
            false => home_relative(&project.workspace),
        };
        let info = project.clone();
        let row = entry(("project", index), current && opened.is_none(), cx)
            .relative()
            .group(project.id.clone())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open(info.clone(), window, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if current { colors.bright } else { colors.text })
                            .child(project.name.clone()),
                    )
                    .when(!current, |names| {
                        names.child(ui::hint(place, cx).text_size(px(11.)).truncate())
                    }),
            )
            .when(working, |row| {
                row.child(ui::pulse(("project-pulse", index), cx))
            })
            .when(!deleting, |row| row.child(self.project_menu(project, cx)));
        let pages = opened
            .filter(|_| current)
            .map(|workspace| self.pages(workspace, cx));
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(row)
            .children(pages)
            .into_any_element()
    }

    /// What can be done with a project as a whole. The button appears under the pointer.
    fn project_menu(&self, project: &Project, cx: &mut Context<Self>) -> AnyElement {
        let (desktop, project) = (cx.entity(), project.clone());
        let id = project.id.clone();
        let opened = desktop.clone();
        let menu = Button::new("project-menu")
            .icon(Icon::new(IconName::Ellipsis))
            .ghost()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let (desktop, project) = (desktop.clone(), project.clone());
                let delete = PopupMenuItem::new("Delete...").danger();
                menu.item(delete.on_click(move |_, window, cx| {
                    desktop.update(cx, |this, cx| {
                        this.delete_project(project.clone(), window, cx);
                    });
                }))
            });
        let name = id.clone();
        let menu = menu.on_open_change(move |open, _, cx| {
            let id = open.then(|| id.clone());
            opened.update(cx, |this, cx| {
                this.project_menu = id;
                cx.notify();
            });
        });
        over_row(
            name.clone(),
            self.project_menu == Some(name),
            cx.colors().hover,
        )
        .child(menu)
        .into_any_element()
    }

    /// What the current project offers, under its name.
    fn pages(&self, workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let view = workspace.read(cx);
        let page = view.page;
        let project = view.project.read(cx);
        let shown = project.chat.run_id.clone();
        let kind = project.chat.kind;
        let state = project.state.as_ref();
        let questions = state.map_or(0, |state| state.questions.len());
        let go = |id: &'static str, icon: IconName, label: &'static str, active: bool| {
            entry(id, active, cx)
                .child(Icon::new(icon).xsmall().text_color(if active {
                    colors.accent
                } else {
                    colors.dim
                }))
                .child(div().flex_1().text_size(px(13.)).child(label))
        };
        let target = workspace.clone();
        let tasks = go(
            "tasks",
            IconName::ListTodo,
            "Tasks",
            matches!(page, Page::Tasks | Page::Task | Page::Changes),
        )
        .when(questions > 0, |row| {
            row.child(ui::badge(questions.to_string(), colors.amber, cx))
        })
        .on_click(move |_, _, cx| target.update(cx, |view, cx| view.show(Page::Tasks, cx)));
        let target = workspace.clone();
        let new_spec = page == Page::Chat && shown.is_none() && kind != ConversationKind::Work;
        let specs = go(
            "specs",
            IconName::ScrollText,
            "Specifications",
            matches!(
                page,
                Page::Specs | Page::Spec | Page::WriteSpec | Page::Review
            ) || new_spec,
        )
        .on_click(move |_, window, cx| target.update(cx, |view, cx| view.open_specs(window, cx)));
        let target = workspace.clone();
        let files = go("files", IconName::Files, "Files", page == Page::Files).on_click(
            move |_, window, cx| {
                target.update(cx, |view, cx| view.open_files(window, cx));
            },
        );
        let target = workspace.clone();
        let is_git = matches!(
            page,
            Page::Git | Page::Commit | Page::Uncommitted | Page::Branches | Page::Worktrees
        );
        let git = go("git", IconName::GitBranch, "Git", is_git).on_click(move |_, window, cx| {
            target.update(cx, |view, cx| view.open_git(window, cx));
        });
        let target = workspace.clone();
        let settings = go(
            "settings",
            IconName::Settings,
            "Settings",
            page == Page::Settings,
        )
        .on_click(move |_, window, cx| {
            target.update(cx, |view, cx| view.open_settings(window, cx));
        });
        let target = workspace.clone();
        let fresh = go(
            "new-chat",
            IconName::SquarePen,
            "New chat",
            page == Page::Chat && shown.is_none() && !new_spec,
        )
        .on_click(move |_, window, cx| {
            target.update(cx, |view, cx| {
                view.new_chat(ConversationKind::Work, window, cx)
            });
        });

        let shown = shown.as_deref().filter(|_| page == Page::Chat);
        let chats = chats::rows(workspace, shown, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .pl(px(10.))
            .pb_2()
            .child(specs)
            .child(tasks)
            .child(files)
            .child(git)
            .child(settings)
            .child(fresh)
            .children(chats)
            .into_any_element()
    }

    /// Its clicks go through the window: `App::dispatch_action` cannot reach a window that is
    /// handling a click.
    fn navigation(&self, left: f32) -> AnyElement {
        let button = |id: &'static str, icon: IconName| {
            Button::new(id)
                .icon(Icon::new(icon).size(px(16.)))
                .ghost()
                .size(px(28.))
        };
        let sidebar = if self.sidebar_hidden {
            "Show the sidebar"
        } else {
            "Hide the sidebar"
        };
        div()
            .absolute()
            // Pressing a button must not drag the window by the bar under it.
            .occlude()
            .top_0()
            .left(px(left))
            .h(px(TOP_BAR_HEIGHT))
            .w(px(NAVIGATION_WIDTH))
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                button("sidebar-button", IconName::PanelLeft)
                    .tooltip_with_action(sidebar, &ToggleSidebar, None)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
            )
            .child(
                button("back", IconName::ChevronLeft)
                    .tooltip_with_action("Back", &GoBack, None)
                    .disabled(!self.history.can_go_back())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(GoBack), cx)),
            )
            .child(
                button("forward", IconName::ChevronRight)
                    .tooltip_with_action("Forward", &GoForward, None)
                    .disabled(!self.history.can_go_forward())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(GoForward), cx)),
            )
            // Only macOS shows the menus of the application.
            .when(!cfg!(target_os = "macos"), |bar| {
                bar.child(
                    button("about", IconName::Info)
                        .tooltip("About Ferrus")
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(About), cx)),
                )
            })
            .into_any_element()
    }

    /// The bar over the page. With the sidebar hidden it starts after the navigation buttons.
    fn top_bar(&self, inset: f32, cx: &mut Context<Self>) -> TitleBar {
        let colors = cx.colors();
        // On Linux the bar may draw the close button, which would otherwise remove the window without a question.
        let close = cx.listener(|this, _, window, cx| {
            this.may_close(window, cx);
        });
        let bar = TitleBar::new()
            .on_close_window(close)
            .h(px(TOP_BAR_HEIGHT))
            .pl(px(inset))
            .bg(colors.background);
        match self.workspace().cloned() {
            Some(workspace) => workspace.update(cx, |workspace, cx| {
                bar.border_color(colors.border)
                    .child(workspace.crumbs(cx))
                    .child(workspace.status(cx))
            }),
            None => bar.border_color(gpui::transparent_black()),
        }
    }

    fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.colors();
        let (title, text) = match (&self.problem, self.loading, self.projects.is_empty()) {
            (Some(problem), ..) => ("Ferrus is not available", problem.clone()),
            (None, true, _) => ("Ferrus", "Looking for projects...".into()),
            (None, false, true) => (
                "No projects yet",
                "Add a folder with a repository to work on.".into(),
            ),
            (None, false, false) => (
                "Choose a project",
                "Opening one only reads it. Nano starts when you ask it to.".into(),
            ),
        };
        let action = if self.problem.is_some() {
            Some(
                ui::main_button("retry", "Try again")
                    .loading(self.loading)
                    .on_click(cx.listener(|this, _, window, cx| this.reload(None, window, cx))),
            )
        } else if self.projects.is_empty() && !self.loading {
            Some(
                ui::main_button("first", "Add a project")
                    .on_click(cx.listener(|this, _, window, cx| this.choose_directory(window, cx))),
            )
        } else {
            None
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(img(LOGO).size(px(52.)))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.bright)
                    .child(title),
            )
            .child(ui::hint(text, cx).max_w(px(520.)).text_center())
            .children(action)
            .into_any_element()
    }
}

/// Where the panel and history buttons start.
fn navigation_left(window: &Window) -> f32 {
    if cfg!(target_os = "macos") && !window.is_fullscreen() {
        WINDOW_BUTTONS
    } else {
        12.
    }
}

/// Handle an action wherever the focus is, and also when nothing has it.
fn shortcut<A: Action>(
    window: &Window,
    cx: &mut Context<Desktop>,
    handle: impl Fn(&mut Desktop, &A, &mut Window, &mut Context<Desktop>) + 'static,
) {
    let desktop = cx.entity().downgrade();
    let window = window.window_handle();
    let handle = Rc::new(handle);
    // The handler of the application, not of a view.
    let app: &mut App = cx;
    app.on_action(move |action: &A, cx| {
        let (desktop, handle) = (desktop.clone(), handle.clone());
        let action = action.boxed_clone();
        // The window is being updated while it dispatches the action.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                desktop.update(cx, |desktop, cx| {
                    if let Some(action) = action.as_any().downcast_ref() {
                        handle(desktop, action, window, cx);
                    }
                })
            });
        });
    });
}

/// A clickable line of the sidebar.
pub fn entry(id: impl Into<gpui::ElementId>, active: bool, cx: &App) -> Stateful<Div> {
    let colors = cx.colors();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .pl(px(9.))
        .pr(px(10.))
        .py(px(6.))
        .rounded(px(7.))
        .border_l_2()
        .border_color(if active {
            colors.accent
        } else {
            gpui::transparent_black()
        })
        .cursor_pointer()
        .when(active, |row| {
            row.bg(colors.elevated).text_color(colors.bright)
        })
        .when(!active, |row| row.hover(|row| row.bg(colors.hover)))
}

/// Room for the menu of a line of the sidebar, over its end. It is there under the pointer, and as long as the menu is
/// open: hiding one hides the other.
pub fn over_row(row: impl Into<SharedString>, open: bool, background: Hsla) -> Stateful<Div> {
    div()
        .id("menu")
        .absolute()
        .right(px(6.))
        .pl_1()
        .bg(background)
        .when(!open, |menu| {
            menu.invisible().group_hover(row, |menu| menu.visible())
        })
        // The line itself can be clicked.
        .on_click(|_, _, cx| cx.stop_propagation())
}

/// Known projects stay where they are on screen, and new ones lead.
fn keep_order(shown: &[Project], mut read: Vec<Project>) -> Vec<Project> {
    read.sort_by_key(|project| shown.iter().position(|known| known.id == project.id));
    read
}

fn home_relative(path: &str) -> String {
    dirs::home_dir()
        .and_then(|home| {
            let rest = std::path::Path::new(path).strip_prefix(home).ok()?;
            Some(format!("~/{}", rest.display()))
        })
        .unwrap_or_else(|| path.into())
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.colors();
        let page = match self.workspace() {
            Some(workspace) => workspace.clone().into_any_element(),
            None => self.home(cx),
        };
        let left = navigation_left(window);
        let inset = if self.sidebar_hidden {
            left + NAVIGATION_WIDTH + 10.
        } else {
            18.
        };
        div()
            .size_full()
            .relative()
            .flex()
            .bg(colors.background)
            .text_color(colors.text)
            .when(!self.sidebar_hidden, |window| {
                window.child(self.sidebar(cx))
            })
            .child(
                div()
                    .id("main")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.top_bar(inset, cx))
                    .child(div().flex_1().min_h_0().child(page)),
            )
            .child(self.navigation(left))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_project_leads_and_the_others_do_not_move() {
        let project = |id: &str| Project {
            id: id.into(),
            name: id.into(),
            workspace: format!("/{id}"),
            last_opened_at: None,
            available: true,
        };
        let shown = [project("a"), project("b")];
        let read = vec![project("b"), project("new"), project("a")];
        let ids: Vec<_> = keep_order(&shown, read)
            .into_iter()
            .map(|project| project.id)
            .collect();
        assert_eq!(ids, ["new", "a", "b"]);
    }

    /// The menu shows the first key of an action, in whatever context that is.
    #[gpui::test]
    fn the_keys_in_the_edit_menu_do_the_same_in_a_text(cx: &mut gpui::TestAppContext) {
        cx.update(prepare);
        let edit = menus().into_iter().find(|menu| menu.name == "Edit");
        let text = [gpui::KeyContext::parse("Input").unwrap()];
        cx.update(|cx| {
            let keys = cx.key_bindings();
            let keys = keys.borrow();
            let mut count = 0;
            for item in edit.unwrap().items {
                let MenuItem::Action { name, action, .. } = item else {
                    continue;
                };
                let shown = keys.bindings_for_action(action.as_ref()).next().unwrap();
                let (found, _) = keys.bindings_for_input(shown.keystrokes(), &text);
                assert!(found[0].action().partial_eq(action.as_ref()), "{name}");
                count += 1;
            }
            assert_eq!(count, 8);
        });
    }

    /// The window is the active one, as on a desktop: a click is handled while it is being updated.
    #[gpui::test]
    fn the_buttons_of_the_top_bar_work(cx: &mut gpui::TestAppContext) {
        cx.update(prepare);
        let mut desktop = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = desktop.insert(cx.new(|cx| Desktop::new(window, cx)));
            Root::new(view.clone(), window, cx)
        });
        let desktop = desktop.unwrap();
        cx.update(|window, _| window.activate_window());
        desktop.update(cx, |desktop, cx| {
            for project in ["one", "two"] {
                desktop.history.visit(Place {
                    project: project.into(),
                    view: crate::history::View::Tasks,
                });
            }
            cx.notify();
        });
        cx.run_until_parked();

        let left = cx.update(|window, _| navigation_left(window));
        let mut click = |button: f32| {
            let at = gpui::point(px(left + 14. + 30. * button), px(TOP_BAR_HEIGHT / 2.));
            cx.simulate_click(at, gpui::Modifiers::default());
            desktop.read_with(cx, |desktop, _| {
                (
                    desktop.sidebar_hidden,
                    desktop.history.can_go_back(),
                    desktop.history.can_go_forward(),
                )
            })
        };
        assert_eq!(click(0.), (true, true, false));
        assert_eq!(click(1.), (true, false, true));
        assert_eq!(click(2.), (true, true, false));
        assert_eq!(click(0.), (false, true, false));
    }
}
