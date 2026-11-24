use std::net::Ipv6Addr;

use bytes::Bytes;
use hyper::Method;
use serde::Deserialize;
use url::form_urlencoded::Serializer;

use crate::stream::{Decoder, JsonLines, Receiver, Stream};
use crate::{Docker, DockerError};

pub struct Progress(Stream<ProgressEvent>);

impl Progress {
    /// Read regularly to let the bounded stream advance. Dropping the handle closes its connection.
    pub fn events(&self) -> &Receiver<ProgressEvent> {
        &self.0.events
    }
}

#[derive(Debug)]
pub enum ProgressEvent {
    Status {
        id: Option<String>,
        status: String,
        current: Option<u64>,
        total: Option<u64>,
    },
    Failed(DockerError),
    Finished,
}

impl Docker {
    /// Pulls a public image by tag or digest.
    pub fn pull(&self, image: &str) -> Result<Progress, DockerError> {
        let reference = ImageReference::parse(image)?;
        let mut query = Serializer::new(String::new());
        if reference.digest.is_some() {
            query.append_pair("fromImage", image);
        } else {
            query.append_pair("fromImage", reference.name);
            query.append_pair("tag", reference.tag.unwrap_or("latest"));
        }
        let request =
            self.make_request(Method::POST, &format!("/images/create?{}", query.finish()))?;
        self.stream(request, ProgressDecoder::default())
            .map(Progress)
    }
}

struct ImageReference<'a> {
    name: &'a str,
    tag: Option<&'a str>,
    digest: Option<&'a str>,
}

impl<'a> ImageReference<'a> {
    fn parse(image: &'a str) -> Result<Self, DockerError> {
        let invalid = || DockerError::Invalid("invalid Docker image reference".into());
        let (tagged, digest) = image
            .split_once('@')
            .map_or((image, None), |(name, digest)| (name, Some(digest)));
        let tag_start = tagged
            .rfind(':')
            .filter(|colon| tagged.rfind('/').is_none_or(|slash| *colon > slash));
        let (name, tag) = tag_start.map_or((tagged, None), |colon| {
            (&tagged[..colon], Some(&tagged[colon + 1..]))
        });
        if !valid_image_name(name)
            || tag.is_some_and(|tag| !valid_tag(tag))
            || digest.is_some_and(|digest| !valid_digest(digest))
        {
            return Err(invalid());
        }
        Ok(Self { name, tag, digest })
    }
}

fn valid_image_name(name: &str) -> bool {
    let repository = match name.split_once('/') {
        Some((first, repository)) if is_registry(first) => {
            if !valid_registry(first) {
                return false;
            }
            repository
        }
        _ => name,
    };
    repository.len() <= 255 && repository.split('/').all(valid_component)
}

fn is_registry(component: &str) -> bool {
    component.contains(['.', ':']) || component == "localhost"
}

fn valid_registry(registry: &str) -> bool {
    fn valid_port(port: &str) -> bool {
        !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
    }
    if let Some(ipv6) = registry.strip_prefix('[') {
        return ipv6.split_once(']').is_some_and(|(ip, tail)| {
            ip.parse::<Ipv6Addr>()
                .is_ok_and(|address| address.to_ipv4_mapped().is_none())
                && (tail.is_empty() || tail.strip_prefix(':').is_some_and(valid_port))
        });
    }
    let host = if let Some((host, port)) = registry.split_once(':') {
        if !valid_port(port) {
            return false;
        }
        host
    } else {
        registry
    };
    host.split('.').all(|label| {
        label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

fn valid_component(component: &str) -> bool {
    let mut bytes = component.as_bytes();
    loop {
        let length = bytes
            .iter()
            .take_while(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            .count();
        if length == 0 {
            return false;
        }
        bytes = &bytes[length..];
        bytes = match bytes {
            [] => return true,
            [b'.', rest @ ..] | [b'_', b'_', rest @ ..] | [b'_', rest @ ..] => rest,
            [b'-', ..] => &bytes[bytes.iter().take_while(|byte| **byte == b'-').count()..],
            _ => return false,
        };
    }
}

fn valid_tag(tag: &str) -> bool {
    tag.len() <= 128
        && tag
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn valid_digest(digest: &str) -> bool {
    digest.split_once(':').is_some_and(|(algorithm, hex)| {
        algorithm.split(['+', '.', '_', '-']).all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }) && hex.len() >= 32
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

#[derive(Default)]
struct ProgressDecoder {
    lines: JsonLines,
}

impl Decoder for ProgressDecoder {
    type Event = ProgressEvent;

    fn feed(&mut self, bytes: Bytes, events: &mut Vec<ProgressEvent>) -> Result<(), DockerError> {
        self.lines.feed(&bytes, |line| progress_line(line, events))
    }

    fn finish(&mut self, events: &mut Vec<ProgressEvent>) -> Result<(), DockerError> {
        self.lines.finish(|line| progress_line(line, events))
    }

    fn failed(&self, error: DockerError) -> ProgressEvent {
        ProgressEvent::Failed(error)
    }
    fn ended(&self) -> ProgressEvent {
        ProgressEvent::Finished
    }
}

fn progress_line(line: &[u8], events: &mut Vec<ProgressEvent>) -> Result<(), DockerError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        id: Option<String>,
        status: Option<String>,
        progress_detail: Option<Detail>,
        error: Option<String>,
        error_detail: Option<ErrorDetail>,
    }
    #[derive(Default, Deserialize)]
    struct Detail {
        current: Option<u64>,
        total: Option<u64>,
    }
    #[derive(Deserialize)]
    struct ErrorDetail {
        message: Option<String>,
    }

    let row: Row =
        serde_json::from_slice(line).map_err(|error| DockerError::Decode(error.to_string()))?;
    if let Some(error) = row
        .error_detail
        .and_then(|detail| detail.message)
        .or(row.error)
    {
        return Err(DockerError::ImageProgress(error));
    }
    if let Some(status) = row.status {
        let Detail { current, total } = row.progress_detail.unwrap_or_default();
        events.push(ProgressEvent::Status {
            id: row.id,
            status,
            current,
            total,
        });
    }
    Ok(())
}
