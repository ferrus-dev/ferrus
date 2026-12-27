//! What the frontend sends to a running session, taken between its turns.

use super::*;
use crate::nano::provider::ModelChoice;

impl<P: Provider, T: Tools, H: Host, J: Journal> Engine<P, T, H, J> {
    fn accept_input(&mut self, command: SessionCommand) -> Result<bool, EndReason> {
        if matches!(
            command,
            SessionCommand::Cancel | SessionCommand::Start { .. }
        ) {
            return Err(EndReason::Cancelled);
        }

        if let SessionCommand::Choose(choice) = command {
            return self.choose(choice).map(|()| false);
        }

        if !self.interactive {
            if !self.commit(SessionEvent::InteractionOpened) {
                return Err(EndReason::JournalFailed);
            }

            self.interactive = true;
        }

        let SessionCommand::Steer { text, input_id } = command else {
            return Ok(false);
        };
        if text.trim().is_empty()
            || text.len() > crate::nano::wire::FRAME_BYTES
            || input_id.as_ref().is_some_and(|id| !valid_id(id))
        {
            return Err(EndReason::ProviderProtocol);
        }

        self.input_capacity(&text)?;
        let previous_no_progress = std::mem::replace(&mut self.budget.no_progress, 0);
        if !self.commit(SessionEvent::UserInput {
            text: text.clone(),
            input_id,
        }) {
            self.budget.no_progress = previous_no_progress;
            return Err(EndReason::JournalFailed);
        }

        self.previous_call = None;
        self.latest_steering = Some(self.messages.len());
        self.messages.push(Message::User { text });
        self.journal
            .checkpoint()
            .map_err(|_| EndReason::JournalFailed)?;
        Ok(true)
    }

    /// The journal names the model before the first request to it.
    fn choose(&mut self, choice: ModelChoice) -> Result<(), EndReason> {
        let settings = self.provider.settings();
        if settings.is_none_or(|settings| settings.choice() == choice) {
            return Ok(());
        }

        if !self.commit(SessionEvent::ModelChosen {
            choice: choice.clone(),
        }) {
            return Err(EndReason::JournalFailed);
        }

        self.provider.choose(choice);
        Ok(())
    }

    pub(super) fn drain_input(&mut self) -> Result<bool, EndReason> {
        let mut accepted = false;
        for _ in 0..8 {
            let command = self
                .commands
                .as_mut()
                .and_then(|commands| commands.try_recv().ok());
            let Some(command) = command else { break };
            accepted |= self.accept_input(command)?;
        }

        Ok(accepted)
    }

    pub(super) async fn wait_for_input(
        &mut self,
        cancellation: &Cancellation,
        deadline: Option<Instant>,
    ) -> Result<(), EndReason> {
        loop {
            let Some(commands) = self.commands.as_mut() else {
                return Err(EndReason::Cancelled);
            };
            match interrupt(commands.recv(), cancellation, deadline).await {
                Ok(Some(command)) => {
                    if self.accept_input(command)? {
                        return Ok(());
                    }
                }
                Ok(None) => return Err(EndReason::Cancelled),
                Err(reason) => return Err(reason),
            }
        }
    }
}
