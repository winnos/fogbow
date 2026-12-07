use std::{
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        OnceLock,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    time::Duration,
};

use fogbow_process::{ExitStatus, Stream};
use fogbow_project::{ChangeKind, ProjectChange, ProjectEvent, TrustStore};
use fogbow_watchers::{Problem, WatcherEvent, Watchers};

#[path = "watchers/config.rs"]
mod config;
#[path = "watchers/disable.rs"]
mod disable;
#[path = "watchers/filter.rs"]
mod filter;
#[path = "watchers/macros.rs"]
mod macros;
#[path = "watchers/run.rs"]
mod run;
#[path = "watchers/trust.rs"]
mod trust;
#[path = "watchers/write.rs"]
mod write;

const DEADLINE: Duration = Duration::from_secs(5);
const FILTER: &str = "$FILE_PATH$:$LINE$:$COLUMN$: $MESSAGE$";

struct Project {
    _dir: tempfile::TempDir,
    root: PathBuf,
    trust: TrustStore,
}

impl Project {
    fn new() -> Self {
        let mut project = Self::untrusted();
        project.trust.trust(&project.root).unwrap();
        project
    }

    fn untrusted() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("project");
        fs::create_dir_all(root.join(".fogbow")).unwrap();
        let trust = TrustStore::load(base.join("state"));
        Self {
            _dir: dir,
            root,
            trust,
        }
    }

    fn config(&self) -> PathBuf {
        self.root.join(".fogbow/watchers.json")
    }

    fn rules(&self, entries: &str) {
        fs::write(self.config(), format!(r#"{{"watchers":[{entries}]}}"#)).unwrap();
    }

    fn rule(&self, fields: &str) {
        self.rules(&rule("check", "tool", fields));
    }

    fn file(&self, path: &str, contents: &str) -> PathBuf {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn tool(&self, script: &str) {
        self.file("bin/tool.sh", &format!("{script}\n"));
        symlink(tool_wrapper(), self.root.join("bin/tool")).unwrap();
    }

    fn path_env(&self) -> PathBuf {
        self.root.join("bin")
    }

    fn watch(&self) -> (Watchers, Sender<ProjectEvent>) {
        let (tx, rx) = mpsc::channel();
        let watchers =
            Watchers::with_events(&self.root, &self.trust, self.path_env().as_os_str(), rx)
                .unwrap();
        (watchers, tx)
    }
}

fn tool_wrapper() -> PathBuf {
    static WRAPPER_DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = WRAPPER_DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("tool");
        fs::write(
            &wrapper,
            "#!/bin/sh\nexec /bin/sh \"$(/usr/bin/dirname \"$0\")/tool.sh\" \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        // Warm the executable before any watcher starts waiting for its output.
        fs::write(dir.path().join("tool.sh"), "exit 0\n").unwrap();
        assert!(Command::new(wrapper).status().unwrap().success());
        dir
    });
    dir.path().join("tool")
}

fn rule(name: &str, program: &str, fields: &str) -> String {
    format!(r#"{{"name":"{name}","program":"{program}","files":["**/*.ts"],{fields}}}"#)
}

fn filter(template: &str) -> String {
    format!(r#""output_filter":"{template}","#)
}

fn changes(tx: &Sender<ProjectEvent>, paths: &[&str]) {
    send_changes(tx, ChangeKind::Changed, paths);
}

fn send_changes(tx: &Sender<ProjectEvent>, kind: ChangeKind, paths: &[&str]) {
    tx.send(ProjectEvent::Changes(
        paths
            .iter()
            .map(|path| ProjectChange {
                path: PathBuf::from(path),
                kind,
            })
            .collect(),
    ))
    .unwrap();
}

fn receive(watchers: &Watchers) -> WatcherEvent {
    watchers.events().recv_timeout(DEADLINE).unwrap()
}

fn started(watchers: &Watchers) -> Option<PathBuf> {
    match receive(watchers) {
        WatcherEvent::Started { rule, file, .. } if rule == "check" => file,
        other => panic!("expected check to start, got {other:?}"),
    }
}

fn finished(watchers: &Watchers) -> (Option<ExitStatus>, Vec<Problem>) {
    loop {
        match receive(watchers) {
            WatcherEvent::Output { rule, .. } if rule == "check" => {}
            WatcherEvent::Finished {
                rule,
                status,
                problems,
            } if rule == "check" => {
                return (status, problems);
            }
            other => panic!("expected check to finish, got {other:?}"),
        }
    }
}

fn stdout(watchers: &Watchers) -> String {
    let mut output = Vec::new();
    loop {
        match receive(watchers) {
            WatcherEvent::Output {
                rule,
                stream: Stream::Stdout,
                bytes,
            } if rule == "check" => {
                output.extend(bytes);
            }
            WatcherEvent::Finished {
                rule,
                status: Some(ExitStatus::Code(0)),
                problems,
            } if rule == "check" && problems.is_empty() => {
                return String::from_utf8(output).unwrap();
            }
            other => panic!("expected stdout or success, got {other:?}"),
        }
    }
}

fn assert_quiet(watchers: &Watchers) {
    let event = watchers.events().recv_timeout(Duration::from_millis(600));
    assert!(
        matches!(event, Err(RecvTimeoutError::Timeout)),
        "expected a quiet window, got {event:?}"
    );
}

fn successful_run(watchers: &Watchers) {
    let _ = started(watchers);
    assert_eq!(finished(watchers), (Some(ExitStatus::Code(0)), Vec::new()));
}

#[path = "watchers/legacy_config.rs"]
mod legacy_config;
