use crate::{
    lifecycle::ServerId,
    rpc::{ResponseError, Router},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Token {
    Number(i64),
    String(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub server: ServerId,
    pub token: Token,
    pub title: String,
    pub message: Option<String>,
    pub percentage: Option<u32>,
    pub done: bool,
}
pub(crate) struct Tracker {
    server: ServerId,
    tokens: Arc<Mutex<HashMap<Token, Progress>>>,
}
#[derive(Deserialize)]
struct Create {
    token: Token,
}
#[derive(Deserialize)]
struct Params {
    token: Token,
    value: WorkDone,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum WorkDone {
    Begin {
        title: String,
        message: Option<String>,
        percentage: Option<u32>,
    },
    Report {
        message: Option<String>,
        percentage: Option<u32>,
    },
    End {
        message: Option<String>,
    },
}
impl Tracker {
    pub(crate) fn new(server: ServerId) -> Self {
        Self {
            server,
            tokens: Arc::new(Mutex::new(HashMap::new())),
        }
    }
    pub(crate) fn register(&self, router: &Router) {
        let tokens = self.tokens.clone();
        let server = self.server;
        router.register_request_handler("window/workDoneProgress/create", move |params| {
            let Create { token } =
                serde_json::from_value(params).map_err(|error| ResponseError {
                    code: -32602,
                    message: format!("Invalid progress token: {error}"),
                    data: None,
                })?;
            tokens
                .lock()
                .unwrap()
                .entry(token.clone())
                .or_insert(Progress {
                    server,
                    token,
                    title: String::new(),
                    message: None,
                    percentage: None,
                    done: false,
                });
            Ok(Value::Null)
        });
    }
    pub(crate) fn update(&self, params: Value) -> Option<Progress> {
        let Params { token, value } = serde_json::from_value(params).ok()?;
        let mut tokens = self.tokens.lock().unwrap();
        if let WorkDone::End { message } = value {
            let mut progress = tokens.remove(&token)?;
            if message.is_some() {
                progress.message = message;
            }
            progress.done = true;
            return Some(progress);
        }
        let progress = tokens.get_mut(&token)?;
        match value {
            WorkDone::Begin {
                title,
                message,
                percentage,
            } => {
                progress.title = title;
                progress.message = message;
                progress.percentage = percentage;
            }
            WorkDone::Report {
                message,
                percentage,
            } => {
                if message.is_some() {
                    progress.message = message;
                }
                if percentage.is_some() {
                    progress.percentage = percentage;
                }
            }
            WorkDone::End { .. } => unreachable!(),
        }
        Some(progress.clone())
    }
    pub(crate) fn stop(&self) -> Vec<Progress> {
        self.tokens
            .lock()
            .unwrap()
            .drain()
            .map(|(_, mut progress)| {
                progress.done = true;
                progress
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rpc, test_support::FakeServer};
    use serde_json::json;
    use std::{future::Future, time::Duration};
    fn run(future: impl Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(3), future)
                    .await
                    .expect("progress test timed out");
            });
    }
    async fn create(peer: &mut FakeServer, token: Value) {
        peer.send(json!({"jsonrpc":"2.0","id":"p-create","method":"window/workDoneProgress/create","params":{"token":token}})).await.unwrap();
        assert_eq!(
            peer.receive().await.unwrap().unwrap(),
            json!({"jsonrpc":"2.0","id":"p-create","result":null})
        );
    }
    #[test]
    fn progress_create_is_acknowledged() {
        run(async {
            let (client, mut peer) = FakeServer::pair();
            let (r, w) = tokio::io::split(client);
            let (router, _) = Router::start(r, w, None);
            let tracker = Tracker::new(ServerId(8));
            tracker.register(&router);
            create(&mut peer, json!(7)).await;
            assert!(
                tracker
                    .update(json!({"token":7,"value":{"kind":"begin","title":"Loading"}}))
                    .is_some()
            );
        });
    }
    #[test]
    fn progress_begin_report_end_become_events() {
        run(async {
            let (client, mut peer) = FakeServer::pair();
            let (r, w) = tokio::io::split(client);
            let (router, mut events) = Router::start(r, w, None);
            let tracker = Tracker::new(ServerId(8));
            tracker.register(&router);
            create(&mut peer, json!("load")).await;
            let mut expected = Progress {
                server: ServerId(8),
                token: Token::String("load".into()),
                title: "Loading project".into(),
                message: Some("Reading".into()),
                percentage: Some(10),
                done: false,
            };
            for value in [
                json!({"kind":"begin","title":"Loading project","message":"Reading","percentage":10}),
                json!({"kind":"report","message":"Indexing","percentage":60}),
                json!({"kind":"report"}),
                json!({"kind":"end","message":"Ready"}),
            ] {
                peer.send(json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":"load","value":value}})).await.unwrap();
                let rpc::Event::Notification { method, params } = events.recv().await.unwrap()
                else {
                    panic!("expected progress notification")
                };
                assert_eq!(method, "$/progress");
                if value["kind"] == "report" {
                    expected.message = Some("Indexing".into());
                    expected.percentage = Some(60);
                }
                if value["kind"] == "end" {
                    expected.done = true;
                    expected.message = Some("Ready".into());
                }
                assert_eq!(tracker.update(params), Some(expected.clone()));
            }
            assert!(
                tracker
                    .update(json!({"token":"load","value":{"kind":"report","percentage":90}}))
                    .is_none()
            );
            assert!(tracker.stop().is_empty());
        });
    }
    #[test]
    fn progress_for_an_unknown_token_is_ignored() {
        let tracker = Tracker::new(ServerId(8));
        for kind in ["begin", "report", "end"] {
            assert!(
                tracker
                    .update(
                        json!({"token":"unknown","value":{"kind":kind,"title":"Never created"}})
                    )
                    .is_none()
            );
        }
        assert!(tracker.stop().is_empty());
    }
}
