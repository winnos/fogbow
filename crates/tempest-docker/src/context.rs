use std::ffi::OsString;
use std::path::PathBuf;

use serde::Deserialize;

use crate::cli::CliEnv;
use crate::{DiscoveryEnv, DockerEnv, DockerError, Endpoint, TlsFiles, existing_sockets};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContextSummary {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "DockerEndpoint", default)]
    pub endpoint: String,
    #[serde(default)]
    pub current: bool,
}

/// Lists Docker CLI contexts for a trusted project.
pub fn contexts(env: &DockerEnv<'_>) -> Result<Vec<ContextSummary>, DockerError> {
    let output = CliEnv::from(env).docker(
        ["context", "ls", "--format", "json"]
            .map(OsString::from)
            .into(),
    )?;
    let output =
        std::str::from_utf8(&output).map_err(|error| DockerError::Decode(error.to_string()))?;
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).map_err(|error| DockerError::Decode(error.to_string()))
        })
        .collect()
}

/// Resolves the explicit host, explicit context, active CLI context or first existing socket.
pub fn default_endpoint(discovery: &DiscoveryEnv<'_>, env: &DockerEnv<'_>) -> Option<Endpoint> {
    discovery
        .docker_host
        .and_then(|host| Endpoint::parse(host).ok())
        .map(|mut endpoint| {
            if let Endpoint::Tcp { tls, .. } = &mut endpoint
                && discovery
                    .docker_tls_verify
                    .is_some_and(|value| !value.is_empty())
            {
                let directory = discovery
                    .docker_cert_path
                    .filter(|path| !path.as_os_str().is_empty())
                    .unwrap_or(env.config_dir);
                *tls = Some(TlsFiles::in_directory(directory));
            }
            endpoint
        })
        .or_else(|| {
            discovery
                .docker_context
                .and_then(|name| Endpoint::context(name).ok())
        })
        .or_else(|| {
            inspect(None, &env.into())
                .ok()
                .and_then(|result| Endpoint::context(&result.name).ok())
        })
        .or_else(|| {
            existing_sockets(discovery)
                .into_iter()
                .next()
                .map(Endpoint::Unix)
        })
}

pub(crate) fn resolve_context(name: &str, cli: &CliEnv) -> Result<Endpoint, DockerError> {
    Endpoint::context(name)?;
    let context = inspect(Some(name), cli)?;
    let docker = context.endpoints.docker;
    if docker.skip_tls_verify {
        return Err(DockerError::Invalid(
            "Docker contexts that skip TLS verification are unsupported".into(),
        ));
    }
    let mut endpoint = Endpoint::parse(&docker.host)?;
    if let Endpoint::Tcp { tls, .. } = &mut endpoint {
        if !context.storage.tls_path.is_absolute() {
            return if context.tls_material.docker.is_empty() {
                Ok(endpoint)
            } else {
                Err(DockerError::Invalid(
                    "Docker context TLS storage path must be absolute".into(),
                ))
            };
        }
        let files = TlsFiles::in_directory(&context.storage.tls_path.join("docker"));
        if !context.tls_material.docker.is_empty()
            || [&files.ca, &files.cert, &files.key]
                .iter()
                .any(|path| path.exists())
        {
            *tls = Some(files);
        }
    }
    Ok(endpoint)
}

fn inspect(name: Option<&str>, cli: &CliEnv) -> Result<InspectedContext, DockerError> {
    let mut args = vec!["context".into(), "inspect".into()];
    args.extend(name.map(OsString::from));
    let output = cli.docker(args)?;
    let [context]: [InspectedContext; 1] =
        serde_json::from_slice(&output).map_err(|error| DockerError::Decode(error.to_string()))?;
    Ok(context)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedContext {
    name: String,
    endpoints: ContextEndpoints,
    #[serde(default)]
    storage: ContextStorage,
    #[serde(rename = "TLSMaterial", default)]
    tls_material: ContextTlsMaterial,
}

#[derive(Deserialize)]
struct ContextEndpoints {
    docker: ContextHost,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ContextHost {
    host: String,
    #[serde(rename = "SkipTLSVerify", default)]
    skip_tls_verify: bool,
}

#[derive(Default, Deserialize)]
struct ContextStorage {
    #[serde(rename = "TLSPath", default)]
    tls_path: PathBuf,
}

#[derive(Default, Deserialize)]
struct ContextTlsMaterial {
    #[serde(default)]
    docker: Vec<String>,
}
