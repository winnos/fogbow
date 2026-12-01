//! Order per-document style changes against requests on the shared server connection.
use super::lsp::{Command, LANGUAGE_REQUEST_TIMEOUT, Query};
use futures::{
    FutureExt,
    future::{BoxFuture, Either, select},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future::{Future, pending, ready},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    time::Duration,
};
use tempest_lsp::{
    configuration::{self, Style},
    inlay_hints::Preferences,
    lifecycle::Connection,
    rpc::{Error, TraceRecord, TraceSink},
    sync::key_to_uri,
};
use tempest_project::DocumentKey;
use tokio::{sync::oneshot, time::Instant};

#[derive(Default)]
pub(super) struct StyleSync {
    inlay: Preferences,
    styles: HashMap<DocumentKey, Arc<Style>>,
    pushed: Option<Arc<Style>>,
    ensured: HashSet<DocumentKey>,
    traced_failure: Arc<AtomicBool>,
    outstanding: Option<PendingWrite>,
    deferred: VecDeque<Command>,
}

struct PendingWrite {
    key: Option<DocumentKey>,
    written: oneshot::Receiver<StyleEvent>,
}

pub(super) struct StyleRequest {
    primer: Option<Primer>,
    written: Option<oneshot::Sender<StyleEvent>>,
    ensured: bool,
}

enum StyleEvent {
    Written { ensured: bool },
    Abandoned { ensured: bool },
}

struct Primer {
    response: BoxFuture<'static, Result<(), Error>>,
    traced_failure: Arc<AtomicBool>,
}

impl StyleSync {
    pub fn set(&mut self, key: DocumentKey, style: Arc<Style>) {
        self.styles.insert(key, style);
    }

    pub fn opened(&mut self, key: &DocumentKey) {
        self.ensured.remove(key);
        if let Some(write) = &mut self.outstanding
            && write.key.as_ref() == Some(key)
        {
            write.key = None;
        }
    }

    pub fn closed(&mut self, key: &DocumentKey) {
        self.opened(key);
        self.styles.remove(key);
    }

    pub fn disconnected(&mut self) {
        self.pushed = None;
        self.outstanding = None;
        self.new_push();
    }

    pub async fn configure(
        &mut self,
        connection: Option<&Connection>,
        inlay: Preferences,
    ) -> Result<(), Error> {
        self.inlay = inlay;
        if let Some(connection) = connection {
            configuration::push(connection, &self.inlay, self.pushed.as_deref()).await?;
            self.new_push();
        }
        Ok(())
    }

    pub async fn before(
        &mut self,
        connection: &Connection,
        key: Option<&DocumentKey>,
        query: &Query,
    ) -> Result<Option<StyleRequest>, Error> {
        let Some((key, style)) = key
            .filter(|_| style_sensitive(query))
            .and_then(|key| self.styles.get(key).cloned().map(|style| (key, style)))
        else {
            return Ok(None);
        };
        if self.pushed.as_ref() != Some(&style) {
            configuration::push(connection, &self.inlay, Some(&style)).await?;
            self.pushed = Some(style.clone());
            self.new_push();
        }
        let primer = if connection.capabilities.range_formatting
            && !matches!(query, Query::Formatting { .. })
            && !self.ensured.contains(key)
        {
            let connection = connection.clone();
            let uri = key_to_uri(key)?;
            let mut response =
                async move { configuration::ensure(&connection, uri, &style).await }.boxed();
            // Enqueue on the session task before it can accept another command.
            if let Poll::Ready(result) = futures::poll!(&mut response) {
                response = ready(result).boxed();
            }
            Some(Primer {
                response,
                traced_failure: self.traced_failure.clone(),
            })
        } else {
            None
        };
        let (written, receiver) = oneshot::channel();
        self.outstanding = Some(PendingWrite {
            key: Some(key.clone()),
            written: receiver,
        });
        Ok(Some(StyleRequest {
            primer,
            written: Some(written),
            ensured: false,
        }))
    }

    pub fn defer_if_busy(&mut self, command: Command) -> Option<Command> {
        let changes_style = match &command {
            Command::Configure(_) | Command::Style { .. } => true,
            Command::Request { query, .. } => style_sensitive(query),
            _ => false,
        };
        if self.outstanding.is_some() && changes_style {
            self.deferred.push_back(command);
            None
        } else {
            Some(command)
        }
    }

    pub fn next_deferred(&mut self) -> Option<Command> {
        if self.outstanding.is_some() {
            return None;
        }
        self.deferred.pop_front()
    }

    pub async fn written(&mut self) {
        let Some(write) = &mut self.outstanding else {
            return pending().await;
        };
        // Dropping the sender also releases a canceled request's reservation.
        let event = (&mut write.written).await;
        if matches!(
            event,
            Ok(StyleEvent::Written { ensured: true } | StyleEvent::Abandoned { ensured: true })
        ) && let Some(key) = write.key.take()
        {
            self.ensured.insert(key);
        }
        self.outstanding = None;
    }

    fn new_push(&mut self) {
        self.ensured.clear();
        self.traced_failure = Arc::default();
    }
}

impl StyleRequest {
    pub async fn prepare(
        &mut self,
        deadline: Instant,
        trace: Option<&TraceSink>,
        cancelled: impl Future<Output = ()>,
    ) -> Result<Duration, Error> {
        match select(
            std::pin::pin!(cancelled),
            std::pin::pin!(self.ensure(deadline, trace)),
        )
        .await
        {
            Either::Left(_) => return Err(Error::Closed),
            Either::Right((result, _)) => result?,
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::Protocol(LANGUAGE_REQUEST_TIMEOUT.into()));
        }
        Ok(remaining)
    }

    async fn ensure(&mut self, deadline: Instant, trace: Option<&TraceSink>) -> Result<(), Error> {
        if let Some(primer) = self.primer.take() {
            let result = tokio::time::timeout_at(deadline, primer.response).await;
            match result {
                Ok(Ok(())) => self.ensured = true,
                Ok(Err(error)) => trace_failure(trace, &primer.traced_failure, &error),
                Err(_) => {
                    let error = Error::Protocol(LANGUAGE_REQUEST_TIMEOUT.into());
                    trace_failure(trace, &primer.traced_failure, &error);
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn signal(&mut self, event: StyleEvent) {
        if let Some(written) = self.written.take() {
            let _ = written.send(event);
        }
    }

    pub async fn write<T>(mut self, request: impl Future<Output = T>) -> T {
        let mut request = std::pin::pin!(request);
        let first_poll = futures::poll!(&mut request);
        // The router queues the query's frame on that first poll.
        self.signal(StyleEvent::Written {
            ensured: self.ensured,
        });
        match first_poll {
            Poll::Ready(result) => result,
            Poll::Pending => request.await,
        }
    }
}

impl Drop for StyleRequest {
    fn drop(&mut self) {
        self.signal(StyleEvent::Abandoned {
            ensured: self.ensured,
        });
    }
}

fn trace_failure(trace: Option<&TraceSink>, traced: &AtomicBool, error: &Error) {
    if let Some(trace) = trace
        && !traced.swap(true, Ordering::Relaxed)
    {
        trace(TraceRecord::Client(format!("style ensure failed: {error}")));
    }
}

fn style_sensitive(query: &Query) -> bool {
    matches!(
        query,
        Query::Completion { .. }
            | Query::Resolve { .. }
            | Query::CodeActions { .. }
            | Query::Deliver { .. }
            | Query::ApplyAction { .. }
            | Query::Followup { .. }
            | Query::Formatting { .. }
            | Query::CodeFixes { .. }
    )
}
