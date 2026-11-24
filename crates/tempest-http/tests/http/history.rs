use std::{fs, path::Path, time::Duration};

use hyper::{Response, header};
use tempest_http::{Event, HISTORY_BODY_CAPACITY, History, HttpError, RunError, RunEvent};

use crate::{
    run::{Fixture, events},
    stream::{many_chunks, runtime},
    support::{Server, body},
};

fn history(f: &Fixture) -> History {
    History::open(f.app.path(), f.root.path()).unwrap()
}

fn echo() -> Server {
    Server::start(None, |req| async move {
        Response::new(body(req.uri().path().to_owned()))
    })
}

fn assert_files_exclude(dir: &Path, text: &str) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_files_exclude(&path, text);
        } else {
            let bytes = fs::read(&path).unwrap();
            assert!(
                !bytes
                    .windows(text.len())
                    .any(|bytes| bytes == text.as_bytes()),
                "sensitive value in {}",
                path.display()
            );
        }
    }
}

#[test]
fn records_a_run_and_reads_it_back() {
    runtime(async {
        let server = echo();
        let f = Fixture::new(true);
        let result = events(f.run_all(&format!(
            "GET {}\n> {{% client.test('check', () => client.assert(response.status === 200)); %}}",
            server.url("/hello")
        )))
        .await;
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
        let store = history(&f);
        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        assert_eq!(entry.request.url, server.url("/hello"));
        assert_eq!(entry.request.method, "GET");
        assert_eq!(entry.response.status, 200);
        assert_eq!(entry.tests[0].name, "check");
        assert!(entry.tests[0].passed);
        assert!(!entry.truncated);
        assert_eq!(store.body(&entry.id).unwrap().unwrap(), b"/hello");
    });
}

#[test]
fn keeps_only_the_fifty_newest_and_deletes_evicted_files() {
    runtime(async {
        let server = echo();
        let f = Fixture::new(false);
        let mut id = None;
        let store = history(&f);
        for i in 0..51 {
            let result = events(f.run_all(&format!("GET {}", server.url(&format!("/{i}"))))).await;
            assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
            if i == 0 {
                id = Some(store.entries().unwrap()[0].id.clone());
            }
        }
        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 50);
        assert_eq!(entries[0].request.url, server.url("/50"));
        assert_eq!(entries[49].request.url, server.url("/1"));
        let id = id.unwrap();
        assert!(
            !store
                .directory()
                .join("entries")
                .join(format!("{id}.json"))
                .exists()
        );
        assert!(!store.directory().join("bodies").join(id).exists());
        assert_eq!(
            fs::read_dir(store.directory().join("entries"))
                .unwrap()
                .count(),
            50
        );
        assert_eq!(
            fs::read_dir(store.directory().join("bodies"))
                .unwrap()
                .count(),
            50
        );
    });
}

#[test]
fn a_no_log_request_writes_nothing() {
    runtime(async {
        let server = echo();
        let f = Fixture::new(false);
        let result = events(f.run_all(&format!("# @no-log\nGET {}", server.url("/")))).await;
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
        assert!(history(&f).entries().unwrap().is_empty());
        assert_eq!(fs::read_dir(f.app.path()).unwrap().count(), 0);
    });
}

#[test]
fn stores_private_values_as_placeholders() {
    runtime(async {
        let server = echo();
        let f = Fixture::new(false);
        let environments = tempest_http::Environments::load(f.root.path(), f.app.path()).unwrap();
        fs::create_dir_all(environments.private_path().parent().unwrap()).unwrap();
        fs::write(
            environments.private_path(),
            r#"{"test":{"private":"space test fixture"}}"#,
        )
        .unwrap();
        let source = format!(
            "POST {}{{{{private}}}}\nX-Private: {{{{private}}}}\n\n{{{{private}}}}",
            server.url("/")
        );
        let result = events(f.run_all(&source)).await;
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
        let store = history(&f);
        let entries = store.entries().unwrap();
        assert_eq!(entries[0].request.url, server.url("/{{private}}"));
        assert_eq!(entries[0].request.headers[0].1, "{{private}}");
        assert_eq!(entries[0].request.body, "{{private}}");
        assert_eq!(
            store.body(&entries[0].id).unwrap().unwrap(),
            b"/{{private}}"
        );
        assert_files_exclude(store.directory(), "space test fixture");
        assert_files_exclude(store.directory(), "space%20test%20fixture");
    });
}

