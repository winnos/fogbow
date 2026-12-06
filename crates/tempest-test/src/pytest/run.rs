use std::{
    env,
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use tempest_process::{ExitStatus, Spec, find_executable_in};

use crate::{
    MARKER_ENV, REPORT_ENV, Report, RunnerKind, Scope, TestEvent, pytest::arguments,
    reporter_source,
};

use super::{
    ActiveRun, Invocation, RemoteTestError, RunDirectory, RunState, TestError, TestKiller,
    TestRequest, TestRun, canonicalize, invocations, new_marker, pump, read_report_with_paths,
    scoped_paths, spawn_checked,
};

pub(super) fn run_pytest(
    request: &TestRequest<'_>,
    root: PathBuf,
    trust_directory: PathBuf,
    interpreter: Option<&Path>,
) -> Result<TestRun, RemoteTestError> {
    let kind = RunnerKind::Pytest;
    if request.coverage {
        return Err(TestError::CoverageUnavailable(kind).into());
    }
    if matches!(request.scope, Scope::PlaywrightFailed(_)) {
        return Err(TestError::PlaywrightFailedSelectionUnavailable.into());
    }
    let package = request.package_dir.canonicalize().map_err(TestError::Io)?;
    if !package.starts_with(&root) {
        return Err(TestError::OutsideProject.into());
    }
    let scope = scoped_paths(request.scope.clone(), &package, &root, kind)?;
    let program = match interpreter {
        Some(path) => path.is_absolute().then(|| path.to_owned()),
        None => env::split_paths(request.path_env).find_map(|dir| {
            ["python", "python3"]
                .into_iter()
                .find_map(|name| find_executable_in(OsStr::new(name), dir.as_os_str(), &package))
        }),
    }
    .ok_or(TestError::RunnerNotInstalled(kind))?;
    let directory = RunDirectory::new(&root, false).map_err(TestError::Io)?;
    let (filename, source) = reporter_source(kind).expect("pytest reporter");
    fs::write(directory.path().join(filename), source).map_err(TestError::Io)?;
    let output = directory.path().join("result.json");
    let marker = new_marker().map_err(TestError::Io)?;
    let existing = env::var_os("PYTHONPATH");
    let pythonpath = env::join_paths(
        std::iter::once(directory.path().to_owned())
            .chain(existing.iter().flat_map(|path| env::split_paths(path))),
    )
    .map_err(io::Error::other)
    .map_err(TestError::Io)?;
    let spec = Spec {
        program,
        args: arguments(&scope),
        cwd: package,
        env: vec![
            ("PATH".into(), request.path_env.to_owned()),
            ("PYTHONPATH".into(), pythonpath),
            (MARKER_ENV.into(), marker.clone().into()),
            (REPORT_ENV.into(), output.as_os_str().to_owned()),
        ],
        env_remove: Vec::new(),
    };
    let running = spawn_checked(&spec, &trust_directory, &root, None)?;
    let active = ActiveRun {
        running,
        directory: Some(directory),
    };
    let state = Arc::new(Mutex::new(RunState::Running(active.running.killer())));
    let killer = TestKiller {
        state: Arc::clone(&state),
    };
    let (sender, events) = mpsc::channel();
    let invocation_events = request.invocation_events;
    thread::spawn(move || {
        let mut include = |file: &mut PathBuf| {
            canonicalize(file);
            file.starts_with(&root)
        };
        let all = Invocation {
            file: None,
            names: Vec::new(),
            projects: None,
        };
        if invocation_events {
            let files = invocations(&scope)
                .into_iter()
                .filter_map(|invocation| invocation.file)
                .collect();
            let _ = sender.send(TestEvent::InvocationStarted { files });
        }
        let local = Some((root.as_path(), spec.cwd.as_path()));
        let pumped = pump(
            &active.running,
            &sender,
            &marker,
            Some(&all),
            None,
            None,
            (local, &mut include),
        );
        if invocation_events {
            let _ = sender.send(TestEvent::InvocationEnded);
        }
        *state.lock().unwrap() = RunState::Finished;
        let (code, signal) = match pumped.map(|pumped| pumped.status) {
            Some(ExitStatus::Code(code)) => (Some(code), None),
            Some(ExitStatus::Signal(signal)) => (None, Some(signal)),
            None => (None, None),
        };
        let report = code.and_then(|_| {
            read_report_with_paths(&output, &all, kind, local, include).map(|files| Report {
                files,
                partial: matches!(scope, Scope::Test { .. } | Scope::Failed(_)),
                all_files: matches!(scope, Scope::All),
            })
        });
        let _ = sender.send(TestEvent::Completed {
            report,
            code,
            signal,
        });
    });
    Ok(TestRun { events, killer })
}
