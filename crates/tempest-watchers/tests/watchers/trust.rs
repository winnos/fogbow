use super::*;
use tempest_watchers::{WatchersError, load_rules};

fn assert_refused(root: &Path, trust: &TrustStore) {
    let path_env = OsStr::new("/bin");
    assert!(matches!(
        load_rules(root, trust),
        Err(WatchersError::Untrusted)
    ));
    assert!(matches!(
        Watchers::start(root, trust, path_env),
        Err(WatchersError::Untrusted)
    ));
    let (_tx, rx) = mpsc::channel();
    assert!(matches!(
        Watchers::with_events(root, trust, path_env, rx),
        Err(WatchersError::Untrusted)
    ));
}

#[test]
fn untrusted_root_refuses_load_and_start() {
    let project = Project::untrusted();
    project.rule("");
    assert_refused(&project.root, &project.trust);
}

#[test]
fn untrusted_root_is_refused_before_the_config_is_read() {
    let project = Project::untrusted();
    fs::write(project.config(), "not valid JSONC").unwrap();
    assert_refused(&project.root, &project.trust);
}

#[test]
fn revoked_trust_is_refused_before_the_config_is_read() {
    let project = Project::new();
    fs::write(project.config(), "not valid JSONC").unwrap();
    fs::write(project.trust.directory().join("trust.json"), "[]").unwrap();
    assert!(project.trust.is_trusted(&project.root));
    assert_refused(&project.root, &project.trust);
}

#[test]
fn trust_removed_before_a_run_refuses_it_without_disabling() {
    let mut project = Project::new();
    project.rule("");
    project.tool("printf ran > marker");
    project.file("check.ts", "");
    let (watchers, tx) = project.watch();
    let trust_path = project.trust.directory().join("trust.json");
    fs::write(trust_path, "[]").unwrap();
    changes(&tx, &["check.ts"]);
    assert!(matches!(receive(&watchers), WatcherEvent::Refused { rule } if rule == "check"));
    assert!(watchers.disabled().is_empty());
    assert!(!project.root.join("marker").exists());
    project.trust.trust(&project.root).unwrap();
    changes(&tx, &["check.ts"]);
    successful_run(&watchers);
    assert_eq!(
        fs::read_to_string(project.root.join("marker")).unwrap(),
        "ran"
    );
}

#[test]
fn nested_package_directory_does_not_inherit_trust() {
    let project = Project::new();
    project.file("packages/child/package.json", "{}");
    project.file("packages/child/.tempest/watchers.json", "{}");
    assert_refused(&project.root.join("packages/child"), &project.trust);
}