#[test]
fn redacts_a_private_value_echoed_as_form_data() {
    runtime(async {
        let server = Server::start(None, |_| async {
            Response::new(body("value=fixture+with+spaces%2B%7E*"))
        });
        let f = Fixture::new(false);
        let environments = tempest_http::Environments::load(f.root.path(), f.app.path()).unwrap();
        fs::create_dir_all(environments.private_path().parent().unwrap()).unwrap();
        fs::write(
            environments.private_path(),
            r#"{"test":{"private":"fixture with spaces+~*"}}"#,
        )
        .unwrap();
        let result = events(f.run_all(&format!("GET {}", server.url("/")))).await;
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
        let store = history(&f);
        let entry = &store.entries().unwrap()[0];
        assert_eq!(
            store.body(&entry.id).unwrap().unwrap(),
            b"value={{private}}"
        );
        assert_files_exclude(store.directory(), "fixture+with+spaces%2B%7E*");
    });
}

#[test]
fn redacts_credential_headers() {
    runtime(async {
        let values = [
            "auth-fixture",
            "proxy-fixture",
            "cookie-fixture",
            "set-cookie-fixture",
        ];
        let server = Server::start(None, move |req| async move {
            assert_eq!(req.headers()[header::AUTHORIZATION], "Bearer auth-fixture");
            assert_eq!(
                req.headers()[header::PROXY_AUTHORIZATION],
                "Basic proxy-fixture"
            );
            assert_eq!(req.headers()[header::COOKIE], "session=cookie-fixture");
            Response::builder()
                .header(header::SET_COOKIE, "session=set-cookie-fixture; Path=/")
                .body(body(values.join(" ")))
                .unwrap()
        });
        let f = Fixture::new(false);
        let source = format!(
            "GET {}\nAuthorization: Bearer auth-fixture\nProxy-Authorization: Basic proxy-fixture\nCookie: session=cookie-fixture",
            server.url("/")
        );
        events(f.run_all(&source)).await;
        let store = history(&f);
        let entries = store.entries().unwrap();
        assert_eq!(
            entries[0]
                .request
                .headers
                .iter()
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>(),
            ["<redacted>"; 3]
        );
        assert_eq!(
            entries[0]
                .response
                .headers
                .iter()
                .find(|(name, _)| name == "set-cookie")
                .unwrap()
                .1,
            "<redacted>"
        );
        for value in values {
            assert_files_exclude(store.directory(), value);
        }
    });
}

#[test]
fn stores_globals_captured_from_a_response_as_placeholders() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            if req.uri().path() == "/login" {
                Response::builder()
                    .header("Content-Type", "application/json")
                    .body(body(
                        r#"{"token":"global-fixture","clear":"cleared-fixture"}"#,
                    ))
                    .unwrap()
            } else {
                assert_eq!(req.uri().path(), "/global-fixture/request-fixture");
                Response::new(body(req.uri().path().to_owned()))
            }
        });
        let f = Fixture::new(true);
        let source = format!(
            r#"GET {}
> {{%
    client.global.set("token", response.body.token);
    client.global.set("cleared", response.body.clear);
    client.global.clear("cleared");
    client.test(response.body.token, () => client.assert(false, response.body.clear));
%}}
###
< {{% request.variables.set("id", "request-fixture"); %}}
GET {}{{{{token}}}}/{{{{id}}}}
"#,
            server.url("/login"),
            server.url("/")
        );
        let result = events(f.run_all(&source)).await;
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
        let store = history(&f);
        let entries = store.entries().unwrap();
        assert_eq!(entries[0].request.url, server.url("/{{token}}/{{id}}"));
        assert_eq!(entries[1].tests[0].name, "{{token}}");
        assert_eq!(entries[1].tests[0].message.as_deref(), Some("{{cleared}}"));
        for value in ["global-fixture", "request-fixture", "cleared-fixture"] {
            assert_files_exclude(store.directory(), value);
        }
    });
}

#[test]
fn caps_the_stored_body() {
    runtime(async {
        let (server, _) = many_chunks(40);
        let f = Fixture::new(false);
        events(f.run_all(&format!("GET {}", server.url("/")))).await;
        let store = history(&f);
        let entry = store.entries().unwrap().remove(0);
        assert!(entry.truncated);
        assert_eq!(entry.bytes, 40 * 32 * 1024);
        assert_eq!(
            store.body(&entry.id).unwrap().unwrap().len(),
            HISTORY_BODY_CAPACITY
        );
    });
}

