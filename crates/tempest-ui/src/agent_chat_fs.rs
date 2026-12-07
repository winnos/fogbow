//! Serve ACP filesystem requests against the editor and the canonical project root.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::future::BoxFuture;
use gpui::Context;
use tempest_agent::{
    acp::{FsHost, Refusal},
    confine,
};
use tempest_project::{OpenError, atomic::WriteOutcome, open_file_with_limit};
use tempest_text::Buffer;
use tokio::sync::{mpsc, oneshot};

use crate::{
    foundation::Foundation,
    state::{file_policy::FILE_THRESHOLDS, refactor::write_agent_file},
};

type Reply<T> = oneshot::Sender<Result<T, Refusal>>;

enum Request {
    Read(PathBuf, Reply<Option<Buffer>>),
    CheckWrite(PathBuf, Reply<()>),
    Write {
        path: PathBuf,
        content: String,
        before: Option<String>,
        reply: Reply<WriteOutcome>,
    },
}

pub(crate) struct EditorFs {
    root: PathBuf,
    requests: mpsc::UnboundedSender<Request>,
}

fn unavailable() -> Refusal {
    Refusal::new("The trusted project is no longer open.")
}

impl EditorFs {
    pub(crate) fn bind(root: PathBuf, cx: &mut Context<Foundation>) -> Arc<Self> {
        let (requests, mut incoming) = mpsc::unbounded_channel();
        let scope = root.clone();
        cx.spawn(async move |view, cx| {
            while let Some(request) = incoming.recv().await {
                match request {
                    Request::Read(path, reply) => {
                        let result = view.update(cx, |view, _| {
                            view.check_agent_fs_scope(&scope)?;
                            Ok(view
                                .documents
                                .tabs
                                .iter()
                                .filter(|doc| doc.view.is_none() && doc.matches_file_path(&path))
                                .find_map(|doc| doc.buffer.as_ref().map(Buffer::snapshot)))
                        });
                        let _ = reply.send(result.unwrap_or_else(|_| Err(unavailable())));
                    }
                    Request::CheckWrite(path, reply) => {
                        let result =
                            view.update(cx, |view, _| view.check_agent_write(&scope, &path));
                        let _ = reply.send(result.unwrap_or_else(|_| Err(unavailable())));
                    }
                    Request::Write {
                        path,
                        content,
                        before,
                        reply,
                    } => {
                        let result = view
                            .update(cx, |view, _| view.check_agent_write(&scope, &path))
                            .unwrap_or_else(|_| Err(unavailable()));
                        if let Err(reason) = result {
                            let _ = reply.send(Err(reason));
                            continue;
                        }
                        let root = scope.clone();
                        let target = path.clone();
                        let result = cx
                            .background_executor()
                            .spawn(async move {
                                write_agent_file(&root, &target, before.as_deref(), &content)
                                    .map_err(|error| Refusal::new(error.to_string()))
                            })
                            .await;
                        if result.is_ok() {
                            let _ = view.update(cx, |view, cx| {
                                if view.check_agent_fs_scope(&scope).is_ok() {
                                    view.refresh_agent_edit_outputs(vec![path], cx);
                                }
                            });
                        }
                        let _ = reply.send(result);
                    }
                }
            }
        })
        .detach();
        Arc::new(Self { root, requests })
    }

    async fn request<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, Refusal> {
        let (reply, receive) = oneshot::channel();
        self.requests.send(make(reply)).map_err(|_| unavailable())?;
        receive.await.map_err(|_| unavailable())?
    }
}

impl FsHost for EditorFs {
    fn read_text<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Result<Option<String>, Refusal>> {
        Box::pin(async move {
            if confine(&self.root, path)? != path {
                return Err(Refusal::new("The file path changed."));
            }
            if let Some(buffer) = self
                .request(|reply| Request::Read(path.into(), reply))
                .await?
            {
                return Ok(Some(buffer.serialize()));
            }
            if confine(&self.root, path)? != path {
                return Err(Refusal::new("The file path changed."));
            }
            match path.metadata() {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => return Err(Refusal::new("The path is not a regular file.")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(Refusal::new(error.to_string())),
            }
            match open_file_with_limit(path, FILE_THRESHOLDS.max_file_bytes) {
                Ok(opened)
                    if opened.disk.key().path() == path
                        && opened.disk.read_only_reason().is_none() =>
                {
                    Ok(Some(opened.buffer.serialize()))
                }
                Ok(_) => Err(Refusal::new(
                    "The file path changed or the file is not UTF-8.",
                )),
                Err(OpenError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(Refusal::new(error.to_string())),
            }
        })
    }

    fn check_write<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Result<(), Refusal>> {
        Box::pin(self.request(move |reply| Request::CheckWrite(path.into(), reply)))
    }

    fn write_text<'a>(
        &'a self,
        path: &'a Path,
        content: &'a str,
        before: Option<&'a str>,
    ) -> BoxFuture<'a, Result<WriteOutcome, Refusal>> {
        Box::pin(self.request(move |reply| Request::Write {
            path: path.into(),
            content: content.into(),
            before: before.map(str::to_owned),
            reply,
        }))
    }
}

impl Foundation {
    fn check_agent_fs_scope(&self, root: &Path) -> Result<(), Refusal> {
        if self.canonical_file_operation_root.as_deref() == Some(root)
            && self.server_trust() == Some(true)
            && !self.quit_started
            && !self.project_switch_waiting
        {
            Ok(())
        } else {
            Err(unavailable())
        }
    }

    fn check_agent_write(&self, root: &Path, path: &Path) -> Result<(), Refusal> {
        self.check_agent_fs_scope(root)?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| Refusal::new("The file is outside this project."))?;
        if self.agent_chat_edit_dirty(relative) {
            return Err(Refusal::new("The file has unsaved changes in the editor."));
        }
        Ok(())
    }
}
