use std::path::PathBuf;

use hyper::{Response, StatusCode};
use tempest_http::{Event, RunError, RunEvent, RunHandle, Session, parse};
use tempest_project::TrustStore;

use crate::{
    stream::runtime,
    support::{Server, body},
};

pub(crate) struct Fixture {
    pub root: tempfile::TempDir,
    pub app: tempfile::TempDir,
    pub session: Session,
}

impl Fixture {
    pub(crate) fn new(trusted: bool) -> Self {
        let root = tempfile::TempDir::new().unwrap();
        let app = tempfile::TempDir::new().unwrap();
        if trusted {
            TrustStore::load(app.path()).trust(root.path()).unwrap();
        }
        let session = Session::new(root.path(), app.path(), "test").unwrap();
        Self { root, app, session }
    }

    pub(crate) fn path(&self) -> PathBuf {
        self.root.path().join("requests.http")
    }

    pub(crate) fn run_all(&self, source: &str) -> RunHandle {
        self.session.run_all(&parse(source), &self.path())
    }
}

pub(crate) async fn events(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = Vec::new();
    while let Some(event) = run.recv().await {
        events.push(event);
    }
    events
}

fn paths() -> Server {
    Server::start(None, |req| async move {
        Response::new(body(req.uri().path().to_owned()))
    })
}

fn bodies(events: &[RunEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| {
            if let RunEvent::Exchange(Event::Body(chunk)) = event {
                Some(std::str::from_utf8(chunk).unwrap())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn runs_a_single_request_by_name() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(false);
        let source = format!(
            "### first\nGET {}\n### second\nGET {}",
            server.url("/one"),
            server.url("/two")
        );
        let run = f.session.run(&parse(&source), &f.path(), "second");
        let result = events(run).await;
        assert_eq!(bodies(&result), ["/two"]);
        assert!(matches!(result[0], RunEvent::Started { index: 1, .. }));
        assert!(matches!(result.last(), Some(RunEvent::Handled(_))));
    });
}

#[test]
fn runs_an_unnamed_request_by_index() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(false);
        let file = parse(&format!(
            "GET {}\n###\nGET {}",
            server.url("/one"),
            server.url("/two")
        ));
        let result = events(f.session.run_at(&file, &f.path(), 1)).await;
        assert_eq!(bodies(&result), ["/two"]);
    });
}

#[test]
fn runs_every_request_in_file_order() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(false);
        let source = format!(
            "GET {}\n###\nGET {}\n###\nGET {}",
            server.url("/one"),
            server.url("/two"),
            server.url("/three")
        );
        assert_eq!(
            bodies(&events(f.run_all(&source)).await),
            ["/one", "/two", "/three"]
        );
    });
}

#[test]
fn a_token_captured_by_one_response_feeds_the_next_request() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            if req.uri().path() == "/login" {
                Response::builder()
                    .header("Content-Type", "application/json")
                    .body(body(r#"{"token":"demo"}"#))
                    .unwrap()
            } else {
                assert_eq!(req.headers()["Authorization"], "Bearer demo");
                Response::new(body("authorized"))
            }
        });
        let f = Fixture::new(true);
        let source = format!(
            "GET {}\n> {{% client.global.set('token', response.body.token); %}}\n###\nGET {}\nAuthorization: Bearer {{{{token}}}}",
            server.url("/login"),
            server.url("/next")
        );
        let result = events(f.run_all(&source)).await;
        assert_eq!(bodies(&result), [r#"{"token":"demo"}"#, "authorized"]);
        assert!(matches!(&result[4], RunEvent::Handled(outcome) if outcome.globals_changed));
    });
}

#[test]
fn pre_request_variables_reach_the_outgoing_request() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(true);
        let source = format!(
            "< {{% request.variables.set('path', 'custom'); %}}\nGET {}{{{{path}}}}",
            server.url("/")
        );
        assert_eq!(bodies(&events(f.run_all(&source)).await), ["/custom"]);
    });
}

#[test]
fn reports_test_results_with_the_response() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(true);
        let source = format!(
            "GET {}\n> {{% client.test('status', () => client.assert(response.status === 200)); %}}",
            server.url("/")
        );
        let result = events(f.run_all(&source)).await;
        let Some(RunEvent::Handled(outcome)) = result.last() else {
            panic!("{result:?}")
        };
        assert_eq!(outcome.tests[0].name, "status");
        assert!(outcome.tests[0].passed);
    });
}

