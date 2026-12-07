use super::*;
use crate::test_support::{FakeServer, Step};
use std::{future::Future, time::Duration};

fn run(future: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), future)
                .await
                .expect("router test timed out");
        });
}
fn connection(trace: Option<TraceSink>) -> (Router, mpsc::UnboundedReceiver<Event>, FakeServer) {
    let (client, server) = FakeServer::pair();
    let (reader, writer) = tokio::io::split(client);
    let (router, events) = Router::start(reader, writer, trace);
    (router, events, server)
}

#[test]
fn newline_rpc_skips_banners_and_oversized_lines_without_tracing() {
    use tokio::io::AsyncWriteExt;

    run(async {
        let (client, peer) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(client);
        let (peer_read, mut peer_write) = tokio::io::split(peer);
        let mut peer_read = LineReader::new(peer_read);
        let (router, _) = Router::start_lines(reader, writer);
        let (held, mut requests) = mpsc::unbounded_channel();
        router.register_deferred_request_handler("peer/hold", Ok(Value::Null), move |_, reply| {
            held.send(reply).unwrap();
        });
        RECEIVED_TRACE_COPIES.with(|count| count.set(0));
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("ping", Value::Null).await })
        };
        let Some(Line::Body(outgoing)) = peer_read.read_line().await.unwrap() else {
            panic!("expected a line-framed request");
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&outgoing).unwrap(),
            json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        );
        peer_write.write_all(b"startup banner\n\n").await.unwrap();
        peer_write
            .write_all(br#"{"jsonrpc":"2.0","method":"peer/hold","id":"held"}"#)
            .await
            .unwrap();
        peer_write.write_all(b"\n").await.unwrap();
        requests
            .recv()
            .await
            .unwrap()
            .respond(Ok(json!("approved")));
        let Some(Line::Body(response)) = peer_read.read_line().await.unwrap() else {
            panic!("expected a line-framed reply");
        };
        assert_eq!(
            serde_json::from_slice::<Value>(&response).unwrap(),
            json!({"jsonrpc":"2.0","id":"held","result":"approved"})
        );
        peer_write.write_all(b"another banner\n{}\n").await.unwrap();
        peer_write
            .write_all(&vec![b'x'; 8 * 1024 * 1024 + 1])
            .await
            .unwrap();
        peer_write.write_all(b"\n").await.unwrap();
        write_line(
            &mut peer_write,
            br#"{"jsonrpc":"2.0","id":1,"result":"pong"}"#,
        )
        .await
        .unwrap();
        assert_eq!(request.await.unwrap().unwrap(), json!("pong"));
        assert_eq!(router.skipped_lines(), 4);
        assert_eq!(RECEIVED_TRACE_COPIES.with(|count| count.get()), 0);
    });
}

#[test]
fn dropping_a_line_rpc_request_writes_no_cancellation() {
    run(async {
        let (client, peer) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(client);
        let mut peer = LineReader::new(peer);
        let (router, _) = Router::start_lines(reader, writer);
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("pending", Value::Null).await })
        };
        assert!(matches!(
            peer.read_line().await.unwrap(),
            Some(Line::Body(_))
        ));
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(router.state.pending.lock().unwrap().requests.is_empty());
        router.notify("barrier", Value::Null).await.unwrap();
        assert!(matches!(peer.read_line().await.unwrap(),
            Some(Line::Body(body)) if body == br#"{"jsonrpc":"2.0","method":"barrier"}"#));
    });
}

#[test]
fn response_payload_moves_to_the_waiter_without_copying() {
    run(async {
        let (router, _, _peer) = connection(None);
        let (reply, incoming) = oneshot::channel();
        router
            .state
            .pending
            .lock()
            .unwrap()
            .requests
            .insert(1, reply);
        let message = json!({"jsonrpc":"2.0", "id":1, "result":{"text":"x".repeat(100_000)}});
        let allocation = message["result"]["text"].as_str().unwrap().as_ptr();
        router.state.dispatch(message).unwrap();
        let result = incoming.await.unwrap().unwrap();
        assert_eq!(
            result["text"].as_str().unwrap().as_ptr(),
            allocation,
            "an owned response payload must not allocate a second copy"
        );
    });
}

