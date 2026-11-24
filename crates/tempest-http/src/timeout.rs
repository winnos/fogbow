use std::{
    cell::RefCell,
    error::Error,
    fmt,
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use hyper::Uri;
use tokio::sync::oneshot;
use tower_service::Service;

use crate::HttpError;

type ConnectError = Box<dyn Error + Send + Sync>;

tokio::task_local! {
    static CONNECT: RefCell<(Duration, Option<oneshot::Sender<()>>)>;
}

#[derive(Clone)]
pub(crate) struct PhaseConnector<C>(pub(crate) C);

impl<C> Service<Uri> for PhaseConnector<C>
where
    C: Service<Uri, Error = ConnectError>,
    C::Future: Send + 'static,
{
    type Response = C::Response;
    type Error = ConnectError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        let (timeout, established) = CONNECT.with(|state| {
            let mut state = state.borrow_mut();
            (state.0, state.1.take())
        });
        let connecting = self.0.call(uri);
        Box::pin(async move {
            let connection = connect_before(timeout, connecting).await?;
            if let Some(established) = established {
                let _ = established.send(());
            }
            Ok(connection)
        })
    }
}

#[derive(Debug)]
struct ConnectTimedOut;

impl fmt::Display for ConnectTimedOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("connection timed out")
    }
}
impl Error for ConnectTimedOut {}

async fn connect_before<T>(
    duration: Duration,
    future: impl Future<Output = Result<T, ConnectError>>,
) -> Result<T, ConnectError> {
    tokio::time::timeout(duration, future)
        .await
        .map_err(|_| Box::new(ConnectTimedOut) as ConnectError)?
}

pub(crate) fn is_connect_timeout(error: &(dyn Error + 'static)) -> bool {
    error.is::<ConnectTimedOut>()
}

pub(crate) async fn response_head<T, E>(
    connect: Duration,
    idle: Duration,
    future: impl Future<Output = Result<T, E>>,
    map_error: impl FnOnce(E) -> HttpError,
) -> Result<T, HttpError> {
    let (signal, mut established) = oneshot::channel();
    CONNECT
        .scope(RefCell::new((connect, Some(signal))), async {
            tokio::pin!(future);
            let response = poll_fn(|cx| {
                if let Poll::Ready(response) = future.as_mut().poll(cx) {
                    return Poll::Ready(Some(response));
                }
                Pin::new(&mut established).poll(cx).map(|_| None)
            })
            .await;
            match response {
                Some(response) => response.map_err(map_error),
                None => idle_before(idle, future).await?.map_err(map_error),
            }
        })
        .await
}

pub(crate) async fn idle_before<T>(
    duration: Duration,
    future: impl Future<Output = T>,
) -> Result<T, HttpError> {
    tokio::time::timeout(duration, future)
        .await
        .map_err(|_| HttpError::IdleTimedOut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_timeout_is_typed() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let error = connect_before(
                    Duration::from_millis(10),
                    std::future::pending::<Result<(), ConnectError>>(),
                )
                .await
                .unwrap_err();
                assert_eq!(
                    crate::client::transport_error(error.as_ref()),
                    HttpError::ConnectTimedOut
                );
            });
    }
}
