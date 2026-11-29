//! Optional Run console notes, stdout capture, and completion callbacks.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use gpui::Context;
use tempest_run::Target;

use crate::{
    foundation::Foundation,
    state::{
        runs::{Run, RunId, State as RunState},
        terminal::{Emulator, Stream},
    },
};

const CAPTURE_LIMIT: usize = 16 * 1024 * 1024;

pub(crate) type Capture = Arc<Mutex<Vec<u8>>>;

#[derive(Clone)]
pub(crate) struct Note {
    pub(crate) line: String,
    pub(crate) text: String,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) notes: HashMap<RunId, Note>,
    pub(crate) captures: HashMap<RunId, Capture>,
    #[cfg(test)]
    pub(crate) finished: Vec<(RunId, RunState)>,
}

impl State {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn forget(&mut self, id: RunId) {
        self.notes.remove(&id);
        self.captures.remove(&id);
    }

    pub(crate) fn begin_capture(&self, id: RunId, slot: &OnceLock<Capture>) {
        if let Some(capture) = self.captures.get(&id) {
            capture.lock().unwrap().clear();
            let _ = slot.set(capture.clone());
        }
    }

    pub(crate) fn write_note(&self, id: RunId, target: &Target, emulator: &mut Emulator) {
        if let Some(note) = self.notes.get(&id)
            && let Target::Command { line, .. } = target
            && line == &note.line
        {
            emulator.advance(Stream::Stdout, note.text.as_bytes());
            emulator.advance(Stream::Stdout, b"\r\n");
        }
    }
}

pub(crate) fn capture_stdout(capture: Option<&Capture>, stream: Stream, bytes: &[u8]) {
    if let Some(capture) = capture
        && stream == Stream::Stdout
    {
        let mut output = capture.lock().unwrap();
        let remaining = CAPTURE_LIMIT.saturating_sub(output.len());
        output.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
    }
}

pub(crate) fn finish_state(run: &Run, state: &RunState) -> RunState {
    // Preserve the console's exit status while distinguishing a cancelled run
    // from a completed run for consumers of captured output.
    if run.state == RunState::Stopping {
        RunState::Stopped
    } else {
        state.clone()
    }
}

impl Foundation {
    pub(crate) fn run_finished(&mut self, _id: RunId, _state: &RunState, _cx: &mut Context<Self>) {
        #[cfg(test)]
        self.runs.hooks.finished.push((_id, _state.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_keeps_at_most_sixteen_mib_of_stdout() {
        let capture = Capture::default();
        capture_stdout(Some(&capture), Stream::Stderr, b"ignored");
        capture_stdout(
            Some(&capture),
            Stream::Stdout,
            &vec![b'a'; CAPTURE_LIMIT - 1],
        );
        capture_stdout(Some(&capture), Stream::Stdout, b"bc");
        let output = capture.lock().unwrap();
        assert_eq!(output.len(), CAPTURE_LIMIT);
        assert_eq!(output[0], b'a');
        assert_eq!(output[CAPTURE_LIMIT - 1], b'b');
    }
}
