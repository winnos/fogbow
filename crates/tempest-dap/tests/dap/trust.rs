use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use tempest_dap::{
    AttachConfig, DEFAULT_ATTACH_PORT, JsDebug, LaunchConfig, Session, SessionError,
};
use tempest_project::TrustStore;

struct Project {
    files: tempfile::TempDir,
    support: tempfile::TempDir,
    js_debug: JsDebug,
}

impl Project {
    fn new() -> Self {
        let files = tempfile::tempdir().unwrap();
        fs::write(files.path().join("app.js"), "").unwrap();
        let support = tempfile::tempdir().unwrap();
        let directory = support.path().join("js-debug");
        let server = directory.join("src/dapDebugServer.js");
        fs::create_dir_all(server.parent().unwrap()).unwrap();
        fs::write(&server, "").unwrap();
        Self {
            files,
            support,
            js_debug: JsDebug { directory, server },
        }
    }

    fn trust(&self) -> TrustStore {
        let mut trust = TrustStore::load(self.support.path());
        trust.trust(self.files.path()).unwrap();
        trust
    }

    fn launch(&self, program: &Path, trust: &TrustStore) -> SessionError {
        match Session::launch(
            &self.js_debug,
            LaunchConfig {
                project_root: self.files.path(),
                program,
                args: &[],
                cwd: self.files.path(),
                stop_on_entry: false,
                path_env: self.support.path().as_os_str(),
                breakpoints: Vec::new(),
            },
            trust,
        ) {
            Ok(_) => panic!("expected launch to be refused"),
            Err(error) => error,
        }
    }
}

#[test]
fn launch_refuses_an_untrusted_project() {
    let project = Project::new();
    let trust = TrustStore::load(project.support.path());
    assert!(matches!(
        project.launch(&project.files.path().join("app.js"), &trust),
        SessionError::Untrusted
    ));
}

#[test]
fn launch_refuses_after_revocation_while_a_stale_store_still_approves() {
    let project = Project::new();
    let trust = project.trust();
    fs::write(project.support.path().join("trust.json"), "[]").unwrap();
    assert!(trust.is_trusted(project.files.path()));
    assert!(matches!(
        project.launch(&project.files.path().join("app.js"), &trust),
        SessionError::Untrusted
    ));
}

#[test]
fn attach_refuses_an_untrusted_project() {
    let project = Project::new();
    let trust = TrustStore::load(project.support.path());
    let result = Session::attach(
        &project.js_debug,
        AttachConfig {
            project_root: project.files.path(),
            host: "127.0.0.1",
            port: DEFAULT_ATTACH_PORT,
            path_env: OsStr::new(""),
            breakpoints: Vec::new(),
        },
        &trust,
    );
    assert!(matches!(result, Err(SessionError::Untrusted)));
}

#[test]
fn launch_refuses_a_program_outside_the_project() {
    let project = Project::new();
    let trust = project.trust();
    assert!(matches!(project.launch(&project.js_debug.server, &trust),
        SessionError::Adapter(message) if message == "Program is outside the project"));
}

#[test]
fn launch_reports_node_missing_from_the_supplied_path() {
    let project = Project::new();
    let trust = project.trust();
    let empty_bin = tempfile::tempdir().unwrap();
    let program = project.files.path().join("app.js");
    let result = Session::launch(
        &project.js_debug,
        LaunchConfig {
            project_root: project.files.path(),
            program: &program,
            args: &[],
            cwd: project.files.path(),
            stop_on_entry: false,
            path_env: empty_bin.path().as_os_str(),
            breakpoints: Vec::new(),
        },
        &trust,
    );
    assert!(matches!(result, Err(SessionError::NodeNotFound)));
}
