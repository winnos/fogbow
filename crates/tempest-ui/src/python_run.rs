use std::path::Path;

use tempest_run::{PythonEntry, PythonLauncher, Target};

use crate::{foundation::Foundation, state::run_configs::Invalid};

pub(crate) const DEBUG_UNAVAILABLE: &str = "Debugging Python configurations is not supported yet";

pub(crate) fn resolve(mut target: Target, interpreter: Option<&Path>) -> Target {
    if let Target::Python(run) = &mut target
        && run.launcher == PythonLauncher::Interpreter
    {
        run.interpreter = interpreter.map(Path::to_owned);
    }
    target
}

impl Foundation {
    pub(crate) fn python_run_problem(&self, target: &Target) -> Option<Invalid> {
        let Target::Python(run) = target else {
            return None;
        };
        if !run.cwd.is_dir() {
            return Some(Invalid::WorkingDirectory);
        }
        if matches!(&run.entry, PythonEntry::Script(script) if !script.is_file()) {
            return Some(Invalid::PythonScript);
        }
        (run.launcher == PythonLauncher::Interpreter
            && self
                .python
                .model
                .selected
                .as_ref()
                .is_none_or(|path| !path.is_file()))
        .then_some(Invalid::PythonInterpreter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        actions,
        project_switch::OpenRecentProject,
        run_tests::{Fixture, JOB, text, wait},
        state::{
            dock::ToolWindowId,
            runs::{RunId, State},
        },
    };
    use gpui::TestAppContext;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::PathBuf,
    };
    use tempest_run::{CONFIG_PATH, Target};

    fn install(f: &Fixture, env: &str, body: &str) -> PathBuf {
        let bin = f.project.join(env).join("bin");
        fs::create_dir_all(&bin).unwrap();
        let real = bin.join("python-real");
        fs::write(&real, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        let interpreter = bin.join("python");
        symlink(real, &interpreter).unwrap();
        interpreter
    }

    fn configure(f: &Fixture, cx: &mut TestAppContext) {
        fs::create_dir_all(f.project.join(".tempest")).unwrap();
        fs::write(
            f.project.join(CONFIG_PATH),
            r#"{"configurations":[{"name":"App","type":"python","module":"app","args":["build"],"cwd":".","launcher":"interpreter"}]}"#,
        ).unwrap();
        f.view(cx).update(cx, |view, cx| {
            view.load_run_configurations(f.project.clone(), cx)
        });
        wait(cx, |cx| {
            f.view(cx)
                .read_with(cx, |view, _| view.run_config_load.is_none())
        });
    }

    fn select(f: &Fixture, interpreter: &Path, cx: &mut TestAppContext) {
        f.view(cx).update(cx, |view, cx| {
            view.select_python_interpreter(interpreter, cx)
        });
        wait(cx, |cx| {
            f.view(cx).read_with(cx, |view, _| {
                view.python.model.selected.as_deref() == Some(interpreter)
            })
        });
    }

    fn run(f: &Fixture, cx: &mut TestAppContext) -> RunId {
        cx.dispatch_action(f.window.into(), actions::RunSelected);
        f.view(cx).read_with(cx, |view, _| {
            assert!(view.dock.showing(ToolWindowId::Run));
            view.runs.model.current().expect("run did not open").id
        })
    }

    #[gpui::test]
    fn a_python_configuration_runs_in_the_run_window(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let interpreter = install(&f, ".venv", r#"printf '<%s>\n' "$@" "#);
        configure(&f, cx);
        select(&f, &interpreter, cx);
        let id = run(&f, cx);
        wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
        let output = text(&f.grid(id, cx));
        for arg in ["<-m>", "<app>", "<build>"] {
            assert!(output.contains(arg), "{output}");
        }
    }

    #[gpui::test]
    fn the_run_uses_the_selected_interpreter(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let interpreter = install(&f, ".venv", r#"printf '%s\n' "${0##*/}""#);
        configure(&f, cx);
        f.view(cx).update(cx, |view, _| {
            view.settings.python_language_server_enabled = false
        });
        select(&f, &interpreter, cx);
        let id = run(&f, cx);
        wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
        let output = text(&f.grid(id, cx));
        assert!(
            output.contains("python") && !output.contains("python-real"),
            "{output}"
        );
        f.view(cx).read_with(cx, |view, _| {
            for target in [
                &view.run_configs.selected().unwrap().target,
                &view.runs.model.current().unwrap().target,
            ] {
                assert!(matches!(target, Target::Python(run) if run.interpreter.is_none()));
            }
        });
    }

    #[gpui::test]
    fn switching_the_interpreter_changes_the_next_run(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let first = install(&f, ".venv", "printf FIRST");
        let second = install(&f, "venv", "printf SECOND");
        configure(&f, cx);
        select(&f, &first, cx);
        let id = run(&f, cx);
        wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
        assert!(text(&f.grid(id, cx)).contains("FIRST"));
        select(&f, &second, cx);
        assert_eq!(run(&f, cx), id);
        wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
        assert!(text(&f.grid(id, cx)).contains("SECOND"));
    }

    #[gpui::test]
    fn no_interpreter_makes_the_configuration_invalid(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        configure(&f, cx);
        f.view(cx).update(cx, |view, _| {
            view.python.model.selected = None;
            view.recheck_run_selection();
            assert_eq!(view.run_config_error, Some(Invalid::PythonInterpreter));
        });
        cx.dispatch_action(f.window.into(), actions::RunSelected);
        f.view(cx)
            .read_with(cx, |view, _| assert!(view.runs.model.entries().is_empty()));
    }

    fn running_job(f: &Fixture, cx: &mut TestAppContext) -> RunId {
        let interpreter = install(
            f,
            ".venv",
            &format!(
                "printf '%s\\n' \"$$\" >> \"$3.leader\"\n{}",
                JOB.replace("$2", "$3"),
            ),
        );
        configure(f, cx);
        select(f, &interpreter, cx);
        run(f, cx)
    }

    #[gpui::test]
    fn stop_reaps_the_python_process(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        let id = running_job(&f, cx);
        let job = f.wait_for_job("build", 0, cx);
        f.view(cx).update(cx, |view, cx| view.stop_run(id, cx));
        wait(cx, |cx| matches!(f.state(id, cx), State::Exited(_)));
        job.assert_stopped();
    }

    #[gpui::test]
    fn quitting_reaps_the_python_process(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        running_job(&f, cx);
        let job = f.wait_for_job("build", 0, cx);
        cx.quit();
        job.assert_stopped();
    }

    #[gpui::test]
    fn switching_projects_reaps_the_python_process(cx: &mut TestAppContext) {
        let f = Fixture::new(cx, true);
        running_job(&f, cx);
        let job = f.wait_for_job("build", 0, cx);
        cx.update(|app| {
            app.dispatch_action(&OpenRecentProject {
                path: f.next.clone(),
            })
        });
        wait(cx, |cx| {
            f.view(cx)
                .read_with(cx, |view, _| view.project_root.as_ref() == Some(&f.next))
        });
        job.assert_stopped();
    }
}
