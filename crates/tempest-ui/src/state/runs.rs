//! Identities and presentation state shared by Run and Services.
use std::{path::PathBuf, time::Instant};

use tempest_process::ExitStatus;
use tempest_run::Target;

use super::label;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RunId(pub usize);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Identity {
    Saved(String),
    Script {
        package_dir: PathBuf,
        script: String,
    },
    Command {
        cwd: PathBuf,
        line: String,
    },
    Watcher(String),
}

impl From<&Target> for Identity {
    fn from(target: &Target) -> Self {
        match target {
            Target::Script {
                package_dir,
                script,
            } => Self::Script {
                package_dir: package_dir.clone(),
                script: script.clone(),
            },
            Target::Command { line, cwd } => Self::Command {
                cwd: cwd.clone(),
                line: line.clone(),
            },
            // A bare target lacks the saved configuration's name. An empty name
            // cannot match a saved configuration or create a Run.
            Target::JavaScriptDebug(_) => Self::Saved(String::new()),
            Target::Python(_) => Self::Saved(String::new()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Script,
    Command,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NotRunnable;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum State {
    Starting,
    Running,
    Stopping,
    Stopped,
    Exited(ExitStatus),
    Failed(String),
}

impl State {
    pub(crate) fn can_stop(&self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    pub(crate) fn header(&self, started: Instant, now: Instant) -> String {
        match self {
            Self::Starting => "Starting…".into(),
            Self::Running => {
                let seconds = now.saturating_duration_since(started).as_secs();
                format!("Running · {:02}:{:02}", seconds / 60, seconds % 60)
            }
            Self::Stopping => "Stopping…".into(),
            Self::Stopped => "Stopped".into(),
            Self::Exited(ExitStatus::Code(code)) => format!("Exited {code}"),
            Self::Exited(ExitStatus::Signal(signal)) => format!("Exited · signal {signal}"),
            Self::Failed(message) => label::single_line(message),
        }
    }
}

pub(crate) struct Run {
    pub id: RunId,
    pub identity: Identity,
    pub label: String,
    pub kind: Kind,
    pub target: Target,
    pub state: State,
    pub started: Instant,
    pub used_fallback: bool,
    pub url: Option<String>,
    pub console_only: bool,
}

#[derive(Default)]
pub(crate) struct Runs {
    entries: Vec<Run>,
    current: Option<RunId>,
    sequence: usize,
}

impl Runs {
    pub(crate) fn start(
        &mut self,
        identity: Identity,
        label: &str,
        target: Target,
        now: Instant,
    ) -> Result<RunId, NotRunnable> {
        let kind = match target {
            Target::Script { .. } => Kind::Script,
            Target::Command { .. } => Kind::Command,
            Target::JavaScriptDebug(_) => return Err(NotRunnable),
            Target::Python(_) => Kind::Command,
        };
        let label = super::label::single_line(label);
        let id = if let Some(run) = self.entries.iter_mut().find(|run| run.identity == identity) {
            run.label = label;
            run.kind = kind;
            run.target = target;
            run.id
        } else {
            let id = RunId(self.sequence);
            self.sequence += 1;
            self.entries.push(Run {
                id,
                identity,
                label,
                kind,
                target,
                state: State::Starting,
                started: now,
                used_fallback: false,
                url: None,
                console_only: false,
            });
            id
        };
        self.current = Some(id);
        Ok(id)
    }

    pub(crate) fn promote_script(&mut self, target: &Target, name: &str) {
        let saved = Identity::Saved(name.to_owned());
        if self.entries.iter().any(|run| run.identity == saved) {
            return;
        }
        let old = Identity::from(target);
        if let Some(run) = self.entries.iter_mut().find(|run| run.identity == old) {
            run.identity = saved;
            run.label = label::single_line(name);
        }
    }

    pub(crate) fn entries(&self) -> &[Run] {
        &self.entries
    }

    pub(crate) fn current(&self) -> Option<&Run> {
        self.get(self.current?)
    }

    pub(crate) fn get(&self, id: RunId) -> Option<&Run> {
        self.entries.iter().find(|run| run.id == id)
    }

    pub(crate) fn get_mut(&mut self, id: RunId) -> Option<&mut Run> {
        self.entries.iter_mut().find(|run| run.id == id)
    }

    pub(crate) fn activate(&mut self, id: RunId) {
        if self.get(id).is_some() {
            self.current = Some(id);
        }
    }

    pub(crate) fn set_state(&mut self, id: RunId, state: State) {
        if let Some(run) = self.get_mut(id) {
            run.state = state;
        }
    }

    pub(crate) fn remove(&mut self, id: RunId) {
        if let Some(index) = self.entries.iter().position(|run| run.id == id) {
            self.entries.remove(index);
            if self.current == Some(id) {
                self.current = self
                    .entries
                    .get(index)
                    .or_else(|| self.entries.last())
                    .map(|run| run.id);
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
    }
}

#[cfg(test)]
pub(super) fn browser_target() -> Target {
    Target::JavaScriptDebug(Box::new(tempest_run::BrowserDebug {
        browser: tempest_run::Browser::Chrome,
        request: tempest_run::DebugRequest::Launch,
        url: Some("http://localhost".into()),
        web_root: "/project".into(),
        before_launch: None,
    }))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn promoting_a_javascript_debug_target_leaves_existing_runs_alone() {
        let mut runs = Runs::default();
        let id = start(&mut runs, "build");
        let identity = runs.get(id).unwrap().identity.clone();
        let target = browser_target();
        assert!(matches!(Identity::from(&target), Identity::Saved(_)));
        runs.promote_script(&target, "Web");
        assert_eq!(runs.get(id).unwrap().identity, identity);
        assert_eq!(runs.get(id).unwrap().label, "build");
    }

    fn start(runs: &mut Runs, name: &str) -> RunId {
        let target = Target::Script {
            package_dir: "/project".into(),
            script: name.into(),
        };
        runs.start(Identity::from(&target), name, target, Instant::now())
            .unwrap()
    }

    #[test]
    fn a_second_start_with_the_same_identity_reuses_its_tab() {
        let mut runs = Runs::default();
        let first = start(&mut runs, "build");
        runs.set_state(first, State::Running);
        let second = start(&mut runs, "build");
        assert_eq!(second, first);
        assert_eq!(runs.entries().len(), 1);
        assert_eq!(runs.current().unwrap().state, State::Running);
    }

    #[test]
    fn the_header_reports_elapsed_time_exit_codes_and_signals() {
        let start = Instant::now();
        let now = start + Duration::from_secs(65);
        assert_eq!(State::Running.header(start, now), "Running · 01:05");
        assert_eq!(
            State::Exited(ExitStatus::Code(0)).header(start, now),
            "Exited 0"
        );
        assert_eq!(
            State::Exited(ExitStatus::Code(7)).header(start, now),
            "Exited 7"
        );
        assert_eq!(
            State::Exited(ExitStatus::Signal(9)).header(start, now),
            "Exited · signal 9"
        );
    }

    #[test]
    fn current_is_the_last_activated_run() {
        let mut runs = Runs::default();
        let build = start(&mut runs, "build");
        let test = start(&mut runs, "test");
        assert_eq!(runs.current().unwrap().id, test);
        runs.activate(build);
        assert_eq!(runs.current().unwrap().id, build);
    }

    #[test]
    fn removing_a_run_forgets_its_identity() {
        let mut runs = Runs::default();
        let build = start(&mut runs, "build");
        let test = start(&mut runs, "test");
        runs.remove(test);
        assert_eq!(runs.current().unwrap().id, build);
        let next = start(&mut runs, "test");
        assert_ne!(next, test);
        assert_eq!(runs.entries().len(), 2);
    }
}

impl Runs {
    pub(crate) fn attach_console(
        &mut self,
        identity: Identity,
        label: &str,
        description: Target,
        now: Instant,
    ) -> RunId {
        if let Some(run) = self.entries.iter_mut().find(|run| run.identity == identity) {
            run.target = description;
            run.started = now;
            run.state = State::Running;
            return run.id;
        }
        let id = RunId(self.sequence);
        self.sequence += 1;
        self.entries.push(Run {
            id,
            identity,
            label: label::single_line(label),
            kind: Kind::Command,
            target: description,
            state: State::Running,
            started: now,
            used_fallback: false,
            url: None,
            console_only: true,
        });
        // Give a newly opened panel a first tab, without changing its focus.
        self.current.get_or_insert(id);
        id
    }
}
