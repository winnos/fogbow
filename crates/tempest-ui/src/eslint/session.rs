use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
    time::Duration,
};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use tempest_format::EslintWorker;

pub(super) type Exit = Shared<BoxFuture<'static, ()>>;
pub(super) type Ready = Shared<BoxFuture<'static, Result<Arc<Worker>, String>>>;

pub(super) struct Worker {
    pub(super) client: EslintWorker,
    requests: Mutex<Option<Vec<JoinHandle<()>>>>,
}

impl Worker {
    pub(super) async fn request<T: Send + 'static>(
        self: Arc<Self>,
        operation: impl FnOnce(&EslintWorker) -> T + Send + 'static,
    ) -> Result<T, String> {
        let (send, receive) = oneshot::channel();
        {
            let mut requests = self.requests.lock().unwrap();
            let requests = requests.as_mut().ok_or("ESLint worker shut down")?;
            requests.retain(|request| !request.is_finished());
            let worker = Arc::clone(&self);
            let request = std::thread::Builder::new()
                .name("tempest-eslint-request".into())
                .spawn(move || {
                    let _ = send.send(operation(&worker.client));
                })
                .map_err(|error| error.to_string())?;
            requests.push(request);
        }
        receive.await.map_err(|_| "ESLint request stopped".into())
    }

    fn shutdown(&self) {
        let requests = self.requests.lock().unwrap().take().unwrap_or_default();
        self.client.shutdown();
        for request in requests {
            let _ = request.join();
        }
    }
}

pub(super) struct Session {
    pub(super) ready: Ready,
    pub(super) exit: Exit,
    _stop: mpsc::Sender<()>,
}

impl Session {
    pub(super) fn start(
        root: PathBuf,
        path: OsString,
        #[cfg(test)] command: Option<tempest_process::Spec>,
    ) -> std::io::Result<(Self, oneshot::Receiver<String>)> {
        let (stop, stopping) = mpsc::channel();
        let (started, ready) = oneshot::channel();
        let (failed, dead) = oneshot::channel();
        let (finished, exit) = oneshot::channel();
        std::thread::Builder::new()
            .name("tempest-eslint-session".into())
            .spawn(move || {
                let result = {
                    #[cfg(test)]
                    if let Some(command) = command {
                        EslintWorker::spawn_with_command(&root, true, command)
                    } else {
                        EslintWorker::spawn(&root, true, Some(&path))
                    }
                    #[cfg(not(test))]
                    EslintWorker::spawn(&root, true, Some(&path))
                };
                match result {
                    Ok(client) => {
                        let worker = Arc::new(Worker {
                            client,
                            requests: Mutex::new(Some(Vec::new())),
                        });
                        let _ = started.send(Ok(worker.clone()));
                        while stopping.recv_timeout(Duration::from_millis(250))
                            == Err(mpsc::RecvTimeoutError::Timeout)
                        {
                            if let Some(reason) = worker.client.stopped_reason() {
                                let _ = failed.send(reason);
                                break;
                            }
                        }
                        worker.shutdown();
                    }
                    Err(error) => {
                        let reason = error.to_string();
                        let _ = started.send(Err(reason.clone()));
                        let _ = failed.send(reason);
                    }
                }
                let _ = finished.send(());
            })?;
        let ready = ready
            .map(|result| result.unwrap_or_else(|_| Err("worker disconnected".into())))
            .boxed()
            .shared();
        let exit = exit.map(|_| ()).boxed().shared();
        Ok((
            Self {
                ready,
                exit,
                _stop: stop,
            },
            dead,
        ))
    }
}
