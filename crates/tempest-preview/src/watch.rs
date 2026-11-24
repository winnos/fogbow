use crate::{PreviewError, reload::Reload};
use std::{
    io,
    path::Path,
    sync::mpsc::{self, Receiver},
};
use tempest_project::{ProjectEvent, ProjectWatcher, WatchError};

#[derive(Debug)]
pub enum PreviewEvent {
    WatchFailed(WatchError),
}

pub(crate) fn start(
    root: &Path,
    reload: Reload,
) -> Result<(ProjectWatcher, Receiver<PreviewEvent>), PreviewError> {
    let (setup, ready) = mpsc::channel();
    let (events, receive) = mpsc::channel();
    let mut setup = Some(setup);
    let watcher = ProjectWatcher::new(root, move |result| {
        if let Some(setup) = setup.take() {
            // The watcher publishes an empty change batch after registration.
            let _ = setup.send(result.map(|_| ()));
            return;
        }
        match result {
            Ok(ProjectEvent::Changes(changes)) if !changes.is_empty() => {
                let paths: Vec<_> = changes.into_iter().map(|change| change.path).collect();
                reload.notify(&paths);
            }
            Ok(ProjectEvent::Changes(_)) => {}
            Ok(ProjectEvent::Rescan) => reload.notify(&[]),
            Err(error) => {
                let _ = events.send(PreviewEvent::WatchFailed(error));
            }
        }
    })
    .map_err(PreviewError::Watch)?;
    ready
        .recv()
        .map_err(|error| PreviewError::Io(io::Error::other(error)))?
        .map_err(PreviewError::Watch)?;
    Ok((watcher, receive))
}