#[test]
fn disabled_tracing_does_not_copy_received_payloads() {
    run(async {
        for traced in [false, true] {
            let records = Arc::new(Mutex::new(Vec::new()));
            let sink = records.clone();
            let trace = traced
                .then(|| Arc::new(move |record| sink.lock().unwrap().push(record)) as TraceSink);
            let (router, _, mut peer) = connection(trace);
            RECEIVED_TRACE_COPIES.with(|count| count.set(0));
            let pending = tokio::spawn(async move { router.request("example", Value::Null).await });
            peer.receive().await.unwrap().unwrap();
            peer.send(json!({"jsonrpc":"2.0", "id":1, "result":{"value":"response"}}))
                .await
                .unwrap();
            assert_eq!(pending.await.unwrap().unwrap(), json!({"value":"response"}));
            assert_eq!(
                RECEIVED_TRACE_COPIES.with(|count| count.get()),
                usize::from(traced)
            );
            if traced {
                assert!(records.lock().unwrap().iter().any(|record| matches!(record,
                    TraceRecord::Message { direction: Direction::Received, message }
                    if message["result"]["value"] == "response")));
            }
        }
    });
}
#[test]
fn oversized_frames_close_with_an_explicit_protocol_error() {
    use tokio::io::AsyncWriteExt;
    run(async {
        let (client, mut peer) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(client);
        let (_router, mut events) = Router::start(reader, writer, None);
        peer.write_all(b"Content-Length: 268435457\r\n\r\n")
            .await
            .unwrap();
        assert!(
            matches!(events.recv().await, Some(Event::Closed(Error::Protocol(message))) if message.contains("limit"))
        );
    });
}

