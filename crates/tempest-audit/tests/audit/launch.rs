use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::symlink,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use tempest_process::ProcessError;
use tempfile::tempdir;

use crate::{
    AuditError, AuditReport, AuditWarning, PackageManager, Relation, audit, audit_cancellable,
    launch::audit_with_timeout,
    support::{
        BERRY_FINDINGS, BERRY_GRAPH, CLASSIC_FINDINGS, NPM_CLEAN, NPM_ERROR, NPM_FINDINGS,
        NPM_MALFORMED, PNPM_WORKSPACE, Sandbox, quote, reply,
    },
};

const NPM_ARGS: &[&str] = &["audit", "--json"];
const BERRY_ARGS: &[&str] = &["npm", "audit", "--json", "--all", "--recursive"];
const GRAPH_ARGS: &[&str] = &["info", "--all", "--recursive", "--json"];

fn npm_project() -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.manifest(r#"{"dependencies":{"direct":"^1","left":"^1","right":"^1"}}"#);
    sandbox.approve();
    sandbox
}

fn berry_project() -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.manifest(r#"{"name":"app","dependencies":{"direct":"^1","parent":"^1"}}"#);
    fs::write(
        sandbox.root.join("package.json"),
        r#"{"packageManager":"yarn@4.12.0"}"#,
    )
    .unwrap();
    fs::write(sandbox.root.join("yarn.lock"), "").unwrap();
    sandbox.approve();
    sandbox
}

fn stub_berry(sandbox: &Sandbox, graph: &str) {
    sandbox.stub(
        "yarn",
        &format!(
            "case \"$1\" in\nnpm)\n{}\n;;\ninfo)\n{graph}\n;;\n*) exit 91;;\nesac",
            reply(BERRY_FINDINGS, 1),
        ),
    );
}

#[test]
fn runs_npm_in_the_package_directory() {
    let sandbox = npm_project();
    sandbox.stub("npm", &reply(NPM_CLEAN, 0));
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.manager, PackageManager::Npm);
    assert_eq!(report.package_dir, sandbox.package);
    assert!(report.findings.is_empty());
    assert_eq!(sandbox.calls(), [sandbox.call(NPM_ARGS)]);
    assert_eq!(sandbox.children.pids().len(), 1);
}

#[test]
fn accepts_findings_with_exit_code_one() {
    let sandbox = npm_project();
    sandbox.stub("npm", &reply(NPM_FINDINGS, 1));
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.findings.len(), 3);
    assert_eq!(report.findings[0].hits[0].advisory.id, "101");
    assert_eq!(report.unmapped[0].advisory.id, "103");
}

#[test]
fn accepts_the_yarn_classic_severity_exit_mask() {
    let sandbox = Sandbox::new();
    sandbox.approve();
    sandbox.manifest(r#"{"packageManager":"yarn@1.22.22","dependencies":{"parent":"^1"}}"#);
    sandbox.stub("yarn", &reply(CLASSIC_FINDINGS, 8));
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.manager, PackageManager::Yarn);
    assert_eq!(report.manager_version.as_deref(), Some("1.22.22"));
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].hits[0].advisory.id, "401");
    assert_eq!(sandbox.calls(), [sandbox.call(NPM_ARGS)]);
}

#[test]
fn chooses_berry_from_the_declared_version() {
    let sandbox = berry_project();
    stub_berry(&sandbox, &reply(BERRY_GRAPH, 0));
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.manager_version.as_deref(), Some("4.12.0"));
    assert_eq!(report.findings[0].hits[0].advisory.id, "501");
    assert_eq!(
        sandbox.calls(),
        [sandbox.call(BERRY_ARGS), sandbox.call(GRAPH_ARGS)]
    );
}

#[test]
fn probes_the_yarn_version_when_none_is_declared() {
    let sandbox = berry_project();
    fs::remove_file(sandbox.root.join("package.json")).unwrap();
    sandbox.stub(
        "yarn",
        &format!(
            "case \"$1\" in\n--version)\n{}\n;;\nnpm)\n{}\n;;\ninfo)\n{}\n;;\n*) exit 91;;\nesac",
            reply("4.12.0\n", 0),
            reply(BERRY_FINDINGS, 1),
            reply(BERRY_GRAPH, 0),
        ),
    );
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.manager_version.as_deref(), Some("4.12.0"));
    assert_eq!(report.findings.len(), 2);
    assert_eq!(
        sandbox.calls(),
        [
            sandbox.call(&["--version"]),
            sandbox.call(BERRY_ARGS),
            sandbox.call(GRAPH_ARGS),
        ]
    );
}

