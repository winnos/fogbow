use std::{
    fmt,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use rusqlite::InterruptHandle;
use tokio::sync::watch;

use crate::{Error, SafeMode, console::TransactionState};

/// Cancels one run, including any open result from that run.
#[derive(Clone)]
pub struct Canceller {
    pub(crate) signal: RunSignal,
    control: Arc<CancelControl>,
}

impl fmt::Debug for Canceller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Canceller").finish_non_exhaustive()
    }
}

impl Canceller {
    pub fn cancel(&self) {
        self.signal.0.cancelled.send_replace(true);
        // Keep the generation check and driver interrupt together so a new run cannot
        // start between them.
        let active = self
            .control
            .active
            .lock()
            .expect("cancellation lock poisoned");
        if active
            .as_ref()
            .is_some_and(|run| run.0.generation == self.signal.0.generation)
        {
            self.control.interrupt.interrupt();
        }
    }
}

#[derive(Clone)]
pub(crate) struct RunSignal(Arc<RunState>);

struct RunState {
    generation: u64,
    cancelled: watch::Sender<bool>,
    page_stop: OnceLock<TransactionState>,
}

impl RunSignal {
    fn cancelled(&self) -> bool {
        *self.0.cancelled.borrow()
    }

    pub(crate) fn page_stop(&self) -> Option<TransactionState> {
        self.0.page_stop.get().copied()
    }

    pub(crate) fn record_page_stop(&self, state: TransactionState) {
        let _ = self.0.page_stop.set(state);
    }
}

#[derive(Clone, Copy)]
pub(crate) enum StopReason {
    Cancelled,
    SafeMode,
    Closed,
}

impl StopReason {
    pub(crate) fn close_error(self) -> Error {
        match self {
            Self::SafeMode => Error::SafeMode,
            _ => Error::SessionClosed,
        }
    }
}

pub(crate) struct CancelControl {
    active: Mutex<Option<RunSignal>>,
    next_generation: AtomicU64,
    closed: OnceLock<StopReason>,
    interrupt: InterruptHandle,
    safe_mode: SafeMode,
}

impl CancelControl {
    pub(crate) fn new(interrupt: InterruptHandle, safe_mode: SafeMode) -> Self {
        Self {
            active: Mutex::new(None),
            next_generation: AtomicU64::new(0),
            closed: OnceLock::new(),
            interrupt,
            safe_mode,
        }
    }

    pub(crate) fn new_run(self: &Arc<Self>) -> Canceller {
        Canceller {
            control: Arc::clone(self),
            signal: RunSignal(Arc::new(RunState {
                generation: self.next_generation.fetch_add(1, Ordering::Relaxed),
                cancelled: watch::channel(false).0,
                page_stop: OnceLock::new(),
            })),
        }
    }

    pub(crate) fn activate(&self, signal: &RunSignal) {
        *self.active.lock().expect("cancellation lock poisoned") = Some(signal.clone());
    }

    pub(crate) fn closing(&self) -> Option<StopReason> {
        self.closed
            .get()
            .copied()
            .or_else(|| self.safe_mode.is_enabled().then_some(StopReason::SafeMode))
    }

    pub(crate) fn stop(&self, signal: &RunSignal) -> Option<StopReason> {
        self.closing()
            .or_else(|| signal.cancelled().then_some(StopReason::Cancelled))
    }

    pub(crate) fn progress_should_stop(&self) -> bool {
        self.closing().is_some()
            || self
                .active
                .lock()
                .expect("cancellation lock poisoned")
                .as_ref()
                .is_some_and(RunSignal::cancelled)
    }

    pub(crate) fn shutdown(&self) {
        self.closed.get_or_init(|| {
            if self.safe_mode.is_enabled() {
                StopReason::SafeMode
            } else {
                StopReason::Closed
            }
        });
        self.interrupt.interrupt();
    }
}
