//! The branches of the repository: the way to another one, and to a new one.

use super::{Seen, seen, work};
use crate::{
    project::{Project, ask},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{Answer, Branch, Branches, Command, GitAction, GitName, GitNameKind};
use gpui::{
    App, Context, Div, Entity, EventEmitter, SharedString, Subscription, UniformListScrollHandle,
    Window, div, prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable, Icon, Sizable,
    button::ButtonVariants,
    input::{Input, InputEvent, InputState},
};
use gpui_kit_assets::IconName;
use std::ops::Range;

const ROW_HEIGHT: f32 = 50.;

/// The user wants another branch. Text of them may not be saved yet, and tasks may go on.
pub struct AskToSwitch(pub Command);

/// It is checked out now, as this says.
pub struct Switched(pub SharedString);

impl EventEmitter<AskToSwitch> for BranchesView {}
impl EventEmitter<Switched> for BranchesView {}

pub struct BranchesView {
    project: Entity<Project>,
    branches: Option<Result<Branches, String>>,
    /// The state that they were read in.
    seen: Seen,
    /// The name of a new branch.
    name: Entity<InputState>,
    /// Where it begins, when that is not the present commit.
    from: Option<GitName>,
    search: Entity<InputState>,
    /// The user has asked for a branch, and the answer has not come yet.
    asked: bool,
    problem: Option<SharedString>,
    scroll: UniformListScrollHandle,
    _events: [Subscription; 3],
}

/// What the list has, by the place in its part of the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Local(usize),
    /// Those of servers begin here.
    Title,
    Remote(usize),
}