#[test]
fn runs_the_graph_query_once_for_berry() {
    let sandbox = berry_project();
    stub_berry(&sandbox, &reply(BERRY_GRAPH, 0));
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.unmapped.len(), 1);
    assert_eq!(
        report.findings[1].hits[0].relation,
        Some(Relation::Transitive {
            path: vec!["parent".into(), "leaf-parent".into(), "nested".into()],
        })
    );
    assert_eq!(
        sandbox.calls(),
        [sandbox.call(BERRY_ARGS), sandbox.call(GRAPH_ARGS)]
    );
    assert_eq!(sandbox.children.pids().len(), 2);
}

#[test]
fn degrades_to_unmapped_when_the_graph_query_fails() {
    let sandbox = berry_project();
    // Even valid graph bytes are unavailable if the graph subprocess fails.
    stub_berry(&sandbox, &reply(BERRY_GRAPH, 2));
    let report = audit(sandbox.request()).unwrap();
    assert!(report.findings.is_empty());
    let ids: Vec<_> = report
        .unmapped
        .iter()
        .map(|hit| hit.advisory.id.as_str())
        .collect();
    assert_eq!(ids, ["501", "502", "503"]);
    assert!(report.warnings.contains(&AuditWarning::GraphUnavailable));
    assert_eq!(
        sandbox.calls(),
        [sandbox.call(BERRY_ARGS), sandbox.call(GRAPH_ARGS)]
    );
}

#[test]
fn maps_the_pnpm_importer_relative_to_the_workspace_lockfile() {
    let sandbox = Sandbox::new();
    sandbox.approve();
    sandbox.manifest(r#"{"dependencies":{"parent":"^1"}}"#);
    fs::write(sandbox.root.join("pnpm-lock.yaml"), "").unwrap();
    sandbox.stub("pnpm", &reply(PNPM_WORKSPACE, 1));
    let report = audit(sandbox.request()).unwrap();
    assert_eq!(report.manager, PackageManager::Pnpm);
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].hits[0].advisory.id, "304");
    assert_eq!(report.unmapped.len(), 2);
    assert_eq!(sandbox.calls(), [sandbox.call(NPM_ARGS)]);
}

#[test]
fn reports_a_missing_lockfile() {
    let sandbox = npm_project();
    sandbox.stub("npm", &reply(NPM_ERROR, 1));
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::NoLockfile { summary }) if summary.contains("existing lockfile")
    ));
}

#[test]
fn reports_malformed_output_as_a_manager_error() {
    let sandbox = npm_project();
    sandbox.stub(
        "npm",
        &format!(
            "printf '%s' 'audit failed' >&2\n{}",
            reply(NPM_MALFORMED, 3)
        ),
    );
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::Manager { code: Some(3), summary, stderr })
            if summary.contains("EOF") && stderr == "audit failed"
    ));
    sandbox.stub("npm", &reply(NPM_MALFORMED, 0));
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::InvalidOutput { summary }) if summary.contains("EOF")
    ));
}

#[test]
fn refuses_an_untrusted_root() {
    let sandbox = Sandbox::new();
    sandbox.manifest("{}");
    sandbox.stub("npm", &reply(NPM_CLEAN, 0));
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::Untrusted)
    ));
    assert!(sandbox.calls().is_empty());
    assert!(sandbox.children.pids().is_empty());
}

#[test]
fn refuses_after_trust_is_revoked() {
    let sandbox = berry_project();
    let approval = quote(sandbox.trust.join("trust.json").to_str().unwrap());
    sandbox.stub("yarn", &format!(
        "case \"$1\" in\nnpm)\nprintf '[]' > {approval}\n{}\n;;\ninfo)\n{}\n;;\n*) exit 91;;\nesac",
        reply(BERRY_FINDINGS, 1),
        reply(BERRY_GRAPH, 0),
    ));
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::Untrusted)
    ));
    assert_eq!(sandbox.calls(), [sandbox.call(BERRY_ARGS)]);
}

#[test]
fn reloads_trust_between_the_version_probe_and_the_audit() {
    let sandbox = berry_project();
    fs::remove_file(sandbox.root.join("package.json")).unwrap();
    let approval = quote(sandbox.trust.join("trust.json").to_str().unwrap());
    sandbox.stub(
        "yarn",
        &format!(
            "case \"$1\" in\n--version)\nprintf '[]' > {approval}\n{}\n;;\n*) exit 91;;\nesac",
            reply("4.12.0\n", 0),
        ),
    );
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::Untrusted)
    ));
    assert_eq!(sandbox.calls(), [sandbox.call(&["--version"])]);
}

