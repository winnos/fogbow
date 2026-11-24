use std::time::Duration;

use hyper::Method;
use serde::Deserialize;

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
        let (suffix, seconds) = match grace_seconds {
            Some(seconds) => (format!("/{action}?t={seconds}"), seconds),
            None => (format!("/{action}"), self.stop_timeout(container)?),
        };
        let mut deadline = DEADLINE + Duration::from_secs(seconds.into());
        if action == "restart" {
            deadline += DEADLINE;
        }
        self.container_action(Method::POST, container, &suffix, deadline)
    }

    fn stop_timeout(&self, container: &str) -> Result<u32, DockerError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Inspect {
            config: Config,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Config {
            stop_timeout: Option<i32>,
        }

        validate_container(container)?;
        let inspect: Inspect = self
            .get_json(&format!("/containers/{container}/json"))
            .map_err(container_error)?;
        Ok(inspect
            .config
            .stop_timeout
            .and_then(|seconds| u32::try_from(seconds).ok())
            .unwrap_or(10))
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
            Err(container_error(api_error(&response)))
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

pub(crate) fn container_error(error: DockerError) -> DockerError {
    match error {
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
