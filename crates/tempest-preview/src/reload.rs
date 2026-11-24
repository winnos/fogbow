use bytes::Bytes;
use futures_util::{StreamExt, stream};
use http_body_util::StreamBody;
use hyper::body::{Body, Frame};
use std::{fs::File, io, io::Read, path::PathBuf};
use tokio::sync::broadcast;

pub(crate) const SCRIPT: &str = include_str!("reload.js");
pub(crate) const SCRIPT_PATH: &str = "/__tempest/reload.js";
pub(crate) const EVENTS_PATH: &str = "/__tempest/reload";
pub(crate) const HTML_LIMIT: u64 = 16 * 1024 * 1024;
pub(crate) const SCRIPT_TAG: &[u8] = b"<script src=\"/__tempest/reload.js\"></script>";

#[derive(Clone)]
pub(crate) struct Reload(broadcast::Sender<Bytes>);

impl Reload {
    pub(crate) fn new() -> Self {
        Self(broadcast::channel(64).0)
    }

    pub(crate) fn notify(&self, paths: &[PathBuf]) {
        let paths: Vec<_> = paths
            .iter()
            .map(|path| {
                let path = path.to_string_lossy();
                if cfg!(windows) {
                    path.replace('\\', "/").into()
                } else {
                    path
                }
            })
            .collect();
        let json =
            serde_json::to_string(&paths).expect("paths serialize as a JSON array of strings");
        let _ = self.0.send(Bytes::from(format!("data: {json}\n\n")));
    }

    pub(crate) fn stream(&self) -> impl Body<Data = Bytes, Error = io::Error> + Send + 'static {
        let comment = stream::once(async { Ok(Frame::data(Bytes::from_static(b": ready\n\n"))) });
        let events = stream::unfold(self.0.subscribe(), |mut receiver| async {
            let bytes = match receiver.recv().await {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Lagged(_)) => Bytes::from_static(b"data: []\n\n"),
                Err(broadcast::error::RecvError::Closed) => return None,
            };
            Some((Ok(Frame::data(bytes)), receiver))
        });
        StreamBody::new(comment.chain(events))
    }
}

pub(crate) fn inject(file: File, length: usize) -> io::Result<Bytes> {
    let mut bytes = Vec::with_capacity(length + SCRIPT_TAG.len());
    file.take(length as u64).read_to_end(&mut bytes)?;
    if bytes.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let insertion = bytes
        .windows(b"</body>".len())
        .rposition(|tag| tag.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(length);
    bytes.splice(insertion..insertion, SCRIPT_TAG.iter().copied());
    Ok(Bytes::from(bytes))
}
