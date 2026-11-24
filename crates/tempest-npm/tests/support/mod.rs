use std::{
    collections::VecDeque,
    sync::{
        Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};

use tempest_npm::{Request, Response, Transport, TransportError};

pub const WAIT: Duration = Duration::from_secs(5);

pub struct Seen {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub debug: String,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

pub enum Step {
    Reply(Response),
    Fail(TransportError),
    Blocked {
        entered: Sender<()>,
        release: Receiver<()>,
        response: Response,
    },
}

pub struct Gate {
    pub entered: Receiver<()>,
    pub release: Sender<()>,
}

impl Step {
    pub fn blocked(response: Response) -> (Self, Gate) {
        let (entered, wait_for_entry) = mpsc::channel();
        let (release, wait_for_release) = mpsc::channel();
        (
            Self::Blocked {
                entered,
                release: wait_for_release,
                response,
            },
            Gate {
                entered: wait_for_entry,
                release,
            },
        )
    }
}

pub struct Fake {
    steps: Mutex<VecDeque<Step>>,
    pub seen: Mutex<Vec<Seen>>,
}

impl Fake {
    pub fn new(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into_iter().collect()),
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl Transport for Fake {
    fn get(&self, request: &Request) -> Result<Response, TransportError> {
        self.seen.lock().unwrap().push(Seen {
            url: request.url.clone(),
            headers: request
                .headers
                .iter()
                .map(|(key, value)| (key.clone(), value.as_str().to_owned()))
                .collect(),
            debug: format!("{request:?}"),
        });
        let step = self.steps.lock().unwrap().pop_front();
        match step {
            Some(Step::Reply(response)) => Ok(response),
            Some(Step::Fail(error)) => Err(error),
            Some(Step::Blocked {
                entered,
                release,
                response,
            }) => {
                entered.send(()).unwrap();
                release
                    .recv_timeout(WAIT)
                    .map_err(|_| TransportError::Timeout)?;
                Ok(response)
            }
            None => Err(TransportError::Io("Unexpected test request".into())),
        }
    }
}

pub fn reply(status: u16) -> Response {
    Response {
        status,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

pub fn redirect(location: &str) -> Response {
    Response {
        headers: vec![("Location".into(), location.into())],
        ..reply(302)
    }
}

pub fn packument() -> Response {
    Response {
        headers: vec![("ETag".into(), "revision-1".into())],
        body: br#"{
            "name": "pkg",
            "dist-tags": {"latest": "2.0.0", "beta": "2.0.0-beta.1"},
            "versions": {"1.2.3": {}, "1.8.0": {}, "2.0.0": {}}
        }"#
        .to_vec(),
        ..reply(200)
    }
}
