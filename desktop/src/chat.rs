//! The conversation screen: a live chat with Nano, or the transcript of a past or managed run.

use crate::{
    conversation::{Change, Draft, Item, Tool},
    models,
    project::{Project, ProjectEvent},
    review::OpenReview,
    specs::OpenSpec,
    tasks::{OpenTask, is_open},
    theme::{COLUMN_WIDTH, Colors},
    ui,
};
use ferrus::bridge::{
    Activity, Command, ConversationKind, DraftOutcome, MESSAGE_BYTES, ProjectState,
};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FollowMode, FontWeight, Hsla, ListAlignment,
    ListState, SharedString, Subscription, Window, div, img, list, prelude::*, px,
};
use gpui_component::{
    ActiveTheme, Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
    scroll::ScrollableElement,
    text::TextView,
};
use gpui_kit_assets::IconName;
use std::collections::HashSet;

mod picker;

/// Rows laid out beyond the visible ones, so that scrolling does not flicker.
const OVERDRAW: f32 = 600.;
const COMPOSER_ROWS: usize = 8;

pub struct Chat {
    project: Entity<Project>,
    composer: Entity<TextareaState>,
    model: Entity<picker::ModelPicker>,
    list: ListState,
    /// Cards the user opened or closed, by index. Tool calls start closed, drafts open.
    toggled: HashSet<usize>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenSpec> for Chat {}
impl EventEmitter<OpenTask> for Chat {}
impl EventEmitter<OpenReview> for Chat {}

/// What follows the entries of the journal.
enum Extra {
    Streaming(SharedString),
    Pending(SharedString),
    Status(SharedString),
}

impl Chat {
    pub fn new(project: Entity<Project>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, COMPOSER_ROWS)
                .submit_on_enter(true)
        });
        let list = ListState::new(0, ListAlignment::Top, px(OVERDRAW));
        list.set_follow_mode(FollowMode::Tail);
        let _subscriptions = vec![
            cx.subscribe_in(&composer, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.send(window, cx);
                }
            }),
            cx.subscribe_in(&project, window, |this, _, event, window, cx| match event {
                ProjectEvent::Chat(change) => this.sync(change, window, cx),
                ProjectEvent::Refused(text) => this.restore(text, window, cx),
                ProjectEvent::Notice(..)
                | ProjectEvent::Started(_)
                | ProjectEvent::Deleted { .. }
                | ProjectEvent::Diagnostics { .. }
                | ProjectEvent::TextLeft(_)
                | ProjectEvent::OpenLanguageServers
                | ProjectEvent::OpenModelSettings
                | ProjectEvent::Found(_) => {}
            }),
            cx.observe(&project, |_, _, cx| cx.notify()),
        ];
        let mut chat = Self {
            model: cx.new(|cx| picker::ModelPicker::new(project.clone(), window, cx)),
            project,
            composer,
            list,
            toggled: HashSet::new(),
            _subscriptions,
        };
        chat.sync(&Change::Reset, window, cx);
        chat
    }

    fn sync(&mut self, change: &Change, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        let rows = project.chat.items.len() + extras(project).len();
        let placeholder = match project.chat.kind {
            ConversationKind::Work => "Ask Nano to change, explain, or check something",
            ConversationKind::Spec if project.chat.undecided().is_some() => {
                "What should change in the draft"
            }
            ConversationKind::Spec => "Describe the feature, or answer Nano",
            ConversationKind::Archive if project.chat.undecided().is_some() => {
                "What should change in the Outcome"
            }
            ConversationKind::Tasks if project.chat.undecided().is_some() => {
                "What should change in the task"
            }
            ConversationKind::Review if project.chat.undecided().is_some() => {
                "What should change in the review"
            }
            ConversationKind::Archive | ConversationKind::Tasks | ConversationKind::Review => {
                "Say more, or answer Nano"
            }
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_placeholder(placeholder, window, cx);
        });
        match change {
            Change::Reset => {
                self.toggled.clear();
                self.list.reset(rows);
                self.list.set_follow_mode(FollowMode::Tail);
            }
            Change::From(first) => {
                let old = self.list.item_count();
                let first = (*first).min(old).min(rows);
                self.list.splice(first..old, rows - first);
            }
        }
        cx.notify();
    }

    /// Whether there is a message that was not sent.
    pub fn has_draft(&self, cx: &App) -> bool {
        !self.composer.read(cx).value().trim().is_empty()
    }

    /// A page without a bridge draws no input to type in.
    #[cfg(test)]
    pub fn write_draft(&self, text: &str, window: &mut Window, cx: &mut App) {
        let text = text.to_owned();
        self.composer
            .update(cx, |composer, cx| composer.set_value(text, window, cx));
    }

    /// A refused message goes back to the input, before what was typed since.
    fn restore(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            let typed = composer.value();
            let text = if typed.is_empty() {
                text.to_owned()
            } else {
                format!("{text}\n{typed}")
            };
            composer.set_value(text, window, cx);
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_owned();
        if text.is_empty() || text.len() > MESSAGE_BYTES || !self.takes_messages(cx) {
            return;
        }
        self.composer
            .update(cx, |composer, cx| composer.set_value("", window, cx));
        self.project.update(cx, |project, cx| project.say(text, cx));
        self.list.scroll_to_end();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.project.update(cx, |project, cx| {
            if let Some(run_id) = project.chat.run_id.clone() {
                project.order(Command::CancelConversation { run_id }, cx);
            }
        });
    }

    fn takes_messages(&self, cx: &App) -> bool {
        let project = self.project.read(cx);
        project.failure.is_none()
            && match project.chat.run_id {
                Some(_) => project.chat.live,
                None => project.chat.pending.is_empty(),
            }
    }

    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let project = self.project.read(cx);
        let run_id = project.chat.run_id.clone().unwrap_or_default();
        let items = &project.chat.items;
        let content = if let Some(item) = items.get(index) {
            let item = item.clone();
            let id = SharedString::from(format!("{run_id}-{index}"));
            match item {
                Item::Task(text) => message("Task", cx.colors().teal, text_view(id, text), cx),
                Item::User(text) => message("You", cx.colors().accent, text_view(id, text), cx),
                Item::Assistant(text) => message("Nano", cx.colors().teal, text_view(id, text), cx),
                Item::Tool(tool) => self.tool(index, tool, cx),
                Item::Draft(draft) => self.draft(index, draft, id, cx),
                Item::Failure(text) => failure(text, cx),
            }
        } else {
            let extra = extras(project).into_iter().nth(index - items.len());
            match extra {
                Some(Extra::Streaming(text)) => {
                    let id = SharedString::from(format!("{run_id}-streaming"));
                    message("Nano", cx.colors().teal, text_view(id, text), cx)
                }
                Some(Extra::Pending(text)) => {
                    message("You", cx.colors().accent, div().child(text), cx).opacity(0.6)
                }
                Some(Extra::Status(text)) => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(px(39.))
                    .child(ui::pulse("working", cx))
                    .child(ui::mono(text, cx).text_color(cx.colors().dim)),
                None => div(),
            }
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px_6()
            .py(px(9.))
            .when(index == 0, |row| row.pt_6())
            .child(content.w_full().max_w(px(COLUMN_WIDTH)))
            .into_any_element()
    }

    fn tool(&self, index: usize, tool: Tool, cx: &mut Context<Self>) -> gpui::Div {
        let colors = cx.colors();
        let open = self.toggled.contains(&index);
        let failed = tool.result.as_ref().is_some_and(|result| result.failed);
        let (server, name) = tool_name(&tool.name);
        let state = match &tool.result {
            None => ui::pulse(("tool-pulse", index), cx).into_any_element(),
            Some(_) if failed => ui::mono("failed", cx)
                .text_size(px(11.))
                .text_color(colors.danger)
                .into_any_element(),
            Some(_) => div().into_any_element(),
        };
        let head = div()
            .id(("tool", index))
            .flex()
            .items_center()
            .gap_2()
            .px(px(11.))
            .py(px(6.))
            .cursor_pointer()
            .text_color(colors.dim)
            .hover(|head| head.text_color(colors.text))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall(),
            )
            .child(Icon::new(IconName::Wrench).xsmall())
            .when_some(server, |head, server| {
                head.child(ui::mono(server.to_owned(), cx).text_color(colors.dim))
                    .child(ui::mono(">", cx).text_color(colors.border_strong))
            })
            .child(ui::mono(name.to_owned(), cx).text_color(colors.text))
            .child(
                ui::mono(summary(&tool.arguments), cx)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.dim),
            )
            .child(state);
        let body = open.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .pl(px(31.))
                .pr_3()
                .pb(px(10.))
                .child(ui::caption("Input", cx))
                .child(ui::code_box(("tool-input", index), 220., cx).child(tool.arguments))
                .when_some(tool.result, |body, result| {
                    body.child(ui::caption("Output", cx).pt_1()).child(
                        ui::code_box(("tool-output", index), 220., cx)
                            .when(result.failed, |output| output.text_color(colors.danger))
                            .child(result.text),
                    )
                })
        });
        div().pl(px(39.)).child(
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(colors.border_soft)
                .bg(colors.elevated)
                .overflow_hidden()
                .child(head)
                .children(body),
        )
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.toggled.remove(&index) {
            self.toggled.insert(index);
        }
        self.list.remeasure_items(index..index + 1);
        cx.notify();
    }

    fn draft(
        &self,
        index: usize,
        draft: Draft,
        id: SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = cx.colors();
        let chat = &self.project.read(cx).chat;
        let undecided = chat.undecided().is_some_and(|other| other.id == draft.id);
        let saving = chat.live && chat.saving.as_ref() == Some(&draft.id);
        let kind = chat.kind;
        let archive = kind == ConversationKind::Archive;
        let (state, color) = match &draft.outcome {
            Some(DraftOutcome::Saved { .. }) if archive => ("archived", colors.green),
            Some(DraftOutcome::Saved { .. } | DraftOutcome::Reviewed { .. }) => {
                ("saved", colors.green)
            }
            Some(DraftOutcome::Queued { .. }) => ("queued", colors.green),
            Some(DraftOutcome::Declined | DraftOutcome::Undecided) => ("not saved", colors.dim),
            Some(DraftOutcome::Failed { .. }) => ("not accepted", colors.danger),
            None if undecided => ("your decision", colors.amber),
            None if saving => ("saving", colors.dim),
            None => ("not saved", colors.dim),
        };
        // A draft that was replaced only takes up space.
        let replaced = matches!(
            draft.outcome,
            Some(DraftOutcome::Declined | DraftOutcome::Failed { .. })
        );
        let open = self.toggled.contains(&index) == replaced;
        let title = draft
            .text
            .lines()
            .find_map(|line| line.trim().strip_prefix("# "))
            .unwrap_or(match kind {
                ConversationKind::Archive => "Outcome",
                ConversationKind::Tasks => "Task",
                ConversationKind::Review => "Review",
                ConversationKind::Work | ConversationKind::Spec => "Specification",
            })
            .to_owned();
        let head = div()
            .id(("draft", index))
            .flex()
            .items_center()
            .gap_2()
            .px(px(14.))
            .py(px(9.))
            .cursor_pointer()
            .text_color(colors.dim)
            .hover(|head| head.text_color(colors.text))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(index, cx)))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall(),
            )
            .child(
                Icon::new(match kind {
                    ConversationKind::Tasks => IconName::ListTodo,
                    ConversationKind::Review => IconName::SearchCheck,
                    _ => IconName::ScrollText,
                })
                .xsmall(),
            )
            .children(
                draft
                    .origin
                    .as_ref()
                    .map(|origin| ui::badge(origin.milestone_id.clone(), colors.dim, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.bright)
                    .child(title),
            )
            .child(ui::badge(state, color, cx));
        let body = open.then(|| {
            div()
                .px(px(16.))
                .py(px(12.))
                .border_t_1()
                .border_color(colors.border_soft)
                .line_height(px(23.))
                .child(text_view(id.clone(), draft.text.clone()))
                .children(draft.fix_task.clone().map(|task| {
                    div()
                        .mt_4()
                        .pt_3()
                        .border_t_1()
                        .border_color(colors.border_soft)
                        .child(ui::caption("The task that corrects it", cx).mb_2())
                        .child(text_view(format!("{id}-task").into(), task))
                }))
        });
        let foot = self.draft_foot(index, &draft, undecided, cx);
        div().pl(px(39.)).child(
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(if undecided {
                    colors.amber.opacity(0.5)
                } else {
                    colors.border
                })
                .bg(colors.panel)
                .overflow_hidden()
                .child(head)
                .children(body)
                .children(foot),
        )
    }

    /// What became of the draft, or the buttons to decide.
    fn draft_foot(
        &self,
        index: usize,
        draft: &Draft,
        undecided: bool,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let content = match &draft.outcome {
            Some(DraftOutcome::Saved { path }) => {
                let open = path.clone();
                saved_as(path, cx).child(
                    ui::small_button(("open-draft", index), "Open")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSpec(open.clone())))),
                )
            }
            Some(DraftOutcome::Reviewed {
                path,
                task_id,
                review_id,
            }) => {
                let open = path.clone();
                let review = review_id.clone().map(|id| {
                    ui::small_button(("open-review", index), "Comments and changes")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenReview(id.clone()))))
                });
                saved_as(path, cx)
                    .children(review)
                    .children(task_id.clone().map(|id| {
                        ui::small_button(("open-task", index), format!("Open {id}"))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(id.clone()))))
                    }))
                    .child(
                        ui::small_button(("open-draft", index), "Open").on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(OpenSpec(open.clone()))),
                        ),
                    )
            }
            Some(DraftOutcome::Queued { task_id }) => {
                let open = task_id.clone();
                saved_as(task_id, cx).child(
                    ui::small_button(("open-draft", index), "Open")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTask(open.clone())))),
                )
            }
            Some(DraftOutcome::Failed { text }) => {
                div().child(ui::hint(text.clone(), cx).flex_1().min_w_0())
            }
            _ if undecided => self.decision(index, draft.fix_task.is_some(), cx),
            _ => return None,
        };
        Some(
            content
                .flex()
                .items_center()
                .gap_3()
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(cx.colors().border_soft),
        )
    }

    /// `fixes` says whether a review comes with a task.
    fn decision(&self, index: usize, fixes: bool, cx: &mut Context<Self>) -> gpui::Div {
        let project = self.project.read(cx);
        let state = project.state.as_ref();
        let stopped = state.filter(|state| !state.queue_running && state.can_run_tasks());
        let (hint, save) = match project.chat.kind {
            ConversationKind::Archive => (
                "Archive the specification with this text, or write below what to change.".into(),
                "Archive specification",
            ),
            ConversationKind::Tasks => (queue_hint(state), "Add to the queue"),
            ConversationKind::Review if fixes => (queue_hint(state), "Save and queue the task"),
            ConversationKind::Review => (
                "Save the review, or write below what to change.".into(),
                "Save review",
            ),
            ConversationKind::Work | ConversationKind::Spec => (
                "Save it, or write below what to change.".into(),
                "Save specification",
            ),
        };
        let queues = fixes || project.chat.kind == ConversationKind::Tasks;
        let starts = queues && stopped.is_some();
        let save_as = |id: &'static str, start: bool| {
            let button = if start {
                ui::main_button(
                    (id, index),
                    if fixes {
                        "Save and start"
                    } else {
                        "Add and start"
                    },
                )
            } else if starts {
                ui::small_button((id, index), save)
            } else {
                ui::main_button((id, index), save)
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.project
                    .update(cx, |project, cx| project.save_draft(start, cx));
            }))
        };
        div()
            .child(ui::hint(hint, cx).flex_1().min_w_0())
            .child(save_as("save-draft", false))
            .when(starts, |foot| foot.child(save_as("start-draft", true)))
    }

    fn welcome(&self, cx: &App) -> AnyElement {
        let colors = cx.colors();
        let project = self.project.read(cx);
        let (title, text) = match project.chat.kind {
            ConversationKind::Work => (
                "What are we building?",
                format!(
                    "Nano works in {} and edits its files.",
                    project.info.workspace
                ),
            ),
            ConversationKind::Spec => (
                "What should be specified?",
                "Describe a feature. Nano reads the project, asks what is unclear, and shows a draft. Nothing is written until you save it.".into(),
            ),
            ConversationKind::Archive => (
                "Archiving a specification",
                "Nano reads what its tasks delivered and sums it up. Nothing is archived until you approve the text.".into(),
            ),
            ConversationKind::Tasks => (
                "Starting milestones",
                "Nano writes a task for each milestone. Nothing is queued until you approve it.".into(),
            ),
            ConversationKind::Review => (
                "Reviewing a specification",
                "Nano reads everything its tasks changed, as one diff. Nothing is saved or queued until you approve it.".into(),
            ),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(img(crate::assets::LOGO).size(px(52.)))
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.bright)
                    .child(title),
            )
            .child(ui::hint(text, cx).max_w(px(520.)).text_center())
            .into_any_element()
    }

    fn footer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let project = self.project.read(cx);
        if project.chat.run_id.is_some() && !project.chat.live && !project.chat.is_busy() {
            return self.closed_footer(cx);
        }

        let colors = cx.colors();
        let working = project.chat.live && project.chat.is_busy();
        let kind = project.chat.kind;
        let replaces = project.chat.run_id.is_none() && project.has_live(kind);
        let tokens = project.chat.tokens;
        let length = self.composer.read(cx).value().len();
        let ready = length > 0 && self.takes_messages(cx);
        let hint = if length > MESSAGE_BYTES {
            Some((
                "Too long for one message. Put the text in a file and refer to it.",
                colors.danger,
            ))
        } else if replaces {
            let text = match kind {
                ConversationKind::Work => "The first message ends the current chat.",
                ConversationKind::Spec
                | ConversationKind::Archive
                | ConversationKind::Tasks
                | ConversationKind::Review => {
                    "The first message ends the other conversation about a specification."
                }
            };
            Some((text, colors.dim))
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .pl(px(8.))
                    .pr(px(7.))
                    .py(px(7.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(colors.border_strong)
                    .bg(colors.panel)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Textarea::new(&self.composer).appearance(false)),
                    )
                    .when(working, |field| {
                        field.child(
                            Button::new("stop")
                                .icon(Icon::new(IconName::Square))
                                .outline()
                                .tooltip("Stop and end this chat")
                                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                        )
                    })
                    .child(
                        Button::new("send")
                            .icon(Icon::new(IconName::ArrowUp))
                            .primary()
                            .disabled(!ready || length > MESSAGE_BYTES)
                            .tooltip(if working {
                                "Send while it works"
                            } else {
                                "Send"
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pr(px(6.))
                    .child(self.model.clone())
                    .child(
                        ui::mono(
                            if tokens > 0 {
                                format!(
                                    "{} tokens   enter send   shift+enter line",
                                    ui::tokens(tokens)
                                )
                            } else {
                                "enter send   shift+enter line".into()
                            },
                            cx,
                        )
                        .text_size(px(11.))
                        .text_color(colors.dim),
                    ),
            )
            .children(hint.map(|(text, color)| {
                ui::hint(text, cx)
                    .px(px(10.))
                    .text_size(px(12.))
                    .text_color(color)
            }))
    }

    /// A finished chat, or a run of the queue: there is no one to talk to.
    fn closed_footer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let colors = cx.colors();
        let project = self.project.read(cx);
        let kind = project.chat.kind;
        let archive = kind == ConversationKind::Archive;
        let (tasks, milestones_of) = project.chat.queued();
        let saved = project
            .chat
            .saved_spec()
            .or(milestones_of)
            .map(str::to_owned);
        let text = match (&saved, project.activity()) {
            (Some(_), _) if kind == ConversationKind::Review => match tasks.first() {
                Some(task) => {
                    format!("The review is saved, and {task} is queued. This is its history.")
                }
                None => "The review is saved. This is its history.".into(),
            },
            (Some(_), _) if !tasks.is_empty() => {
                format!("Queued: {}. This is its history.", tasks.join(", "))
            }
            (Some(_), _) if archive => "The specification is archived. This is its history.".into(),
            (Some(_), _) => "The specification is saved. This is its history.".into(),
            (None, Some(Activity::Ended { reason })) => {
                format!("{reason}. This is its history.")
            }
            _ => "This run belongs to the queue and is only shown here.".into(),
        };
        let again = match kind {
            ConversationKind::Work => Some("New chat"),
            ConversationKind::Spec => Some("New specification"),
            // These start from the page of a specification.
            ConversationKind::Archive | ConversationKind::Tasks | ConversationKind::Review => None,
        };
        let spec = saved.or_else(|| project.chat.spec.clone());
        div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_2()
            .rounded(px(10.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.panel)
            .gap_2()
            .child(ui::hint(text, cx).flex_1().min_w_0())
            .children(project.chat.model.as_ref().map(|model| {
                ui::mono(models::describe(project.models.as_ref(), model), cx)
                    .max_w(px(320.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(colors.dim)
            }))
            .children(again.map(|again| {
                ui::small_button("fresh", again).on_click(cx.listener(move |this, _, _, cx| {
                    this.project
                        .update(cx, |project, cx| project.new_conversation(kind, cx));
                }))
            }))
            .children(spec.map(|path| {
                ui::main_button("saved", "Open specification")
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSpec(path.clone()))))
            }))
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let body = if self.list.item_count() == 0 {
            self.welcome(cx)
        } else {
            div()
                .size_full()
                .child(
                    list(self.list.clone(), move |index, _, cx| {
                        view.update(cx, |this, cx| this.row(index, cx))
                    })
                    .size_full(),
                )
                .vertical_scrollbar(&self.list)
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().relative().child(body))
            .child(
                div()
                    .flex()
                    .justify_center()
                    .px_6()
                    .pb_4()
                    .pt_2()
                    .child(self.footer(cx).w_full().max_w(px(COLUMN_WIDTH))),
            )
    }
}

