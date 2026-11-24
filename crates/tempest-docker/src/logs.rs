use bytes::Bytes;
use hyper::{Method, Response};
use serde::Deserialize;

use crate::api::api_error;
use crate::lifecycle::{container_error, validate_container};
use crate::stream::{Decoder, Multiplex, Receiver, Stream};
use crate::{Docker, DockerError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    All,
    Last(u32),
}

pub struct Logs(Stream<LogEvent>);

impl Logs {
    /// Read regularly to let the bounded stream advance. Dropping the handle closes its connection.
    pub fn events(&self) -> &Receiver<LogEvent> {
        &self.0.events
    }
}

#[derive(Debug)]
pub enum LogEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Terminal(Vec<u8>),
    Failed(DockerError),
    Ended,
}

impl Docker {
    pub fn logs(&self, container: &str, tail: Tail) -> Result<Logs, DockerError> {
        #[derive(Deserialize)]
        struct Inspect {
            #[serde(rename = "Id")]
            id: String,
            #[serde(rename = "Config")]
            config: Config,
        }
        #[derive(Deserialize)]
        struct Config {
            #[serde(rename = "Tty")]
            tty: bool,
        }

        validate_container(container)?;
        let inspect: Inspect = self
            .get_json(&format!("/containers/{container}/json"))
            .map_err(container_error)?;
        validate_container(&inspect.id)?;
        let tail = match tail {
            Tail::All => "all".into(),
            Tail::Last(count) => count.to_string(),
        };
        let path = format!(
            "/containers/{}/logs?follow=1&stdout=1&stderr=1&timestamps=1&tail={tail}",
            inspect.id
        );
        let request = self.make_request(Method::GET, &path)?;
        let decoder = if inspect.config.tty {
            LogsDecoder::Terminal
        } else {
            LogsDecoder::Multiplex(Multiplex::default())
        };
        self.stream(request, decoder).map(Logs)
    }
}

enum LogsDecoder {
    Terminal,
    Multiplex(Multiplex),
}

impl Decoder for LogsDecoder {
    type Event = LogEvent;

    fn feed(&mut self, bytes: Bytes, events: &mut Vec<LogEvent>) -> Result<(), DockerError> {
        match self {
            Self::Terminal => {
                events.push(LogEvent::Terminal(bytes.to_vec()));
                Ok(())
            }
            Self::Multiplex(decoder) => decoder.feed(bytes, |id, payload| {
                events.push(if id == 1 {
                    LogEvent::Stdout(payload)
                } else {
                    LogEvent::Stderr(payload)
                });
            }),
        }
    }

    fn finish(&mut self, _: &mut Vec<LogEvent>) -> Result<(), DockerError> {
        match self {
            Self::Terminal => Ok(()),
            Self::Multiplex(decoder) => decoder.finish(),
        }
    }

    fn failed(&self, error: DockerError) -> LogEvent {
        LogEvent::Failed(error)
    }
    fn ended(&self) -> LogEvent {
        LogEvent::Ended
    }

    fn request_error(&self, response: &Response<Bytes>) -> DockerError {
        container_error(api_error(response))
    }
}