#[test]
fn continues_after_an_unresolved_request() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(false);
        let source = format!(
            "GRAPHQL {}\n###\nGET {}{{{{missing}}}}\n###\nGET {}",
            server.url("/"),
            server.url("/"),
            server.url("/next")
        );
        let result = events(f.run_all(&source)).await;
        assert!(matches!(result[1], RunEvent::Failed(RunError::Parse(_))));
        assert!(matches!(result[3], RunEvent::Failed(RunError::Resolve(_))));
        assert_eq!(bodies(&result), ["/next"]);
    });
}

#[test]
fn refuses_handler_blocks_in_an_untrusted_project() {
    runtime(async {
        let server = Server::start(None, |_| async {
            panic!("request with an untrusted handler reached the server")
        });
        let f = Fixture::new(false);
        let source = format!("GET {}\n> {{% client.log('blocked'); %}}", server.url("/"));
        let result = events(f.run_all(&source)).await;
        assert!(matches!(
            result.last(),
            Some(RunEvent::Failed(RunError::UntrustedHandler))
        ));
    });
}

#[test]
fn runs_block_free_requests_in_an_untrusted_project() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(false);
        assert_eq!(
            bodies(&events(f.run_all(&format!("GET {}", server.url("/works")))).await),
            ["/works"]
        );
    });
}

#[test]
fn handler_outcome_arrives_after_the_body() {
    runtime(async {
        let server = paths();
        let f = Fixture::new(true);
        let source = format!(
            "GET {}\n> {{% client.log(response.body); %}}",
            server.url("/handled")
        );
        let result = events(f.run_all(&source)).await;
        assert!(
            matches!(result[1], RunEvent::Exchange(Event::Head(ref head)) if head.status == StatusCode::OK)
        );
        assert!(
            matches!(result[2], RunEvent::Exchange(Event::Body(ref chunk)) if chunk == "/handled")
        );
        assert!(matches!(
            result[3],
            RunEvent::Exchange(Event::Finished { .. })
        ));
        assert!(matches!(result[4], RunEvent::Handled(ref outcome) if outcome.log == "/handled"));
        assert_eq!(result.len(), 5);
    });
}

#[test]
fn revoking_trust_mid_file_stops_later_handlers() {
    runtime(async {
        let f = Fixture::new(true);
        let trust_path = f.app.path().join("trust.json");
        let server = Server::start(None, move |req| {
            let trust_path = trust_path.clone();
            async move {
                if req.uri().path() == "/revoke" {
                    std::fs::remove_file(trust_path).unwrap();
                    Response::new(body("revoked"))
                } else {
                    panic!("later handler-bearing request ran after revocation")
                }
            }
        });
        let source = format!(
            "GET {}\n> {{% client.log('first must be skipped'); %}}\n###\n< {{% client.log('second must be skipped'); %}}\nGET {}",
            server.url("/revoke"),
            server.url("/next")
        );
        let result = events(f.run_all(&source)).await;
        assert_eq!(bodies(&result), ["revoked"]);
        assert_eq!(
            result
                .iter()
                .filter(|event| matches!(event, RunEvent::Failed(RunError::UntrustedHandler)))
                .count(),
            2
        );
        assert!(
            !result
                .iter()
                .any(|event| matches!(event, RunEvent::Handled(_)))
        );
    });
}

#[test]
fn a_commented_file_runs_with_its_variables_and_the_selected_environment() {
    runtime(async {
        let server = Server::start(None, |req| async move {
            let token = req
                .headers()
                .get("X-Token")
                .map_or("-", |value| value.to_str().unwrap())
                .to_owned();
            Response::new(body(format!("{} {token}", req.uri())))
        });
        let f = Fixture::new(false);
        let shared = f.root.path().join(".tempest/http-env.json");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::write(
            &shared,
            format!(
                r#"{{"test": {{"host": "{}", "token": "shared"}}, "prod": {{"host": "http://192.0.2.1"}}}}"#,
                server.url("")
            ),
        )
        .unwrap();
        let env = tempest_http::Environments::load(f.root.path(), f.app.path()).unwrap();
        std::fs::create_dir_all(env.private_path().parent().unwrap()).unwrap();
        std::fs::write(env.private_path(), r#"{"test": {"token": "private"}}"#).unwrap();
        let source = "@kind = items\n\
            # a hash comment\n\
            // a slash comment\n\
            ### list\n\
            GET {{host}}/{{kind}}?page=1\n\
            X-Token: {{token}}\n\
            \n\
            ### one\n\
            # comment between the separator and the request line\n\
            GET {{host}}/{{kind}}/7\n";
        let file = parse(source);
        assert_eq!(file.requests.len(), 2);
        let result = events(f.session.run_all(&file, &f.path())).await;
        assert_eq!(bodies(&result), ["/items?page=1 private", "/items/7 -"]);
        assert!(
            !result
                .iter()
                .any(|event| matches!(event, RunEvent::Failed(_)))
        );
    });
}