#[test]
fn responses_correlate_by_id_out_of_order() {
    run(async {
        let (router, _, mut server) = connection(None);
        let first = {
            let router = router.clone();
            tokio::spawn(async move { router.request("first", json!({"n":1})).await })
        };
        assert_eq!(
            server.receive().await.unwrap().unwrap(),
            json!({"jsonrpc":"2.0", "id":1, "method":"first", "params":{"n":1}})
        );
        let second = {
            let router = router.clone();
            tokio::spawn(async move { router.request("second", Value::Null).await })
        };
        assert_eq!(
            server.receive().await.unwrap().unwrap(),
            json!({"jsonrpc":"2.0", "id":2, "method":"second"})
        );
        server
            .send(json!({"jsonrpc":"2.0", "id":2, "result":"two"}))
            .await
            .unwrap();
        assert_eq!(second.await.unwrap().unwrap(), json!("two"));
        assert!(!first.is_finished());
        server
            .send(json!({"jsonrpc":"2.0", "id":1, "result":"one"}))
            .await
            .unwrap();
        assert_eq!(first.await.unwrap().unwrap(), json!("one"));
    });
}
#[test]
fn incoming_server_request_reaches_registered_handler() {
    run(async {
        let (router, _, server) = connection(None);
        router.register_request_handler("server/echo", |params| Ok(json!({"echo":params})));
        server.run(vec![
            Step::Send(json!({"jsonrpc":"2.0", "id":"server-7", "method":"server/echo", "params":["tiếng"]})),
            Step::Expect(json!({"jsonrpc":"2.0", "id":"server-7", "result":{"echo":["tiếng"]}})),
        ]).await.unwrap();
    });
}
#[test]
fn unhandled_server_request_gets_method_not_found() {
    run(async {
        let (_router, _, server) = connection(None);
        server.run(vec![
            Step::Send(json!({"jsonrpc":"2.0", "id":-3, "method":"workspace/unknown"})),
            Step::Expect(json!({"jsonrpc":"2.0", "id":-3, "error":{"code":-32601, "message":"Method not found"}})),
        ]).await.unwrap();
    });
}
#[test]
fn pending_requests_fail_when_transport_closes() {
    run(async {
        let (router, mut events, mut server) = connection(None);
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("never-replies", Value::Null).await })
        };
        assert!(server.receive().await.unwrap().is_some());
        drop(server);
        assert_eq!(request.await.unwrap(), Err(Error::Closed));
        assert_eq!(events.recv().await, Some(Event::Closed(Error::Closed)));
        assert_eq!(
            router.request("later", Value::Null).await,
            Err(Error::Closed)
        );
        assert_eq!(
            router.notify("later", Value::Null).await,
            Err(Error::Closed)
        );
        assert!(router.state.pending.lock().unwrap().requests.is_empty());
    });
}
#[test]
fn notification_dispatched_without_reply() {
    run(async {
        let (router, mut events, mut server) = connection(None);
        server
            .send(json!({"jsonrpc":"2.0", "method":"server/notice", "params":{"count":7}}))
            .await
            .unwrap();
        assert_eq!(
            events.recv().await,
            Some(Event::Notification {
                method: "server/notice".into(),
                params: json!({"count":7})
            })
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), server.receive())
                .await
                .is_err(),
            "notifications must not get responses"
        );
        router.notify("client/notice", json!([1])).await.unwrap();
        assert_eq!(
            server.receive().await.unwrap(),
            Some(json!({"jsonrpc":"2.0", "method":"client/notice", "params":[1]}))
        );
    });
}
#[test]
fn trace_sink_receives_messages_in_both_directions() {
    run(async {
        let records = Arc::new(Mutex::new(Vec::new()));
        let trace: TraceSink = {
            let records = records.clone();
            Arc::new(move |record| records.lock().unwrap().push(record))
        };
        let (router, _, mut server) = connection(Some(trace));
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("echo", json!({"value":"tiếng"})).await })
        };
        let sent = server.receive().await.unwrap().unwrap();
        let received = json!({"jsonrpc":"2.0", "id":sent["id"], "result":null});
        server.send(received.clone()).await.unwrap();
        assert_eq!(request.await.unwrap().unwrap(), Value::Null);
        assert_eq!(
            *records.lock().unwrap(),
            vec![
                TraceRecord::Message {
                    direction: Direction::Sent,
                    message: sent
                },
                TraceRecord::Message {
                    direction: Direction::Received,
                    message: received
                },
            ]
        );
    });
}
#[test]
fn remote_errors_keep_code_message_and_data() {
    run(async {
        let (router, _, mut server) = connection(None);
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("fails", Value::Null).await })
        };
        let sent = server.receive().await.unwrap().unwrap();
        let error = ResponseError {
            code: -32001,
            message: "busy".into(),
            data: Some(json!({"retry":true})),
        };
        server
            .send(json!({"jsonrpc":"2.0", "id":sent["id"], "error":error}))
            .await
            .unwrap();
        assert_eq!(request.await.unwrap(), Err(Error::Remote(error)));
    });
}
#[test]
fn cancelled_requests_release_pending_entries_and_ignore_late_responses() {
    run(async {
        let (router, _, mut server) = connection(None);
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("cancelled", Value::Null).await })
        };
        let sent = server.receive().await.unwrap().unwrap();
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(router.state.pending.lock().unwrap().requests.is_empty());
        assert_eq!(
            server.receive().await.unwrap().unwrap(),
            json!({"jsonrpc":"2.0", "method":"$/cancelRequest", "params":{"id":sent["id"]}})
        );
        server
            .send(json!({"jsonrpc":"2.0", "id":sent["id"], "result":null}))
            .await
            .unwrap();
        router.notify("still-alive", Value::Null).await.unwrap();
        assert_eq!(
            server.receive().await.unwrap().unwrap()["method"],
            "still-alive"
        );
    });
}
#[test]
fn dropping_router_closes_the_owned_transport() {
    run(async {
        let (router, _, mut server) = connection(None);
        let weak = Arc::downgrade(&router.state);
        drop(router);
        assert!(weak.upgrade().is_none());
        assert!(server.receive().await.unwrap().is_none());
    });
}
#[test]
fn explicit_close_and_invalid_response_fail_pending_requests() {
    run(async {
        for invalid in [false, true] {
            let (router, mut events, mut server) = connection(None);
            let request = {
                let router = router.clone();
                tokio::spawn(async move { router.request("pending", Value::Null).await })
            };
            let sent = server.receive().await.unwrap().unwrap();
            if invalid {
                server.send(json!({"jsonrpc":"2.0", "id":sent["id"], "result":1, "error":{"code":-1,"message":"bad"}})).await.unwrap();
                assert!(matches!(request.await.unwrap(), Err(Error::Protocol(_))));
            } else {
                router.close();
                assert_eq!(request.await.unwrap(), Err(Error::Closed));
            }
            assert!(matches!(events.recv().await, Some(Event::Closed(_))));
            assert!(server.receive().await.unwrap().is_none());
        }
    });
}
#[test]
fn failing_request_handler_replies_with_its_error() {
    run(async {
        let (router, _, server) = connection(None);
        router.register_request_handler("workspace/configuration", |_| {
            Err(ResponseError {
                code: -32803,
                message: "refused".into(),
                data: Some(json!({"why":"untrusted"})),
            })
        });
        server.run(vec![
            Step::Send(json!({"jsonrpc":"2.0", "id":4, "method":"workspace/configuration"})),
            Step::Expect(json!({"jsonrpc":"2.0", "id":4, "error":{"code":-32803, "message":"refused", "data":{"why":"untrusted"}}})),
        ]).await.unwrap();
    });
}
#[test]
fn non_jsonrpc2_messages_and_invalid_request_ids_close_the_connection() {
    run(async {
        for message in [
            json!({"method":"server/notice"}),
            json!({"jsonrpc":"1.0", "method":"server/notice"}),
            json!({"jsonrpc":"2.0", "id":{"nested":1}, "method":"workspace/unknown"}),
            json!({"jsonrpc":"2.0", "id":1.5, "method":"workspace/unknown"}),
        ] {
            let (router, mut events, mut server) = connection(None);
            let request = {
                let router = router.clone();
                tokio::spawn(async move { router.request("pending", Value::Null).await })
            };
            server.receive().await.unwrap().unwrap();
            server.send(message.clone()).await.unwrap();
            assert!(
                matches!(events.recv().await, Some(Event::Closed(Error::Protocol(_)))),
                "{message}"
            );
            assert!(
                matches!(request.await.unwrap(), Err(Error::Protocol(_))),
                "{message}"
            );
            assert!(server.receive().await.unwrap().is_none(), "{message}");
        }
    });
}

