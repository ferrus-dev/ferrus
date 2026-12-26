//! Where the window has been, for going back and forward.

use ferrus::bridge::ConversationKind;

const PLACES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Tasks,
    Task(String),
    /// The saved patch of a task.
    Changes(String),
    Specs,
    Spec(String),
    /// A specification being written by hand.
    WriteSpec,
    Chat(String),
    /// The empty conversation that nothing was sent to yet.
    NewChat(ConversationKind),
    Settings,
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
    fn the_oldest_places_are_forgotten() {
        let history = visited((0..PLACES + 5).map(|task| View::Task(task.to_string())));
        assert_eq!(history.places.len(), PLACES);
        assert_eq!(history.places[0].view, View::Task("5".into()));
        assert_eq!(history.at, PLACES - 1);
    }
}
