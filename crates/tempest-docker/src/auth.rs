use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::net::IpAddr;
use std::{fs, io};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE},
};
use hyper::header::HeaderValue;
use serde::{Deserialize, Serialize};

use crate::cli::CliEnv;
use crate::model::null_as_default;
use crate::{DockerError, Endpoint};

pub(crate) const DOCKER_HUB: &str = "https://index.docker.io/v1/";

#[derive(Clone)]
pub(crate) struct Credentialed;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default, deserialize_with = "null_as_default")]
    auths: BTreeMap<String, AuthEntry>,
    #[serde(default, deserialize_with = "null_as_default")]
    cred_helpers: BTreeMap<String, String>,
    creds_store: Option<String>,
}

#[derive(Deserialize)]
struct AuthEntry {
    auth: Option<String>,
}

#[derive(Deserialize)]
struct Credentials {
    #[serde(rename = "Username")]
    username: String,
    #[serde(rename = "Secret")]
    password: String,
}

impl Config {
    fn load(cli: &CliEnv) -> Result<Self, DockerError> {
        match fs::read(cli.config_dir.join("config.json")) {
            Ok(data) => serde_json::from_slice(&data)
                .map_err(|_| DockerError::Decode("invalid Docker credential configuration".into())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(DockerError::Io(error)),
        }
    }

    fn credential(&self, cli: &CliEnv, registry: &str) -> Result<Option<Credentials>, DockerError> {
        let helper = self
            .cred_helpers
            .get(registry)
            .or(self.creds_store.as_ref())
            .filter(|helper| !helper.is_empty());
        if let Some(helper) = helper {
            return get_from_helper(cli, helper, registry);
        }
        let Some(auth) = self
            .auths
            .get(registry)
            .or_else(|| {
                self.auths
                    .iter()
                    .find(|(key, _)| auths_registry(key) == registry)
                    .map(|(_, entry)| entry)
            })
            .and_then(|entry| entry.auth.as_deref())
            .filter(|auth| !auth.is_empty())
        else {
            return Ok(None);
        };
        let invalid = || DockerError::Decode("invalid Docker auths credential".into());
        let decoded = STANDARD.decode(auth).map_err(|_| invalid())?;
        let decoded = std::str::from_utf8(&decoded).map_err(|_| invalid())?;
        let (username, password) = decoded.split_once(':').ok_or_else(invalid)?;
        Ok(Some(Credentials {
            username: username.into(),
            password: password.into(),
        }))
    }
}

fn auths_registry(key: &str) -> &str {
    let address = key.split_once("://").map_or(key, |(_, address)| address);
    let host = address.split_once('/').map_or(address, |(host, _)| host);
    match host {
        "index.docker.io" => DOCKER_HUB,
        _ => host,
    }
}

fn get_from_helper(
    cli: &CliEnv,
    helper: &str,
    registry: &str,
) -> Result<Option<Credentials>, DockerError> {
    if helper.is_empty()
        || !helper
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        return Err(DockerError::Invalid(
            "invalid Docker credential helper name".into(),
        ));
    }
    let tool = format!("docker-credential-{helper}");
    let spec = cli.make_spec(OsStr::new(&tool), vec!["get".into()])?;
    let output = cli.collect(&spec, format!("{registry}\n").as_bytes())?;
    if output.code != Some(0) {
        let missing = |bytes: &[u8]| {
            std::str::from_utf8(bytes)
                .is_ok_and(|text| text.trim() == "credentials not found in native keychain")
        };
        if missing(&output.stdout) || missing(&output.stderr) {
            return Ok(None);
        }
        return Err(DockerError::Cli {
            code: output.code,
            stderr: "Docker credential helper failed".into(),
        });
    }
    serde_json::from_slice(&output.stdout)
        .map(Some)
        .map_err(|_| DockerError::Decode("invalid Docker credential helper response".into()))
}

pub(crate) fn registry_auth(
    cli: &CliEnv,
    endpoint: &Endpoint,
    server: &str,
) -> Result<(HeaderValue, Option<Redaction>), DockerError> {
    #[derive(Serialize)]
    struct Auth<'a> {
        username: &'a str,
        password: &'a str,
        serveraddress: &'a str,
    }

    let credentials = Config::load(cli)?
        .credential(cli, server)?
        .filter(|value| !value.username.is_empty() || !value.password.is_empty());
    let Some(credentials) = credentials else {
        return Ok((HeaderValue::from_static("e30="), None));
    };
    require_safe_endpoint(endpoint)?;
    let payload = Auth {
        username: &credentials.username,
        password: &credentials.password,
        serveraddress: server,
    };
    let encoded =
        URL_SAFE
            .encode(serde_json::to_vec(&payload).map_err(|_| {
                DockerError::Decode("could not encode Docker registry auth".into())
            })?);
    let mut value = HeaderValue::from_str(&encoded)
        .map_err(|_| DockerError::Invalid("could not set Docker registry auth header".into()))?;
    value.set_sensitive(true);
    let redaction = Redaction {
        password: credentials.password,
        header: encoded,
    };
    Ok((value, Some(redaction)))
}

fn require_safe_endpoint(endpoint: &Endpoint) -> Result<(), DockerError> {
    if let Endpoint::Tcp {
        host, tls: None, ..
    } = endpoint
        && !host.eq_ignore_ascii_case("localhost")
        && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    {
        return Err(insecure_daemon());
    }
    Ok(())
}

pub(crate) fn insecure_daemon() -> DockerError {
    DockerError::Invalid(
        "cannot send Docker registry credentials over unencrypted TCP to a non-loopback daemon"
            .into(),
    )
}

pub(crate) struct Redaction {
    password: String,
    header: String,
}

impl Redaction {
    pub(crate) fn text(&self, mut text: String) -> String {
        for secret in [&self.password, &self.header] {
            if !secret.is_empty() && text.contains(secret) {
                text = text.replace(secret, "[redacted]");
            }
        }
        text
    }

    pub(crate) fn error(&self, error: DockerError, operation: &str) -> DockerError {
        // A daemon, registry or tunnel can reflect authenticated request bytes in diagnostics.
        match error {
            DockerError::Api { status, .. } => DockerError::Api {
                status,
                message: format!("Docker daemon rejected authenticated {operation}"),
            },
            DockerError::ImageProgress(_) => {
                DockerError::ImageProgress(format!("authenticated {operation} failed"))
            }
            DockerError::Decode(_) => {
                DockerError::Decode(format!("invalid authenticated {operation} response"))
            }
            DockerError::Cli { code, .. } => DockerError::Cli {
                code,
                stderr: format!("Docker SSH tunnel failed during authenticated {operation}"),
            },
            DockerError::TunnelTimeout { .. } => DockerError::TunnelTimeout {
                stderr: format!("authenticated {operation}"),
            },
            DockerError::Connect(error) => DockerError::Connect(io::Error::new(
                error.kind(),
                format!("authenticated {operation} connection failed"),
            )),
            error => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_to_send_credentials_over_plain_remote_tcp() {
        let remote = Endpoint::parse("tcp://engine.example.invalid:2375").unwrap();
        assert!(
            matches!(require_safe_endpoint(&remote), Err(DockerError::Invalid(message)) if message == insecure_daemon().to_string())
        );
        for host in ["127.0.0.1", "[::1]", "localhost"] {
            require_safe_endpoint(&Endpoint::parse(&format!("tcp://{host}")).unwrap()).unwrap();
        }
    }
}
