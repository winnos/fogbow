use std::{ffi::OsStr, path::Path};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use tempest_format::{StylelintWorker, StylelintWorkerError};

pub(crate) type Exit = Shared<BoxFuture<'static, ()>>;

pub(super) struct Session {
    pub(super) worker: StylelintWorker,
    pub(super) exit: Exit,
}

impl Session {
    pub(super) fn start(
        root: &Path,
        path: &OsStr,
        #[cfg(test)] command: Option<tempest_process::Spec>,
    ) -> Result<Self, StylelintWorkerError> {
        let (finished, exit) = oneshot::channel();
        let exited = move || {
            let _ = finished.send(());
        };
        let worker = {
            #[cfg(test)]
            if let Some(command) = command {
                StylelintWorker::spawn_with_command(root, true, command, exited)?
            } else {
                StylelintWorker::spawn(root, true, Some(path), exited)?
            }
            #[cfg(not(test))]
            StylelintWorker::spawn(root, true, Some(path), exited)?
        };
        Ok(Self {
            worker,
            exit: exit.map(|_| ()).boxed().shared(),
        })
    }
}
