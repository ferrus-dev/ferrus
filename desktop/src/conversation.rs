//! The conversation on screen, built from transcript updates.

use ferrus::bridge::{
    Activity, ConversationKind, DraftOutcome, Entry, ModelChoice, Origin, Subject, TranscriptUpdate,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// What a managed run was asked to do.
    Task(String),
    User(String),
    Assistant(String),
    Tool(Tool),
    Draft(Draft),
    Failure(String),
}

/// A tool call and, once there is one, its result.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub arguments: String,
    pub result: Option<ToolResult>,
}

/// A proposal to save or to change and, once there is one, what became of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub id: String,
    pub text: String,
    /// The milestone a task is for.
    pub origin: Option<Origin>,
    /// The task that comes with a review.
    pub fix_task: Option<String>,
    pub outcome: Option<DraftOutcome>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub failed: bool,
    pub text: String,
}

/// A message that was sent and is not in the journal yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub id: String,
    pub text: String,
}

#[derive(Default)]
pub struct Conversation {
    pub kind: ConversationKind,
    /// The specification it is to archive or to prepare tasks for.
    pub spec: Option<String>,
    /// The IDs of the milestones to prepare tasks for.
    pub milestones: Vec<String>,
    /// What the comments are on that it is to answer, or to turn into a task.
    pub comments_on: Option<Subject>,
    pub run_id: Option<String>,
    pub items: Vec<Item>,
    pub pending: Vec<Pending>,
    pub activity: Option<Activity>,
    /// The model it uses, once it has started.
    pub model: Option<ModelChoice>,
    /// The model the user chose for it, until it uses that one.
    pub choice: Option<ModelChoice>,
    pub tokens: u64,
    /// Whether it takes messages.
    pub live: bool,
    /// The draft the user asked to save, until its outcome arrives.
    pub saving: Option<String>,
    preview: Option<(u64, String)>,
}

/// What changed in [`Conversation::items`], for the list that shows them.
#[derive(Debug, PartialEq)]
pub enum Change {
    Reset,
    /// Items from this one on are new or different.
    From(usize),
}

impl Conversation {
    pub fn new(kind: ConversationKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }

    /// Show `run_id` from its beginning. Its entries follow in the next update.
    pub fn open(&mut self, run_id: String) {
        *self = Self {
            kind: self.kind,
            spec: self.spec.take(),
            comments_on: self.comments_on.take(),
            run_id: Some(run_id),
            // A new conversation is opened by the message that starts it.
            pending: std::mem::take(&mut self.pending),
            choice: self.choice.take(),
            ..Self::default()
        };
    }

    pub fn apply(&mut self, update: TranscriptUpdate) -> Option<Change> {
        // The first update of a conversation being started comes before the answer that names it.
        if self.run_id.is_none() && update.reset && !self.pending.is_empty() {
            self.open(update.run_id.clone());
        }
        if self.run_id.as_deref() != Some(&update.run_id) {
            return None;
        }

        if update.reset {
            self.items.clear();
        }

        let mut first = self.items.len();
        for entry in update.entries {
            match entry {
                Entry::Task { text } => self.items.push(Item::Task(text)),
                Entry::User { text } => self.items.push(Item::User(text)),
                Entry::Assistant { text } => self.items.push(Item::Assistant(text)),
                Entry::Failure { text } => self.items.push(Item::Failure(text)),
                Entry::ToolCall {
                    id,
                    name,
                    arguments,
                } => self.items.push(Item::Tool(Tool {
                    id,
                    name,
                    arguments,
                    result: None,
                })),
                Entry::ToolResult { id, failed, text } => {
                    if let Some(index) = self.finish_tool(&id, ToolResult { failed, text }) {
                        first = first.min(index);
                    }
                }
                Entry::Draft {
                    id,
                    text,
                    origin,
                    fix_task,
                } => self.items.push(Item::Draft(Draft {
                    id,
                    text,
                    origin,
                    fix_task,
                    outcome: None,
                })),
                Entry::DraftResult { id, outcome } => {
                    if let Some(index) = self.settle_draft(&id, outcome) {
                        first = first.min(index);
                    }
                }
            }
        }

        self.pending
            .retain(|message| !update.accepted.contains(&message.id));
        self.activity = Some(update.activity);
        self.model = update.model.or(self.model.take());
        if self.choice == self.model {
            self.choice = None;
        }
        self.tokens = update.tokens;
        self.live = update.live;
        if self.streaming().is_none() && !matches!(self.activity, Some(Activity::Starting)) {
            // The turn is over: its text is an entry now.
            self.preview = None;
        }
        Some(if update.reset {
            Change::Reset
        } else {
            Change::From(first)
        })
    }

