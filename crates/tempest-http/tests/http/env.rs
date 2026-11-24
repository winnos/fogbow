use std::{fs, path::Path};

use sha2::{Digest, Sha256};
use tempest_http::{EnvError, Environments};
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    app: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            root: TempDir::new().unwrap(),
            app: TempDir::new().unwrap(),
        }
    }

    fn load(&self) -> Result<Environments, EnvError> {
        Environments::load(self.root.path(), self.app.path())
    }

    fn shared(&self, data: &str) {
        write(&self.root.path().join(".tempest/http-env.json"), data);
    }

    fn private(&self, data: &str) {
        write(self.load().unwrap().private_path(), data);
    }
}

fn write(path: &Path, data: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

#[test]
fn lists_environment_names() {
    let f = Fixture::new();
    f.shared(r#"{"prod": {}, "test": {}}"#);
    f.private(r#"{"personal": {}, "prod": {}}"#);
    assert_eq!(
        f.load().unwrap().names().into_iter().collect::<Vec<_>>(),
        ["personal", "prod", "test"]
    );
}

#[test]
fn private_values_override_shared_ones() {
    let f = Fixture::new();
    f.shared(r#"{"test": {"token": "public", "limit": 12}}"#);
    f.private(r#"{"test": {"token": "private", "enabled": false}}"#);
    let env = f.load().unwrap();
    let token = env.get("test", "token").unwrap();
    assert_eq!(token.value, "private");
    assert!(token.private);
    let limit = env.get("test", "limit").unwrap();
    assert_eq!(limit.value, "12");
    assert!(!limit.private);
    assert_eq!(env.get("test", "enabled").unwrap().value, "false");
}

#[test]
fn rejects_tls_settings_in_the_shared_file() {
    let f = Fixture::new();
    f.shared(r#"{"stage": {"$tls": {"verify": false}}}"#);
    assert!(
        matches!(f.load(), Err(EnvError::SharedTls { environment, .. }) if environment == "stage")
    );
}

#[test]
fn reads_tls_settings_from_the_private_file() {
    let f = Fixture::new();
    f.private(r#"{"test": {"$tls": {"verify": false, "ca": "certs/root.pem", "clientCert": "/tmp/test-client.pem", "clientKey": "client.key"}}}"#);
    let env = f.load().unwrap();
    let tls = env.tls("test");
    assert!(!tls.verify);
    assert_eq!(
        tls.ca.unwrap(),
        env.private_path().with_file_name("certs/root.pem")
    );
    assert_eq!(tls.client_cert.unwrap(), Path::new("/tmp/test-client.pem"));
    assert_eq!(
        tls.client_key.unwrap(),
        env.private_path().with_file_name("client.key")
    );
    assert!(env.get("test", "$tls").is_none());
}

#[test]
fn worktrees_of_one_repository_share_a_private_env() {
    let f = Fixture::new();
    let worktree = TempDir::new().unwrap();
    let git_dir = f.root.path().join(".git/worktrees/secondary");
    write(&git_dir.join("commondir"), "../..\n");
    write(
        &worktree.path().join(".git"),
        &format!("gitdir: {}\n", git_dir.display()),
    );
    let nested = worktree.path().join("src/components");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(
        f.load().unwrap().private_path(),
        Environments::load(&nested, f.app.path())
            .unwrap()
            .private_path()
    );
}

#[test]
fn falls_back_to_the_project_root_outside_a_repository() {
    let f = Fixture::new();
    let root = f.root.path().canonicalize().unwrap();
    let key = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
    assert_eq!(
        f.load().unwrap().private_path(),
        f.app
            .path()
            .join("http")
            .join(key)
            .join("http-env.private.json")
    );
}

#[test]
fn missing_files_yield_an_empty_environment() {
    let env = Fixture::new().load().unwrap();
    assert!(env.names().is_empty());
    assert!(env.get("test", "value").is_none());
    assert!(env.tls("test").verify);
}

#[test]
fn reports_malformed_json_with_the_file_path() {
    let f = Fixture::new();
    f.shared("[");
    assert!(
        matches!(f.load(), Err(EnvError::Json { path, .. }) if path == f.root.path().canonicalize().unwrap().join(".tempest/http-env.json"))
    );
}

#[test]
fn exposes_the_private_env_path() {
    let f = Fixture::new();
    let env = f.load().unwrap();
    assert!(env.private_path().starts_with(f.app.path().join("http")));
    assert_eq!(
        env.private_path().file_name().unwrap(),
        "http-env.private.json"
    );
    assert!(!env.private_path().exists());
}
