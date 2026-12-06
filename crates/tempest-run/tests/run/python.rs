use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::Duration,
};
use tempest_process::{Event, ExitStatus};
use tempest_project::TrustStore;
use tempest_run::{
    CONFIG_PATH, PythonEntry, PythonLauncher, PythonRun, Target, load_configurations, run_python,
};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    bin: PathBuf,
    trust: TrustStore,
}

impl Fixture {
    fn new(trusted: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let root = parent.join("project");
        let bin = root.join(".venv/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(root.join("-app.py"), "").unwrap();
        let fake = parent.join("launcher");
        fs::write(&fake, "#!/bin/sh\nprintf '<%s>\\n' \"$0\" \"$@\"\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(&fake, bin.join("python")).unwrap();
        symlink(&fake, bin.join("uv")).unwrap();
        let mut trust = TrustStore::load(parent.join("support"));
        if trusted {
            trust.trust(&root).unwrap();
        }
        Self {
            _temp: temp,
            root,
            bin,
            trust,
        }
    }

    fn configuration(&self, entry: PythonEntry, launcher: PythonLauncher) -> PythonRun {
        PythonRun {
            entry,
            launcher,
            args: vec!["two words".into(), "; echo nope".into(), "".into()],
            cwd: self.root.clone(),
            interpreter: Some(self.bin.join("python")),
        }
    }

    fn output(&self, run: &PythonRun, root: &Path) -> String {
        let process = run_python(run, root, self.bin.as_os_str(), &[], &self.trust).unwrap();
        let mut bytes = Vec::new();
        loop {
            match process
                .events()
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
            {
                Event::Stdout(chunk) | Event::Stderr(chunk) => bytes.extend(chunk),
                Event::Exited(status) => {
                    assert_eq!(status, ExitStatus::Code(0));
                    return String::from_utf8(bytes).unwrap();
                }
            }
        }
    }
}

#[test]
fn arguments_reach_the_process_unsplit() {
    let f = Fixture::new(true);
    let script = f.root.join("-app.py");
    let run = f.configuration(
        PythonEntry::Script(script.clone()),
        PythonLauncher::Interpreter,
    );
    let alias = f.root.with_file_name("project-link");
    symlink(&f.root, &alias).unwrap();
    assert_eq!(
        f.output(&run, &alias),
        format!(
            "<{}>\n<{}>\n<two words>\n<; echo nope>\n<>\n",
            f.bin.join("python").display(),
            alias.join("-app.py").display()
        )
    );
}

#[test]
fn the_uv_launcher_builds_uv_run() {
    let f = Fixture::new(true);
    let prefix = format!("<{}>\n<run>\n", f.bin.join("uv").display());
    let script = f.root.join("-app.py");
    for (entry, expected) in [
        (
            PythonEntry::Module("app.main".into()),
            "<-m>\n<app.main>\n".to_owned(),
        ),
        (
            PythonEntry::Script(script.clone()),
            format!("<{}>\n", script.display()),
        ),
    ] {
        let mut run = f.configuration(entry, PythonLauncher::Uv);
        run.interpreter = None;
        assert_eq!(
            f.output(&run, &f.root),
            format!("{prefix}{expected}<two words>\n<; echo nope>\n<>\n")
        );
    }
}

#[test]
fn an_untrusted_project_is_refused() {
    let f = Fixture::new(false);
    let run = f.configuration(
        PythonEntry::Module("app.main".into()),
        PythonLauncher::Interpreter,
    );
    assert_eq!(
        run_python(&run, &f.root, f.bin.as_os_str(), &[], &f.trust)
            .err()
            .as_deref(),
        Some("Project is not trusted")
    );
}

#[test]
fn a_script_link_replaced_after_load_cannot_escape_the_project() {
    let f = Fixture::new(true);
    let script = f.root.join("-app.py");
    let run = f.configuration(
        PythonEntry::Script(script.clone()),
        PythonLauncher::Interpreter,
    );
    fs::remove_file(&script).unwrap();
    symlink(f.root.with_file_name("launcher"), &script).unwrap();
    assert_eq!(
        run_python(&run, &f.root, f.bin.as_os_str(), &[], &f.trust)
            .err()
            .as_deref(),
        Some("Invalid Python 'script'")
    );
}

#[test]
fn a_script_launch_keeps_the_opened_root_spelling() {
    let f = Fixture::new(true);
    let alias = f.root.with_file_name("project-link");
    symlink(&f.root, &alias).unwrap();
    let config = f.root.join(CONFIG_PATH);
    fs::create_dir(config.parent().unwrap()).unwrap();
    fs::write(
        config,
        r#"{"configurations":[{"name":"App","type":"python","script":"-app.py","args":[],"cwd":".","launcher":"interpreter"}]}"#,
    )
    .unwrap();
    let Target::Python(mut run) = load_configurations(&alias).unwrap().remove(0).target else {
        panic!("expected a Python run configuration");
    };
    run.interpreter = Some(f.bin.join("python"));
    let output = f.output(&run, &alias);
    assert_eq!(
        output.lines().nth(1).unwrap(),
        format!("<{}>", alias.join("-app.py").display())
    );
}