    /// The call is among the last items: results follow their calls.
    fn finish_tool(&mut self, id: &str, result: ToolResult) -> Option<usize> {
        let index = self.items.iter().rposition(
            |item| matches!(item, Item::Tool(tool) if tool.id == id && tool.result.is_none()),
        )?;
        if let Item::Tool(tool) = &mut self.items[index] {
            tool.result = Some(result);
        }
        Some(index)
    }

    fn settle_draft(&mut self, id: &str, outcome: DraftOutcome) -> Option<usize> {
        self.saving = None;
        let index = self
            .items
            .iter()
            .rposition(|item| matches!(item, Item::Draft(draft) if draft.id == id))?;
        if let Item::Draft(draft) = &mut self.items[index] {
            draft.outcome = Some(outcome);
        }
        Some(index)
    }

    /// The user wants to save the last draft, or that did not reach Nano.
    pub fn save(&mut self, draft: Option<String>) -> Change {
        self.saving = draft;
        let is_draft = |item: &Item| matches!(item, Item::Draft(_));
        Change::From(self.items.iter().rposition(is_draft).unwrap_or_default())
    }

    /// The draft that waits for the user.
    pub fn undecided(&self) -> Option<&Draft> {
        if !self.live || self.activity != Some(Activity::Deciding) {
            return None;
        }
        let last = self.items.iter().rev().find_map(|item| match item {
            Item::Draft(draft) => Some(draft),
            _ => None,
        });
        last.filter(|draft| draft.outcome.is_none() && self.saving.as_ref() != Some(&draft.id))
    }

