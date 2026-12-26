//! The conversation on screen, built from transcript updates.

use ferrus::bridge::{Activity, Entry, TranscriptUpdate};

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// What a managed run was asked to do.
    Task(String),
    User(String),
    Assistant(String),
    Tool(Tool),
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
    pub run_id: Option<String>,
    pub items: Vec<Item>,
    pub pending: Vec<Pending>,
    pub activity: Option<Activity>,
    pub tokens: u64,
    /// Whether it takes messages.
    pub live: bool,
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
    /// Show `run_id` from its beginning. Its entries follow in the next update.
    pub fn open(&mut self, run_id: String) {
        *self = Self {
            run_id: Some(run_id),
            // A new conversation is opened by the message that starts it.
            pending: std::mem::take(&mut self.pending),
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
            }
        }

        self.pending
            .retain(|message| !update.accepted.contains(&message.id));
        self.activity = Some(update.activity);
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
                    Some(Activity::Waiting | Activity::Ended { .. })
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
}