#[test]
fn null_id_error_does_not_close_the_connection_or_consume_a_request() {
    run(async {
        let (router, mut events, mut server) = connection(None);
        let request = {
            let router = router.clone();
            tokio::spawn(async move { router.request("definition", Value::Null).await })
        };
        let sent = server.receive().await.unwrap().unwrap();
        server.send(json!({"jsonrpc":"2.0", "id":null, "error":{"code":-32700,"message":"Parse error"}})).await.unwrap();
        server
            .send(json!({"jsonrpc":"2.0", "id":sent["id"], "result":"still connected"}))
            .await
            .unwrap();
        assert_eq!(request.await.unwrap().unwrap(), json!("still connected"));
        assert!(events.try_recv().is_err());
    });
}

fn deferred() -> (Router, mpsc::UnboundedReceiver<Responder>, FakeServer) {
    let (router, _, server) = connection(None);
    let (sender, receiver) = mpsc::unbounded_channel();
    router.register_deferred_request_handler(
        "workspace/hold",
        Ok(json!({"applied":false})),
        move |params, responder| {
            assert_eq!(params, json!({"edit":"deferred"}));
            sender.send(responder).unwrap();
        },
    );
    (router, receiver, server)
}

async fn defer(
    server: &mut FakeServer,
    held: &mut mpsc::UnboundedReceiver<Responder>,
) -> Responder {
    server
        .send(json!({
            "jsonrpc":"2.0", "id":"held", "method":"workspace/hold", "params":{"edit":"deferred"}
        }))
        .await
        .unwrap();
    held.recv().await.unwrap()
}

async fn barrier(router: &Router, server: &mut FakeServer) {
    router.notify("client/barrier", Value::Null).await.unwrap();
    assert_eq!(
        server.receive().await.unwrap().unwrap(),
        json!({
            "jsonrpc":"2.0","method":"client/barrier"
        })
    );
}

#[test]
fn deferred_response_waits_for_explicit_reply() {
    run(async {
        let (router, mut held, mut server) = deferred();
        let responder = defer(&mut server, &mut held).await;
        barrier(&router, &mut server).await;
        responder.respond(Ok(json!({"applied":true})));
        assert_eq!(
            server.receive().await.unwrap().unwrap(),
            json!({"jsonrpc":"2.0","id":"held","result":{"applied":true}})
        );
        barrier(&router, &mut server).await;
    });
}

#[test]
fn dropping_deferred_response_replies_once() {
    run(async {
        let (router, mut held, mut server) = deferred();
        let responder = defer(&mut server, &mut held).await;
        drop(responder);
        assert_eq!(
            server.receive().await.unwrap().unwrap(),
            json!({"jsonrpc":"2.0","id":"held","result":{"applied":false}})
        );
        barrier(&router, &mut server).await;
    });
}

#[test]
fn deferred_responder_after_close_sends_nothing() {
    run(async {
        let (router, mut held, mut server) = deferred();
        let responder = defer(&mut server, &mut held).await;
        let dropped = defer(&mut server, &mut held).await;
        router.close();
        responder.respond(Ok(json!({"applied":true})));
        drop(dropped);
        assert_eq!(server.receive().await.unwrap(), None);
    });
}

#[test]
fn deferred_registration_leaves_unknown_requests_unhandled() {
    run(async {
        let (_router, _held, server) = deferred();
        server.run(vec![
            Step::Send(json!({"jsonrpc":"2.0","id":9,"method":"workspace/unregistered"})),
            Step::Expect(json!({"jsonrpc":"2.0","id":9,"error":{"code":-32601,"message":"Method not found"}})),
        ]).await.unwrap();
    });
}