    /// The file of the specification that was written, reviewed, or archived here.
    pub fn saved_spec(&self) -> Option<&str> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Draft(Draft {
                outcome: Some(DraftOutcome::Saved { path } | DraftOutcome::Reviewed { path, .. }),
                ..
            }) => Some(path.as_str()),
            _ => None,
        })
    }

    /// The tasks that were queued here, and the specification they are for.
    pub fn queued(&self) -> (Vec<&str>, Option<&str>) {
        let mut tasks = Vec::new();
        let mut spec = None;
        for item in &self.items {
            let Item::Draft(draft) = item else {
                continue;
            };
            match &draft.outcome {
                Some(DraftOutcome::Queued { task_id }) => {
                    tasks.push(task_id.as_str());
                    let origin = draft.origin.as_ref();
                    spec = origin.map(|origin| origin.spec_path.as_str());
                }
                Some(DraftOutcome::Reviewed {
                    path,
                    task_id: Some(task_id),
                    ..
                }) => {
                    tasks.push(task_id.as_str());
                    spec = Some(path.as_str());
                }
                _ => {}
            }
        }
        (tasks, spec)
    }

    pub fn preview(&mut self, run_id: &str, turn: u64, text: String) {
        if self.run_id.as_deref() == Some(run_id) {
            self.preview = Some((turn, text));
        }
    }

    /// The text of the running turn. A preview can arrive after its turn has ended.
    pub fn streaming(&self) -> Option<&str> {
        match (&self.activity, &self.preview) {
            (Some(Activity::Generating { turn }), Some((previewed, text)))
                if turn == previewed && !text.is_empty() =>
            {
                Some(text)
            }
            _ => None,
        }
    }

    /// A message the session refused, to be edited and sent again.
    pub fn refuse(&mut self, id: &str) -> Option<String> {
        let index = self.pending.iter().position(|message| message.id == id)?;
        Some(self.pending.remove(index).text)
    }

    pub fn is_busy(&self) -> bool {
        !self.pending.is_empty()
            || (self.run_id.is_some()
                && !matches!(
                    self.activity,
                    Some(Activity::Waiting | Activity::Deciding | Activity::Ended { .. })
                ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn update(entries: Vec<Entry>, activity: Activity) -> TranscriptUpdate {
        TranscriptUpdate {
            run_id: "run".into(),
            reset: false,
            entries,
            accepted: Vec::new(),
            rejected: None,
            activity,
            model: None,
            tokens: 1,
            live: true,
        }
    }

    fn call(id: &str) -> Entry {
        Entry::ToolCall {
            id: id.into(),
            name: "read_file".into(),
            arguments: "{}".into(),
        }
    }

    fn result(id: &str) -> Entry {
        Entry::ToolResult {
            id: id.into(),
            failed: false,
            text: "ok".into(),
        }
    }

    #[test]
    fn a_result_completes_its_call_and_names_what_to_redraw() {
        let mut chat = Conversation::default();
        chat.open("run".into());
        let first = TranscriptUpdate {
            reset: true,
            ..update(vec![call("1"), call("2")], Activity::Working)
        };
        assert_eq!(chat.apply(first), Some(Change::Reset));

        let change = chat.apply(update(vec![result("1")], Activity::Working));
        assert_eq!(change, Some(Change::From(0)));
        assert_eq!(chat.items.len(), 2);
        assert!(matches!(&chat.items[0], Item::Tool(tool) if tool.result.is_some()));
        assert!(matches!(&chat.items[1], Item::Tool(tool) if tool.result.is_none()));

        let other = TranscriptUpdate {
            run_id: "other".into(),
            ..update(vec![call("3")], Activity::Working)
        };
        assert_eq!(chat.apply(other), None);
        assert_eq!(chat.items.len(), 2);
    }

    #[test]
    fn a_conversation_being_started_takes_its_name_from_the_first_update() {
        let first = TranscriptUpdate {
            reset: true,
            ..update(vec![call("1")], Activity::Working)
        };
        let mut chat = Conversation::default();
        assert_eq!(chat.apply(first.clone()), None);

        chat.pending.push(Pending {
            id: "a".into(),
            text: "Hi".into(),
        });
        assert_eq!(chat.apply(first), Some(Change::Reset));
        assert_eq!(chat.run_id.as_deref(), Some("run"));
        assert_eq!((chat.items.len(), chat.pending.len()), (1, 1));
    }

    #[test]
    fn a_draft_waits_for_one_decision_and_keeps_its_outcome() {
        let draft = |id: &str| Entry::Draft {
            origin: None,
            fix_task: None,
            id: id.into(),
            text: format!("# {id}"),
        };
        let result = |id: &str, outcome| Entry::DraftResult {
            id: id.into(),
            outcome,
        };
        let mut chat = Conversation::default();
        chat.open("run".into());
        chat.apply(update(vec![draft("1")], Activity::Deciding));
        assert_eq!(chat.undecided().unwrap().text, "# 1");
        assert!(!chat.is_busy());

        assert_eq!(chat.save(Some("1".into())), Change::From(0));
        assert_eq!(chat.undecided(), None);
        let declined = result("1", DraftOutcome::Declined);
        let change = chat.apply(update(vec![declined], Activity::Working));
        assert_eq!(change, Some(Change::From(0)));
        assert_eq!((chat.undecided(), chat.saved_spec()), (None, None));

        chat.apply(update(vec![draft("2")], Activity::Deciding));
        assert_eq!(chat.undecided().unwrap().id, "2");
        let saved = DraftOutcome::Saved {
            path: "docs/specs/two.md".into(),
        };
        let ended = Activity::Ended {
            reason: "Finished".into(),
        };
        chat.apply(update(vec![result("2", saved)], ended));
        assert_eq!(chat.saved_spec(), Some("docs/specs/two.md"));
        assert_eq!(chat.undecided(), None);
    }

    #[test]
    fn queued_tasks_are_known_with_their_specification() {
        let draft = |id: &str| Entry::Draft {
            origin: Some(Origin {
                spec_path: "docs/specs/a.md".into(),
                milestone_id: format!("m{id}"),
            }),
            fix_task: None,
            id: id.into(),
            text: "Do it".into(),
        };
        let result = |id: &str, outcome| Entry::DraftResult {
            id: id.into(),
            outcome,
        };
        let queued = |task: &str| DraftOutcome::Queued {
            task_id: task.into(),
        };
        let mut chat = Conversation::default();
        chat.open("run".into());
        assert_eq!(chat.queued(), (Vec::new(), None));
        let entries = vec![
            draft("1"),
            result("1", DraftOutcome::Declined),
            draft("2"),
            result("2", queued("t-001")),
            draft("3"),
            result("3", queued("t-002")),
        ];
        chat.apply(update(entries, Activity::Working));
        let expected = (vec!["t-001", "t-002"], Some("docs/specs/a.md"));
        assert_eq!(chat.queued(), expected);
        assert_eq!(chat.saved_spec(), None);
    }

    #[test]
    fn a_chosen_model_holds_until_the_session_uses_it() {
        let choice = |model: &str| {
            Some(ModelChoice {
                provider: "server".into(),
                model: model.into(),
                reasoning_effort: None,
            })
        };
        let using = |model: &str| TranscriptUpdate {
            model: choice(model),
            ..update(vec![], Activity::Waiting)
        };
        let mut chat = Conversation {
            choice: choice("b"),
            ..Conversation::default()
        };
        chat.open("run".into());
        chat.apply(using("a"));
        assert_eq!((&chat.model, &chat.choice), (&choice("a"), &choice("b")));
        chat.apply(using("b"));
        assert_eq!((&chat.model, &chat.choice), (&choice("b"), &None));
        chat.apply(update(vec![], Activity::Waiting));
        assert_eq!(chat.model, choice("b"));
    }

    #[test]
    fn a_preview_is_shown_only_while_its_turn_runs() {
        let mut chat = Conversation::default();
        chat.open("run".into());
        chat.preview("run", 1, "He".into());
        assert_eq!(chat.streaming(), None);

        chat.apply(update(vec![], Activity::Generating { turn: 1 }));
        chat.preview("run", 1, "Hello".into());
        assert_eq!(chat.streaming(), Some("Hello"));

        let text = Entry::Assistant {
            text: "Hello".into(),
        };
        chat.apply(update(vec![text], Activity::Waiting));
        chat.preview("run", 1, "Hello".into());
        assert_eq!(chat.streaming(), None);
        chat.apply(update(vec![], Activity::Generating { turn: 2 }));
        assert_eq!(chat.streaming(), None);
    }

    #[test]
    fn a_sent_message_waits_until_it_is_committed_or_refused() {
        let pending = |id: &str| Pending {
            id: id.into(),
            text: format!("text {id}"),
        };
        let mut chat = Conversation::default();
        chat.pending.push(pending("a"));
        chat.open("run".into());
        chat.pending.push(pending("b"));
        assert!(chat.is_busy());

        let accepted = TranscriptUpdate {
            accepted: vec!["a".into()],
            ..update(vec![], Activity::Waiting)
        };
        chat.apply(accepted);
        assert_eq!(chat.pending, [pending("b")]);
        assert_eq!(chat.refuse("b").as_deref(), Some("text b"));
        assert_eq!(chat.refuse("b"), None);
        assert!(!chat.is_busy());
    }

    #[test]
    fn a_saved_review_leads_to_its_specification_and_its_task() {
        let mut chat = Conversation::new(ConversationKind::Review);
        chat.open("run".into());
        let draft = Entry::Draft {
            id: "1".into(),
            text: "# Report".into(),
            origin: None,
            fix_task: Some("# Fix".into()),
        };
        chat.apply(update(vec![draft], Activity::Deciding));
        assert_eq!(chat.queued(), (vec![], None));
        let path = "docs/specs/a.md";
        let saved = Entry::DraftResult {
            id: "1".into(),
            outcome: DraftOutcome::Reviewed {
                path: path.into(),
                task_id: Some("t-002".into()),
                review_id: None,
            },
        };
        chat.apply(update(vec![saved], Activity::Working));
        assert_eq!(chat.saved_spec(), Some(path));
        assert_eq!(chat.queued(), (vec!["t-002"], Some(path)));
    }
}