impl BranchesView {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Name of a new branch"));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a branch"));
        Self {
            _events: [
                cx.observe_in(&project, window, |this, project, window, cx| {
                    let state = project.read(cx).state.as_ref();
                    let seen = state.map(seen).unwrap_or_default();
                    if this.branches.is_some() && seen != this.seen {
                        this.read(window, cx);
                    }
                    // What Git is doing is a part of the page.
                    cx.notify();
                }),
                cx.subscribe(&name, |this, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.create(cx);
                    }
                    cx.notify();
                }),
                cx.observe(&search, |_, _, cx| cx.notify()),
            ],
            project,
            branches: None,
            seen: Seen::default(),
            name,
            from: None,
            search,
            asked: false,
            problem: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.project.read(cx).state.as_ref();
        self.seen = state.map(seen).unwrap_or_default();
        let command = Command::ReadBranches;
        ask(&self.project, command, window, cx, |this, answer, _, _| {
            this.branches = Some(answer.and_then(|answer| match answer {
                Answer::Branches { branches } => Ok(branches),
                _ => Err("ferrus did not return the branches".into()),
            }));
        });
    }

    /// Have Git do what [`AskToSwitch`] asked for.
    pub fn switch(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.asked = true;
        self.problem = None;
        ask(
            &self.project,
            command,
            window,
            cx,
            |this, answer, window, cx| {
                this.asked = false;
                match answer {
                    Ok(Answer::GitDone {
                        text,
                        stopped: false,
                    }) => {
                        this.from = None;
                        this.name
                            .update(cx, |name, cx| name.set_value("", window, cx));
                        cx.emit(Switched(text.into()));
                    }
                    Ok(Answer::GitDone { text, .. }) => this.problem = Some(text.into()),
                    Ok(_) => this.problem = Some("ferrus did not say what it did".into()),
                    Err(error) => this.problem = Some(error.into()),
                }
                this.read(window, cx);
            },
        );
        cx.notify();
    }

    fn is_idle(&self, cx: &App) -> bool {
        !self.asked && work::action(&self.project, cx).is_none()
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if !name.is_empty() && self.is_idle(cx) {
            let from = self.from.clone();
            cx.emit(AskToSwitch(Command::CreateBranch { name, from }));
        }
    }

    fn form(&self, branches: &Branches, cx: &mut Context<Self>) -> Div {
        let empty = self.name.read(cx).value().trim().is_empty();
        let begin = match (&self.from, &branches.current) {
            (Some(from), _) => format!("It begins at {}.", from.name),
            (None, Some(current)) => format!("It begins at {current}, where you are now."),
            (None, None) => "It begins at the commit that is checked out.".into(),
        };
        let back = ui::small_button("from-here", "Begin where I am now")
            .ghost()
            .on_click(cx.listener(|this, _, _, cx| {
                this.from = None;
                cx.notify();
            }));
        let create = ui::main_button("create-branch", "Create and switch")
            .loading(work::action(&self.project, cx) == Some(GitAction::CreateBranch))
            .disabled(empty || !self.is_idle(cx))
            .on_click(cx.listener(|this, _, _, cx| this.create(cx)));
        ui::card(cx)
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.name)))
                    .child(create),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::hint(begin, cx).min_w_0().truncate())
                    .children(self.from.is_some().then_some(back)),
            )
    }

    fn rows(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let Some(Ok(branches)) = &self.branches else {
            return Vec::new();
        };
        let rows = found(branches, &self.search.read(cx).value());
        let rows = rows.get(range.clone()).unwrap_or_default();
        let rows = range.zip(rows).map(|(index, row)| {
            let line = div()
                .w_full()
                .h(px(ROW_HEIGHT))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .when(index > 0, |line| line.border_t_1())
                .border_color(cx.colors().border_soft);
            match row {
                Row::Title => line.child(ui::hint(
                    "On the server, as it was when Git asked last. A switch makes a branch here that follows it.",
                    cx,
                )),
                Row::Local(at) => match branches.local.get(*at) {
                    Some(branch) => self.row(line, index, branch, GitNameKind::Branch, branches, cx),
                    None => line,
                },
                Row::Remote(at) => match branches.remote.get(*at) {
                    Some(branch) => self.row(line, index, branch, GitNameKind::Remote, branches, cx),
                    None => line,
                },
            }
        });
        rows.collect()
    }

    fn row(
        &self,
        line: Div,
        index: usize,
        branch: &Branch,
        kind: GitNameKind,
        branches: &Branches,
        cx: &Context<Self>,
    ) -> Div {
        let colors = cx.colors();
        let is_local = kind == GitNameKind::Branch;
        let is_current = is_local && branches.current.as_ref() == Some(&branch.name);
        let about = match &branch.worktree {
            Some(path) => format!("Checked out in {path}"),
            None => format!("{}, {}", branch.subject, ui::long_time(&branch.written_at)),
        };
        let distance = branch.upstream.iter().flat_map(|there| {
            let ahead = (there.ahead > 0).then(|| format!("{} ahead", there.ahead));
            let behind = (there.behind > 0).then(|| format!("{} behind", there.behind));
            ahead.into_iter().chain(behind)
        });
        let name = GitName {
            kind,
            name: branch.name.clone(),
        };
        let (from, to) = (name.clone(), name);
        let begin = ui::small_button(("branch-from", index), "New from it")
            .ghost()
            .tooltip("Begin the new branch there")
            .on_click(cx.listener(move |this, _, window, cx| {
                this.from = Some(from.clone());
                this.name.update(cx, |name, cx| name.focus(window, cx));
                cx.notify();
            }));
        let switch = ui::small_button(("switch-branch", index), "Switch")
            .disabled(branch.worktree.is_some() || !self.is_idle(cx))
            .on_click(cx.listener(move |_, _, _, cx| {
                let to = to.clone();
                cx.emit(AskToSwitch(Command::SwitchBranch { to }));
            }));
        let color = if is_local { colors.accent } else { colors.teal };
        line.child(
            Icon::new(IconName::GitBranch)
                .xsmall()
                .flex_none()
                .text_color(color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_color(colors.bright)
                        .child(SharedString::from(branch.name.clone())),
                )
                .child(ui::hint(about, cx).text_size(px(11.5)).truncate()),
        )
        .children(distance.map(|text| ui::badge(text, colors.amber, cx)))
        .when(is_current, |line| {
            line.child(ui::badge("you are here", colors.accent, cx))
        })
        .when(!is_current, |line| line.child(begin).child(switch))
    }

    fn list(&self, branches: &Branches, cx: &mut Context<Self>) -> Div {
        let colors = cx.colors();
        let count = found(branches, &self.search.read(cx).value()).len();
        if count == 0 {
            return div().child(ui::hint("There is no such branch.", cx));
        }
        let list = uniform_list("branches", count, cx.processor(Self::rows));
        let list = list.track_scroll(&self.scroll);
        // As high as its rows, as long as there is room for them.
        let height = px(count as f32 * ROW_HEIGHT + 2.);
        div().flex_1().min_h_0().child(
            div()
                .h(height)
                .max_h_full()
                .rounded(px(10.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.panel)
                .overflow_hidden()
                .child(list.size_full()),
        )
    }
}