#[cfg(unix)]
#[test]
fn creates_private_directories() {
    use std::os::unix::fs::PermissionsExt;
    runtime(async {
        let f = Fixture::new(false);
        let server = echo();
        events(f.run_all(&format!("GET {}", server.url("/")))).await;
        let store = history(&f);
        for path in [
            store.directory().parent().unwrap().to_owned(),
            store.directory().to_owned(),
            store.directory().join("entries"),
            store.directory().join("bodies"),
        ] {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
    });
}

#[test]
fn treats_a_corrupt_index_as_empty() {
    runtime(async {
        let f = Fixture::new(false);
        let server = echo();
        let store = history(&f);
        events(f.run_all(&format!("GET {}", server.url("/old")))).await;
        fs::write(store.directory().join("index.json"), b"[").unwrap();
        assert!(store.entries().unwrap().is_empty());
        events(f.run_all(&format!("GET {}", server.url("/new")))).await;
        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].request.url, server.url("/new"));
    });
}

#[test]
fn concurrent_writers_do_not_lose_entries() {
    runtime(async {
        let server = echo();
        let f = Fixture::new(false);
        let other = tempest_http::Session::new(f.root.path(), f.app.path(), "test").unwrap();
        let first = f.run_all(&format!("GET {}", server.url("/first")));
        let source = tempest_http::parse(&format!("GET {}", server.url("/second")));
        let second = other.run_all(&source, &f.path());
        let one = events(first).await;
        let two = events(second).await;
        assert!(matches!(one.last(), Some(RunEvent::Handled(_))));
        assert!(matches!(two.last(), Some(RunEvent::Handled(_))));
        let mut urls: Vec<_> = history(&f)
            .entries()
            .unwrap()
            .into_iter()
            .map(|entry| entry.request.url)
            .collect();
        urls.sort();
        assert_eq!(urls, [server.url("/first"), server.url("/second")]);
    });
}

#[test]
fn history_is_recorded_when_events_are_not_read() {
    runtime(async {
        let (server, _) = many_chunks(100);
        let f = Fixture::new(false);
        let run = f.run_all(&format!("GET {}", server.url("/")));
        let store = history(&f);
        let entry = loop {
            if let Some(entry) = store.entries().unwrap().pop() {
                break entry;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        assert_eq!(entry.bytes, 100 * 32 * 1024);
        let result = events(run).await;
        let bytes: usize = result
            .iter()
            .filter_map(|event| {
                if let RunEvent::Exchange(Event::Body(body)) = event {
                    assert!(body.iter().all(|b| *b == b'x'));
                    Some(body.len())
                } else {
                    None
                }
            })
            .sum();
        assert_eq!(bytes as u64, entry.bytes);
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
    });
}

#[test]
fn spill_overflow_fails_the_exchange_and_records_retained_body() {
    runtime(async {
        let (server, _) = many_chunks(2048);
        let f = Fixture::new(false);
        let run = f.run_all(&format!("GET {}", server.url("/")));
        let store = history(&f);
        let entry = loop {
            if let Some(entry) = store.entries().unwrap().pop() {
                break entry;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let result = events(run).await;
        assert!(
            matches!(result.last(), Some(RunEvent::Failed(RunError::Http(HttpError::EventBufferFull { max }))) if *max == 16 * 1024 * 1024)
        );
        assert!(entry.truncated);
        let delivered: usize = result
            .iter()
            .filter_map(|event| match event {
                RunEvent::Exchange(Event::Body(chunk)) => Some(chunk.len()),
                _ => None,
            })
            .sum();
        assert_eq!(entry.bytes, delivered as u64);
        assert!(delivered < 2048 * 32 * 1024);
        assert_eq!(
            store.body(&entry.id).unwrap().unwrap(),
            vec![b'x'; HISTORY_BODY_CAPACITY]
        );
    });
}

#[test]
fn cancelled_exchanges_are_not_recorded() {
    runtime(async {
        let server = Server::start(None, |_| std::future::pending());
        let f = Fixture::new(false);
        let mut run = f.run_all(&format!("GET {}", server.url("/")));
        assert!(matches!(run.recv().await, Some(RunEvent::Started { .. })));
        run.canceller().cancel();
        while run.recv().await.is_some() {}
        assert!(history(&f).entries().unwrap().is_empty());
    });
}
