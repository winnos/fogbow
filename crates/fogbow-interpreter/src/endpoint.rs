use url::Url;

use crate::InterpreterError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

impl Endpoint {
    /// Accepts an SSH URL of the form ssh://[USER@]HOST[:PORT].
    pub fn parse(input: &str) -> Result<Self, InterpreterError> {
        let invalid = || InterpreterError::Invalid("invalid SSH host URL".into());
        let (scheme, authority) = input.split_once("://").ok_or_else(invalid)?;
        if scheme != "ssh" || authority.chars().any(char::is_control) {
            return Err(invalid());
        }
        let url = Url::parse(input).map_err(|_| invalid())?;
        let host = url
            .host_str()
            .filter(|host| !host.is_empty())
            .ok_or_else(invalid)?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
            || url.password().is_some()
            || url.port() == Some(0)
            || !valid_host(host)
        {
            return Err(invalid());
        }
        let user = url.username();
        let has_user = authority.contains('@');
        if has_user && !valid_ssh_user(user) {
            return Err(invalid());
        }
        Ok(Self {
            user: has_user.then(|| user.into()),
            host: host.into(),
            port: url.port(),
        })
    }
}

fn valid_host(host: &str) -> bool {
    host.parse::<std::net::Ipv6Addr>().is_ok() || valid_name(host, b".-_")
}

fn valid_ssh_user(user: &str) -> bool {
    user.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn valid_name(name: &str, punctuation: &[u8]) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
}