/// The branches whose names have the text, the one that is checked out first.
fn found(branches: &Branches, text: &str) -> Vec<Row> {
    let text = text.trim().to_lowercase();
    let fits = |branch: &Branch| branch.name.to_lowercase().contains(&text);
    let places = |list: &[Branch]| -> Vec<_> {
        let list = list.iter().enumerate();
        list.filter(|(_, branch)| fits(branch))
            .map(|(at, _)| at)
            .collect()
    };
    let mut local = places(&branches.local);
    let is_current = |at: &usize| {
        let name = branches.local.get(*at).map(|branch| &branch.name);
        name.is_some() && name == branches.current.as_ref()
    };
    local.sort_by_key(|at| !is_current(at));
    let remote = places(&branches.remote);
    let title = (!remote.is_empty()).then_some(Row::Title);
    let local = local.into_iter().map(Row::Local);
    let remote = remote.into_iter().map(Row::Remote);
    local.chain(title).chain(remote).collect()
}

impl Render for BranchesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problem = self.problem.as_ref().map(|problem| {
            let close = cx.listener(|this, _, _, cx| {
                this.problem = None;
                cx.notify();
            });
            work::problem(problem, close, cx)
        });
        let more = matches!(&self.branches, Some(Ok(branches)) if branches.more);
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::heading("Branches", cx).text_size(px(17.)))
                    .child(ui::hint(
                        "Files that you have not committed come along to another branch.",
                        cx,
                    )),
            )
            .when(more, |head| {
                head.child(ui::badge("there are older ones", cx.colors().amber, cx))
            })
            .child(div().w(px(220.)).child(Input::new(&self.search)));
        let column = div()
            .size_full()
            .max_w(px(COLUMN_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .child(head)
            .children(work::progress(&self.project, cx))
            .children(problem);
        let column = match &self.branches {
            None => column.child(ui::hint("Reading the branches...", cx)),
            Some(Err(error)) => {
                let error = SharedString::from(error);
                column.child(ui::callout(cx.colors().danger, cx).child(error))
            }
            Some(Ok(branches)) => column
                .child(self.form(branches, cx))
                .child(self.list(branches, cx)),
        };
        div()
            .size_full()
            .flex()
            .justify_center()
            .p_6()
            .child(column)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_present_branch_is_first_and_servers_come_after() {
        let branch = |name: &str| Branch {
            name: name.into(),
            written_at: String::new(),
            subject: String::new(),
            upstream: None,
            worktree: None,
        };
        let branches = Branches {
            current: Some("main".into()),
            local: ["feat/Git", "main", "fix"].map(branch).into(),
            remote: ["origin/feat/git", "origin/old"].map(branch).into(),
            more: false,
        };
        use Row::{Local, Remote, Title};
        let all = [Local(1), Local(0), Local(2), Title, Remote(0), Remote(1)];
        assert_eq!(found(&branches, ""), all);
        assert_eq!(found(&branches, " GIT"), [Local(0), Title, Remote(0)]);
        assert_eq!(found(&branches, "fix"), [Local(2)]);
        assert_eq!(found(&branches, "none"), []);
    }
}
