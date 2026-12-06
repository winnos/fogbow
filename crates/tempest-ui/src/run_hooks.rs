//! Optional Run console notes, stdout capture, and completion callbacks.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use gpui::{AnyWindowHandle, Context, Task};
use tempest_run::{RunConfiguration, Target};

use crate::{
    foundation::Foundation,
    run::RunPanel,
    state::{
        run_configs::Configs,
        runs::{Identity, Run, RunId, State as RunState},
        terminal::{Emulator, Stream},
    },
};

const CAPTURE_LIMIT: usize = 16 * 1024 * 1024;

pub(crate) fn temporary_identity(entry: &RunConfiguration) -> Identity {
    match entry.target {
        Target::Command { .. } | Target::JavaScriptDebug(_) => Identity::Saved(entry.name.clone()),
        Target::Script { .. } => Identity::from(&entry.target),
        Target::Python(_) => Identity::Saved(entry.name.clone()),
    }
}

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
    pub(crate) compiles: HashMap<RunId, PathBuf>,
    pub(crate) compile_request: Option<Task<()>>,
    pub(crate) compile_window: Option<AnyWindowHandle>,
    pub(crate) starting_compile: Option<PathBuf>,
    pub(crate) started_compile: Option<PathBuf>,
    pub(crate) active_compile: Option<RunId>,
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
        self.compiles.remove(&id);
        if self.active_compile == Some(id) {
            self.active_compile = None;
        }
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

pub(crate) fn sync_file_note(panel: &mut RunPanel, configs: &Configs, id: RunId) {
    if panel.model.get(id).is_some_and(|run| run.console_only) {
        return;
    }
    if let Some(config) = panel.hooks.starting_compile.take() {
        panel.hooks.compiles.insert(id, config);
    }
    if let Some(config) = panel.hooks.compiles.get(&id) {
        // An asynchronous parse from an earlier attempt must not publish after a rerun.
        panel.hooks.captures.insert(id, Capture::default());
        panel.hooks.started_compile = Some(config.clone());
        panel.hooks.active_compile = Some(id);
    }
    if let Some(run) = panel.model.get(id)
        && let (Identity::Saved(name), Target::Command { cwd, .. }) = (&run.identity, &run.target)
        && let Some(note) = panel.typescript.note(name, cwd)
    {
        if configs.saved.iter().any(|entry| entry.name == *name) {
            panel.hooks.notes.remove(&id);
        } else {
            panel.hooks.notes.insert(id, note.clone());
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
    pub(crate) fn run_finished(&mut self, id: RunId, state: &RunState, cx: &mut Context<Self>) {
        self.finish_compile(id, state, cx);
        self.finish_install(id, state, cx);
        #[cfg(test)]
        self.runs.hooks.finished.push((id, state.clone()));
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
