//! What the engine does when the model answers with nothing.

use super::*;

const GO_ON: &str = "Your previous response was empty: it had no text and no tool call. Continue the active task from the existing work. Call a tool, or answer in words if everything is done.";

impl<P: Provider, T: Tools, H: Host, J: Journal> Engine<P, T, H, J> {
    /// The same request again tends to get the same answer, and costs as much. So the next one says
    /// what is wrong, and comes later each time, since the server may only need a moment.
    pub(super) async fn ask_to_go_on(
        &mut self,
        cancellation: &Cancellation,
        deadline: Option<Instant>,
    ) -> Result<(), EndReason> {
        if let Some(reason) = self.stop(cancellation, deadline) {
            return Err(reason);
        }

        let text = GO_ON.to_owned();
        if !self.commit(SessionEvent::HostMessage { text: text.clone() }) {
            return Err(EndReason::JournalFailed);
        }

        self.messages.push(Message::User { text });
        self.journal
            .checkpoint()
            .map_err(|_| EndReason::JournalFailed)?;
        let pause = Duration::from_millis(125 << self.budget.no_progress.min(6));
        interrupt(tokio::time::sleep(pause), cancellation, deadline).await
    }
}
