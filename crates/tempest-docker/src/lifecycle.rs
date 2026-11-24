use std::time::Duration;

use bytes::Bytes;
use hyper::{Method, Response};

use crate::api::{DEADLINE, api_error};
use crate::{Docker, DockerError};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemoveOptions {
    pub force: bool,
    pub volumes: bool,
}

impl Docker {
    pub fn start(&self, container: &str) -> Result<(), DockerError> {
        self.container_action(Method::POST, container, "/start", DEADLINE)
    }

    pub fn stop(&self, container: &str, grace_seconds: Option<u32>) -> Result<(), DockerError> {
        self.graceful_action(container, "stop", grace_seconds)
    }

    pub fn restart(&self, container: &str, grace_seconds: Option<u32>) -> Result<(), DockerError> {
        self.graceful_action(container, "restart", grace_seconds)
    }

    pub fn remove(&self, container: &str, options: RemoveOptions) -> Result<(), DockerError> {
        let suffix = format!("?force={}&v={}", options.force, options.volumes);
        self.container_action(Method::DELETE, container, &suffix, DEADLINE)
    }

    fn graceful_action(
        &self,
        container: &str,
        action: &str,
        grace_seconds: Option<u32>,
    ) -> Result<(), DockerError> {
        let mut suffix = format!("/{action}");
        let mut deadline = DEADLINE;
        if let Some(seconds) = grace_seconds {
            suffix.push_str(&format!("?t={seconds}"));
            deadline += Duration::from_secs(seconds.into());
        }
        self.container_action(Method::POST, container, &suffix, deadline)
    }

    fn container_action(
        &self,
        method: Method,
        container: &str,
        suffix: &str,
        deadline: Duration,
    ) -> Result<(), DockerError> {
        validate_container(container)?;
        let path = format!("/containers/{container}{suffix}");
        let response = self.request(method, &path, deadline)?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(container_error(&response))
        }
    }
}

pub(crate) fn validate_container(container: &str) -> Result<(), DockerError> {
    if container
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && container
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    {
        Ok(())
    } else {
        Err(DockerError::Invalid(
            "invalid Docker container reference".into(),
        ))
    }
}

fn container_error(response: &Response<Bytes>) -> DockerError {
    match api_error(response) {
        DockerError::Api { status: 304, .. } => DockerError::AlreadyInState,
        DockerError::Api {
            status: 404,
            message,
        } => DockerError::NotFound(message),
        DockerError::Api {
            status: 409,
            message,
        } => DockerError::Conflict(message),
        error => error,
    }
}
