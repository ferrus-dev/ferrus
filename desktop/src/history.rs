//! Where the window has been, for going back and forward.

use ferrus::bridge::ConversationKind;

const PLACES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Tasks,
    Task(String),
    /// The saved patch of a task.
    Changes(String),
    /// A review of a specification, by its ID.
    Review(String),
    /// The files of the project, and the one that is open.
    Files(Option<Stay>),
    /// The commits of the project.
    Git,
    /// One of them, by its ID.
    Commit(String),
    /// The files that are not committed yet.
    Uncommitted,
    Branches,
    Worktrees,
    Specs,
    Spec(String),
    /// A specification being written by hand.
    WriteSpec,
    Chat(String),
    /// The empty conversation that nothing was sent to yet.
    NewChat(ConversationKind),
    Settings,
}

/// A file that was open. Going to another place in the same file begins another stay, with a number
/// of its own, and the page of files knows where each of them was left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stay {
    pub path: String,
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub project: String,
    pub view: View,
}

#[derive(Default)]
pub struct History {
    places: Vec<Place>,
    at: usize,
}

impl History {
    /// The window shows `place` now. Going somewhere new drops the places ahead.
    pub fn visit(&mut self, place: Place) {
        if self.places.get(self.at) == Some(&place) {
            return;
        }
        self.places.truncate(self.at + 1);
        if let Some(current) = self.places.last_mut()
            && *current.project == *place.project
            && current.view == View::Files(None)
            && matches!(place.view, View::Files(_))
        {
            // The page without a file does not come back once one was opened.
            *current = place;
            return;
        }
        self.places.push(place);
        if self.places.len() > PLACES {
            self.places.remove(0);
        }
        self.at = self.places.len() - 1;
    }

    pub fn can_go_back(&self) -> bool {
        self.at > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.at + 1 < self.places.len()
    }

    pub fn back(&mut self) -> Option<Place> {
        self.at = self.at.checked_sub(1)?;
        self.places.get(self.at).cloned()
    }

    pub fn forward(&mut self) -> Option<Place> {
        let next = self.places.get(self.at + 1)?.clone();
        self.at += 1;
        Some(next)
    }

    /// A conversation is gone for good, and nothing leads to it any more.
    pub fn forget_chat(&mut self, project: &str, run_id: &str) {
        self.forget(|place| {
            place.project == project && matches!(&place.view, View::Chat(id) if id == run_id)
        });
    }

    /// The same for a project.
    pub fn forget_project(&mut self, project: &str) {
        self.forget(|place| place.project == project);
    }

    fn forget(&mut self, gone: impl Fn(&Place) -> bool) {
        let (places, at) = (std::mem::take(&mut self.places), self.at);
        self.at = 0;
        for (index, place) in places.into_iter().enumerate() {
            // Its neighbours may be the same place.
            if !gone(&place) && self.places.last() != Some(&place) {
                self.places.push(place);
            }
            if index == at {
                self.at = self.places.len().saturating_sub(1);
            }
        }
    }

    /// The empty chat of a project became a conversation: going back leads to it.
    pub fn name_chat(&mut self, project: &str, kind: ConversationKind, run_id: &str) {
        for place in &mut self.places {
            if place.project == project && place.view == View::NewChat(kind) {
                place.view = View::Chat(run_id.into());
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const NEW_CHAT: View = View::NewChat(ConversationKind::Work);

    fn place(view: View) -> Place {
        Place {
            project: "p".into(),
            view,
        }
    }

    fn visited(views: impl IntoIterator<Item = View>) -> History {
        let mut history = History::default();
        for view in views {
            history.visit(place(view));
        }
        history
    }

    #[test]
    fn back_and_forward_retrace_the_way() {
        let mut history = visited([View::Tasks, View::Task("t-001".into()), View::Settings]);
        assert!(history.can_go_back() && !history.can_go_forward());
        assert!(history.forward().is_none());

        assert_eq!(history.back().unwrap().view, View::Task("t-001".into()));
        // Arriving is reported like any other change of the screen.
        history.visit(place(View::Task("t-001".into())));
        assert_eq!(history.back().unwrap().view, View::Tasks);
        assert!(history.back().is_none() && !history.can_go_back());
        assert_eq!(history.forward().unwrap().view, View::Task("t-001".into()));
        assert_eq!(history.forward().unwrap().view, View::Settings);
    }

    #[test]
    fn a_new_way_drops_the_places_ahead() {
        let mut history = visited([View::Tasks, View::Settings]);
        history.back();
        history.visit(place(NEW_CHAT));
        assert!(!history.can_go_forward());
        assert_eq!(history.back().unwrap().view, View::Tasks);
    }

    #[test]
    fn each_place_in_a_file_is_found_again() {
        let stay = |path: &str, number| {
            let path = path.into();
            View::Files(Some(Stay { path, number }))
        };
        // The page was empty before a file was chosen.
        let views = [
            View::Specs,
            View::Files(None),
            stay("a", 1),
            stay("a", 2),
            stay("b", 3),
        ];
        let mut history = visited(views);
        for view in [stay("a", 2), stay("a", 1), View::Specs] {
            assert_eq!(history.back().unwrap().view, view);
            history.visit(place(view));
        }
        assert!(!history.can_go_back());
        assert_eq!(history.forward().unwrap().view, stay("a", 1));
    }

    #[test]
    fn an_empty_chat_is_found_again_as_the_conversation_it_became() {
        let new_spec = View::NewChat(ConversationKind::Spec);
        let mut history = visited([new_spec.clone(), NEW_CHAT, View::Settings]);
        history.visit(Place {
            project: "other".into(),
            view: NEW_CHAT,
        });
        history.name_chat("p", ConversationKind::Work, "run");
        assert_eq!(history.back().unwrap().view, View::Settings);
        assert_eq!(history.back().unwrap().view, View::Chat("run".into()));
        assert_eq!(history.back().unwrap().view, new_spec);
        history.forward();
        history.forward();
        assert_eq!(history.forward().unwrap().view, NEW_CHAT);
    }

    #[test]
    fn nothing_leads_to_a_deleted_chat() {
        let chat = |id: &str| View::Chat(id.into());
        let mut history = visited([chat("a"), View::Specs, chat("b"), View::Specs, chat("b")]);
        history.back();
        history.forget_chat("p", "b");
        assert!(!history.can_go_forward());
        assert_eq!(history.back().unwrap().view, chat("a"));
        history.forget_chat("other", "a");
        assert_eq!(history.places.len(), 2);

        let mut history = visited([chat("a")]);
        history.forget_chat("p", "a");
        assert!(!history.can_go_back() && !history.can_go_forward());
        history.visit(place(View::Specs));
        assert_eq!(history.places, [place(View::Specs)]);
    }

    #[test]
    fn the_oldest_places_are_forgotten() {
        let history = visited((0..PLACES + 5).map(|task| View::Task(task.to_string())));
        assert_eq!(history.places.len(), PLACES);
        assert_eq!(history.places[0].view, View::Task("5".into()));
        assert_eq!(history.at, PLACES - 1);
    }
}
