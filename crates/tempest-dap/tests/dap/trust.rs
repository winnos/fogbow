use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use tempest_dap::{
    AttachConfig, DEFAULT_ATTACH_PORT, JsDebug, LaunchConfig, LaunchTarget, Session, SessionError,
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
                target: LaunchTarget::Program(program),
                args: &[],
                cwd: self.files.path(),
                stop_on_entry: false,
                path_env: self.support.path().as_os_str(),
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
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
            exception_filters: Vec::new(),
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
            target: LaunchTarget::Program(&program),
            args: &[],
            cwd: project.files.path(),
            stop_on_entry: false,
            path_env: empty_bin.path().as_os_str(),
            breakpoints: Vec::new(),
            exception_filters: Vec::new(),
        },
        &trust,
    );
    assert!(matches!(result, Err(SessionError::NodeNotFound)));
}

struct MarkerNode {
    bin: tempfile::TempDir,
    marker: std::path::PathBuf,
}

impl MarkerNode {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let marker = bin.path().join("node-ran");
        let node = bin.path().join("node");
        fs::write(
            &node,
            format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        Self { bin, marker }
    }

    fn path_env(&self) -> &OsStr {
        self.bin.path().as_os_str()
    }

    fn ran(&self) -> bool {
        self.marker.exists()
    }
}

impl Project {
    fn launch_with_node(&self, node: &MarkerNode, trust: &TrustStore) -> Result<(), SessionError> {
        let program = self.files.path().join("app.js");
        Session::launch(
            &self.js_debug,
            LaunchConfig {
                project_root: self.files.path(),
                target: LaunchTarget::Program(&program),
                args: &[],
                cwd: self.files.path(),
                stop_on_entry: false,
                path_env: node.path_env(),
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
            },
            trust,
        )
        .map(drop)
    }

    fn attach_with_node(&self, node: &MarkerNode, trust: &TrustStore) -> Result<(), SessionError> {
        Session::attach(
            &self.js_debug,
            AttachConfig {
                project_root: self.files.path(),
                host: "127.0.0.1",
                port: DEFAULT_ATTACH_PORT,
                path_env: node.path_env(),
                breakpoints: Vec::new(),
                exception_filters: Vec::new(),
            },
            trust,
        )
        .map(drop)
    }
}

#[test]
fn a_trusted_launch_and_attach_do_spawn_node_from_the_supplied_path() {
    let project = Project::new();
    let trust = project.trust();
    for start in [Project::launch_with_node, Project::attach_with_node] {
        let node = MarkerNode::new();
        assert!(matches!(
            start(&project, &node, &trust),
            Err(SessionError::Adapter(_))
        ));
        assert!(node.ran());
    }
}

#[test]
fn untrusted_launch_and_attach_never_spawn_node() {
    let project = Project::new();
    let trust = TrustStore::load(project.support.path());
    for start in [Project::launch_with_node, Project::attach_with_node] {
        let node = MarkerNode::new();
        assert!(matches!(
            start(&project, &node, &trust),
            Err(SessionError::Untrusted)
        ));
        assert!(!node.ran());
    }
}

#[test]
fn revoked_launch_and_attach_never_spawn_node_while_a_stale_store_still_approves() {
    let project = Project::new();
    let trust = project.trust();
    fs::write(project.support.path().join("trust.json"), "[]").unwrap();
    assert!(trust.is_trusted(project.files.path()));
    for start in [Project::launch_with_node, Project::attach_with_node] {
        let node = MarkerNode::new();
        assert!(matches!(
            start(&project, &node, &trust),
            Err(SessionError::Untrusted)
        ));
        assert!(!node.ran());
    }
}