/// The name a draft was saved under.
fn saved_as(name: &str, cx: &App) -> gpui::Div {
    div().child(
        ui::mono(name.to_owned(), cx)
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(cx.colors().dim),
    )
}

/// What happens to a task once it is approved.
fn queue_hint(state: Option<&ProjectState>) -> String {
    let Some(state) = state else {
        return String::new();
    };
    if !state.queue_running && !state.can_run_tasks() {
        return "The queue cannot run yet: the Tasks page says what it needs.".into();
    }

    let decide = "Approve it, or write below what to change.";
    match state.tasks.iter().filter(|task| is_open(task)).count() {
        _ if state.queue_running => format!("{decide} The queue is on, so it starts by itself."),
        0 => decide.into(),
        1 => format!("{decide} Starting the queue also starts the task that waits there."),
        count => format!("{decide} Starting the queue also starts the {count} tasks there."),
    }
}

fn extras(project: &Project) -> Vec<Extra> {
    let chat = &project.chat;
    let mut extras = Vec::new();
    if let Some(text) = chat.streaming() {
        extras.push(Extra::Streaming(text.to_owned().into()));
    }
    extras.extend(
        chat.pending
            .iter()
            .map(|message| Extra::Pending(message.text.clone().into())),
    );
    if project.failure.is_none()
        && chat.is_busy()
        && extras
            .iter()
            .all(|extra| !matches!(extra, Extra::Streaming(_)))
    {
        let text = match &chat.activity {
            None | Some(Activity::Starting) => "starting".into(),
            Some(Activity::Tool { name }) => format!("running {name}"),
            Some(Activity::Generating { .. }) => "thinking".into(),
            _ => "working".into(),
        };
        extras.push(Extra::Status(text.into()));
    }
    extras
}

