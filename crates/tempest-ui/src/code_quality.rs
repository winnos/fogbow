use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use futures::{channel::oneshot, future::BoxFuture};

use crate::project_errors::ProjectCheck;

#[derive(Default)]
pub(crate) struct CodeQuality {
    pub(crate) project: ProjectCheck,
    processes: Vec<Process>,
    shutting_down: bool,
}

struct Process {
    cancel: Arc<AtomicBool>,
    exited: oneshot::Receiver<()>,
}

impl CodeQuality {
    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down
    }

    /// The worker keeps the sender until its process has exited and been reaped.
    pub(crate) fn register(&mut self) -> (Arc<AtomicBool>, oneshot::Sender<()>) {
        self.processes
            .retain_mut(|process| matches!(process.exited.try_recv(), Ok(None)));
        let (finished, exited) = oneshot::channel();
        let cancel = Arc::new(AtomicBool::new(self.shutting_down));
        self.processes.push(Process {
            cancel: cancel.clone(),
            exited,
        });
        (cancel, finished)
    }

    pub(crate) fn shutdown(&mut self) -> Vec<BoxFuture<'static, ()>> {
        self.shutting_down = true;
        self.project.stop();
        self.processes
            .drain(..)
            .filter_map(|mut process| {
                if !matches!(process.exited.try_recv(), Ok(None)) {
                    return None;
                }
                process.cancel.store(true, Ordering::Relaxed);
                let exit: BoxFuture<'static, ()> = Box::pin(async move {
                    let _ = process.exited.await;
                });
                Some(exit)
            })
            .collect()
    }
}