#[test]
fn refuses_a_package_directory_outside_the_root() {
    let sandbox = npm_project();
    let outside = tempdir().unwrap();
    fs::write(outside.path().join("package.json"), "{}").unwrap();
    sandbox.stub("npm", &reply(NPM_CLEAN, 0));
    let mut request = sandbox.request();
    request.package_dir = outside.path();
    assert!(matches!(
        audit(request),
        Err(AuditError::PackageDirectoryOutsideRoot)
    ));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn refuses_a_package_directory_symlinked_out_of_the_root() {
    let sandbox = npm_project();
    let outside = tempdir().unwrap();
    fs::write(outside.path().join("package.json"), "{}").unwrap();
    let link = sandbox.root.join("packages/link");
    symlink(outside.path(), &link).unwrap();
    sandbox.stub("npm", &reply(NPM_CLEAN, 0));
    let mut request = sandbox.request();
    request.package_dir = &link;
    assert!(matches!(
        audit(request),
        Err(AuditError::PackageDirectoryOutsideRoot)
    ));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn reports_a_missing_binary() {
    let sandbox = npm_project();
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::ManagerNotFound(PackageManager::Npm))
    ));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn rejects_bun() {
    let sandbox = npm_project();
    sandbox.manifest(r#"{"packageManager":"bun@1.3.0"}"#);
    sandbox.stub("bun", &reply("", 0));
    assert!(matches!(
        audit(sandbox.request()),
        Err(AuditError::UnsupportedManager(PackageManager::Bun))
    ));
    assert!(sandbox.calls().is_empty());
}

#[test]
fn timeout_kills_the_package_manager_and_its_descendant() {
    let sandbox = npm_project();
    let marker = quote(sandbox.children.marker.to_str().unwrap());
    let hang = sandbox.package.join("hang");
    let trigger = quote(hang.to_str().unwrap());
    sandbox.stub(
        "npm",
        &format!(
            "if [ ! -f {trigger} ]; then\n{}\nfi\ntrap 'wait; exit 0' TERM\n/bin/sleep 60 &\nprintf '%s\\n' \"$!\" >> {marker}\nwait",
            reply(NPM_CLEAN, 0),
        ),
    );
    // macOS can spend several seconds authorizing a freshly written script
    // on its first invocation. Warm this exact executable before timing it.
    audit(sandbox.request()).unwrap();
    sandbox.children.assert_gone();
    fs::write(hang, "").unwrap();
    let result: Result<AuditReport, _> =
        audit_with_timeout(sandbox.request(), Duration::from_secs(3));
    assert_eq!(sandbox.children.pids().len(), 3, "audit result: {result:?}");
    sandbox.children.assert_gone();
    assert!(matches!(
        result,
        Err(AuditError::Process(ProcessError::TimedOut))
    ));
}

#[test]
fn a_missing_package_manifest_fails_before_any_manager_runs() {
    let sandbox = Sandbox::new();
    sandbox.approve();
    sandbox.stub("npm", &reply(NPM_FINDINGS, 1));
    let result = audit(sandbox.request());
    assert!(
        matches!(&result, Err(AuditError::Manifest(crate::ManifestError::Io(error))) if error.kind() == std::io::ErrorKind::NotFound),
        "{result:?}"
    );
    assert!(sandbox.calls().is_empty());
    assert!(sandbox.children.pids().is_empty());
}

#[test]
fn a_cancelled_audit_stops_its_process_group() {
    let sandbox = npm_project();
    let marker = quote(sandbox.children.marker.to_str().unwrap());
    sandbox.stub(
        "npm",
        &format!(
            "trap 'wait; exit 0' TERM\n/bin/sleep 60 &\nprintf '%s\\n' \"$!\" >> {marker}\nwait"
        ),
    );
    let cancelled = AtomicBool::new(false);
    let request = sandbox.request();
    let result = thread::scope(|scope| {
        let cancelled = &cancelled;
        let worker = scope.spawn(move || audit_cancellable(request, cancelled));
        let deadline = Instant::now() + Duration::from_secs(10);
        while sandbox.children.pids().len() < 2 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        cancelled.store(true, Ordering::Release);
        worker.join().unwrap()
    });
    assert_eq!(sandbox.children.pids().len(), 2, "audit result: {result:?}");
    sandbox.children.assert_gone();
    assert!(matches!(
        result,
        Err(AuditError::Process(ProcessError::Io(error))) if error.kind() == ErrorKind::Interrupted
    ));
}

#[test]
fn audit_cancellable_matches_audit_for_the_npm_fixture() {
    let sandbox = npm_project();
    sandbox.stub("npm", &reply(NPM_FINDINGS, 1));
    let original = audit(sandbox.request()).unwrap();
    let cancellable = audit_cancellable(sandbox.request(), &AtomicBool::new(false)).unwrap();
    assert_eq!(cancellable, original);
    assert_eq!(
        sandbox.calls(),
        [sandbox.call(NPM_ARGS), sandbox.call(NPM_ARGS)]
    );
}