fn text_view(id: SharedString, text: impl Into<SharedString>) -> impl IntoElement {
    TextView::markdown(id, text.into()).selectable(true)
}

fn message(who: &'static str, color: Hsla, content: impl IntoElement, cx: &App) -> gpui::Div {
    let colors = cx.colors();
    let avatar = div()
        .flex_none()
        .size(px(26.))
        .mt(px(1.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .bg(colors.soft(color))
        .text_color(color)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(&who[..1]);
    div().flex().gap(px(13.)).child(avatar).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                ui::mono(who, cx)
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.bright),
            )
            .child(div().line_height(px(23.)).child(content)),
    )
}

fn failure(text: String, cx: &App) -> gpui::Div {
    let colors = cx.colors();
    div().pl(px(39.)).child(
        ui::callout(colors.danger, cx)
            .flex_row()
            .items_center()
            .child(
                Icon::new(IconName::CircleAlert)
                    .small()
                    .text_color(colors.danger),
            )
            .child(div().flex_1().min_w_0().child(text)),
    )
}

/// External tools are named `mcp_<server>_<tool>`.
fn tool_name(name: &str) -> (Option<&str>, &str) {
    name.strip_prefix("mcp_")
        .and_then(|name| name.split_once('_'))
        .map_or((None, name), |(server, tool)| (Some(server), tool))
}

/// The first argument worth reading on the closed card.
fn summary(arguments: &str) -> String {
    let Ok(serde_json::Value::Object(arguments)) = serde_json::from_str(arguments) else {
        return String::new();
    };
    ["path", "command", "query", "pattern", "name", "content"]
        .iter()
        .find_map(|key| arguments.get(*key)?.as_str())
        .and_then(|text| text.lines().next())
        .map(|line| line.chars().take(120).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_card_names_its_server_and_main_argument() {
        assert_eq!(tool_name("read_file"), (None, "read_file"));
        assert_eq!(tool_name("mcp_docs_find_page"), (Some("docs"), "find_page"));
        assert_eq!(summary(r#"{"timeout":1,"command":"ls\npwd"}"#), "ls");
        assert_eq!(summary("not json"), "");
    }
}
