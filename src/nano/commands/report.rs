//! What the model is shown of a command: its state, and the output that is new since the last look.

use super::*;

/// Of longer output the start and the end are shown, and a cursor leads to the rest.
const HEAD: usize = 2 * 1024;
const TAIL: usize = 6 * 1024;
/// The engine ends a session whose tool result is over 32 KiB of JSON. Two streams fit below that.
const HEAD_ENCODED: usize = 3 * 1024;
const TAIL_ENCODED: usize = 10 * 1024;

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub process_id: String,
    pub completion: Completion,
    /// While the command runs, how long it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_ms: Option<u64>,
    /// Whether all it wrote was captured.
    pub output_complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<Stream>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stderr: Option<Stream>,
}

/// New output of one stream. JSON sorts the names, so they are in reading order as well.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub(crate) enum Stream {
    Whole {
        text: String,
    },
    Cut {
        head: String,
        omitted: Omitted,
        tail: String,
    },
}

/// Where `read_output` finds what was left out.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Omitted {
    pub handle: String,
    pub offset: u64,
    pub bytes: u64,
}

impl<B: ExecutionBackend> Commands<B> {
    /// Wait for a command to end, for so long at most, and tell what it did meanwhile.
    pub(super) async fn follow(
        &mut self,
        id: &str,
        wait_ms: u64,
    ) -> std::result::Result<Report, ToolError> {
        self.followed = Some(id.into());
        let state = self.read_process(id, wait_ms).await?;
        let report = self.report(id, &state).await;
        self.followed = None;
        report
    }

    /// The wait was cut short, but the command it was for is known.
    pub(crate) fn interrupted(&mut self) -> Option<ToolOutcome> {
        let id = self.followed.take()?;
        let entry = self.entries.get(&id)?;
        Some(ToolOutcome::Success(json!(*entry.status.borrow())))
    }

    pub(super) async fn report(
        &mut self,
        id: &str,
        state: &Snapshot,
    ) -> std::result::Result<Report, ToolError> {
        let entry = self
            .entries
            .get_mut(id)
            .ok_or_else(super::unknown_process)?;
        let mut streams = [None, None];
        for (index, output) in [&state.stdout, &state.stderr].into_iter().enumerate() {
            let from = entry.shown[index];
            if output.bytes > from {
                let mut file = output::open(&self.directory, &output.handle)?;
                streams[index] = Some(stream(&mut file, output, from).await?);
                entry.shown[index] = output.bytes;
            }
        }

        let [stdout, stderr] = streams;
        Ok(Report {
            process_id: id.into(),
            running_ms: (state.completion == Completion::Running)
                .then(|| u64::try_from(entry.started.elapsed().as_millis()).unwrap_or(u64::MAX)),
            completion: state.completion.clone(),
            output_complete: state.output_complete,
            stdout,
            stderr,
        })
    }
}

async fn stream(
    file: &mut File,
    output: &OutputRef,
    from: u64,
) -> std::result::Result<Stream, ToolError> {
    let new = output.bytes - from;
    if new <= (HEAD + TAIL) as u64 {
        let bytes = output::read(file, from, new as usize).await?;
        let (text, used) = output::fit(&bytes, HEAD_ENCODED + TAIL_ENCODED, false);
        if used == bytes.len() {
            return Ok(Stream::Whole { text });
        }
    }

    let first = output::read(file, from, HEAD.min(new as usize)).await?;
    let (head, used) = output::fit(&first, HEAD_ENCODED, true);
    let offset = from + used as u64;
    let rest = output.bytes - offset;
    let last = output::read(
        file,
        output.bytes - rest.min(TAIL as u64),
        rest.min(TAIL as u64) as usize,
    )
    .await?;
    let (tail, kept) = output::fit_end(&last, TAIL_ENCODED);
    Ok(Stream::Cut {
        head,
        omitted: Omitted {
            handle: output.handle.clone(),
            offset,
            bytes: rest - kept as u64,
        },
        tail,
    })
}

/// Whether a call only waited for a command that goes on: neither progress nor the lack of it.
/// The command's own time limit bounds such waits.
pub(crate) fn is_waiting(name: &str, outcome: &ToolOutcome) -> bool {
    name == "read_process"
        && matches!(outcome, ToolOutcome::Success(value) if value["completion"]["state"] == "running")
}
