use std::{
    env, ffi::OsStr, fs, os::unix::fs::symlink, path::Path, process::Command, time::Instant,
};

use tempest_project::TrustStore;
use tempest_scaffold::{Language::*, Phase, ScaffoldError, ScaffoldEvent, Template::*, start};

use super::{Fixture, TIMEOUT, assert_exited, read_pid, wait_for_pid};

#[test]
fn generates_all_template_and_language_pairs_with_exact_arguments() {
    let cases = [
        (
            React,
            TypeScript,
            "create-vite@9",
            "create-vite new-app --template react-ts --no-interactive --no-immediate",
        ),
        (
            React,
            JavaScript,
            "create-vite@9",
            "create-vite new-app --template react --no-interactive --no-immediate",
        ),
        (
            Vite,
            TypeScript,
            "create-vite@9",
            "create-vite new-app --template vanilla-ts --no-interactive --no-immediate",
        ),
        (
            Vite,
            JavaScript,
            "create-vite@9",
            "create-vite new-app --template vanilla --no-interactive --no-immediate",
        ),
        (Vue, TypeScript, "create-vue@3", "create-vue new-app --ts"),
        (
            Vue,
            JavaScript,
            "create-vue@3",
            "create-vue new-app --default",
        ),
        (
            Angular,
            TypeScript,
            "@angular/cli@22",
            "ng new new-app --defaults --interactive=false --skip-install --skip-git",
        ),
        (
            SvelteKit,
            TypeScript,
            "sv@1",
            "sv create new-app --template minimal --types ts --no-add-ons --no-install",
        ),
        (
            SvelteKit,
            JavaScript,
            "sv@1",
            "sv create new-app --template minimal --no-types --no-add-ons --no-install",
        ),
        (
            Playwright,
            TypeScript,
            "create-playwright@1",
            "create-playwright new-app --quiet --lang=TypeScript --browser=chromium --no-browsers",
        ),
        (
            Playwright,
            JavaScript,
            "create-playwright@1",
            "create-playwright new-app --quiet --lang=js --browser=chromium --no-browsers",
        ),
    ];
    for (template, language, package, args) in cases {
        let fixture = Fixture::new("");
        let running = start(&fixture.request(template, language), &fixture.trust).unwrap();
        let (events, result) = fixture.finish(&running);
        let summary = result.unwrap();
        assert_eq!(summary.template, template);
        assert_eq!(summary.project_dir, fixture.target);
        assert!(matches!(
            events.first(),
            Some(ScaffoldEvent::Phase(Phase::Generate))
        ));
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for event in events[1..]
            .iter()
            .take_while(|event| !matches!(event, ScaffoldEvent::Phase(Phase::Install)))
        {
            match event {
                ScaffoldEvent::Output {
                    stderr: false,
                    bytes,
                } => stdout.extend_from_slice(bytes),
                ScaffoldEvent::Output {
                    stderr: true,
                    bytes,
                } => stderr.extend_from_slice(bytes),
                _ => panic!("unexpected event: {event:?}"),
            }
        }
        assert_eq!(stdout, b"generator stdout\n");
        assert_eq!(stderr, b"generator stderr\n");
        let log = fixture.log();
        let mut lines = log.lines();
        let inherited = env::var("NG_CLI_ANALYTICS").unwrap_or_else(|_| "unset".into());
        let analytics = if template == Angular {
            "false"
        } else {
            &inherited
        };
        assert_eq!(
            lines.next().unwrap(),
            format!("cwd={}", fixture.parent.display())
        );
        assert_eq!(
            lines.next().unwrap(),
            format!("PATH={}", fixture.bin.display())
        );
        assert_eq!(lines.next().unwrap(), "offline=true");
        assert_eq!(lines.next().unwrap(), format!("analytics={analytics}"));
        let pin = format!("--package={package}");
        let argv: Vec<_> = lines.map_while(|line| line.strip_prefix("arg=")).collect();
        assert_eq!(
            argv,
            ["exec", "--yes", &pin, "--"]
                .into_iter()
                .chain(args.split(' '))
                .collect::<Vec<_>>()
        );
        let mut files = vec!["README.md", "link", "package.json", "src/entry.js"];
        if template != Playwright {
            files.insert(2, "package-lock.json");
        }
        assert_eq!(
            summary.files,
            files
                .into_iter()
                .map(std::path::PathBuf::from)
                .collect::<Vec<_>>()
        );
        assert!(!running.killer().kill());
    }
}

#[test]
fn network_enabled_removes_inherited_offline_setting() {
    const NAME: &str = "generate::network_enabled_removes_inherited_offline_setting";
    if env::var_os("TEMPEST_TEST_INHERITED_OFFLINE").is_none() {
        // Set the environment before launching a fresh harness, avoiding a
        // process-wide mutation during parallel tests.
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("TEMPEST_TEST_INHERITED_OFFLINE", "1")
            .env("npm_config_offline", "true")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    assert_eq!(env::var("npm_config_offline").unwrap(), "true");
    let fixture = Fixture::new("");
    let mut request = fixture.request(React, TypeScript);
    request.network = true;
    let running = start(&request, &fixture.trust).unwrap();
    fixture.finish(&running).1.unwrap();
    let log = fixture.log();
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("offline="))
            .collect::<Vec<_>>(),
        ["offline=unset", "offline=unset"]
    );
}

#[test]
fn accepts_an_existing_empty_target() {
    let fixture = Fixture::new("");
    fs::create_dir(&fixture.target).unwrap();
    let running = fixture.start();
    fixture.finish(&running).1.unwrap();
    assert!(fixture.target.join("package.json").is_file());
}

#[test]
fn refuses_invalid_requests_before_spawning() {
    let fixture = Fixture::new("");
    let request = fixture.request(React, TypeScript);
    let run = |request| start(&request, &fixture.trust);

    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest {
            confirmed_trust: false,
            ..request
        }),
        Err(ScaffoldError::TrustNotConfirmed)
    ));
    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest {
            target: Path::new("new-app"),
            ..request
        }),
        Err(ScaffoldError::TargetNotAbsolute)
    ));
    let missing = fixture.parent.join("missing/new-app");
    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest {
            target: &missing,
            ..request
        }),
        Err(ScaffoldError::ParentMissing)
    ));
    let empty = fixture.parent.join("empty");
    fs::create_dir(&empty).unwrap();
    symlink(&empty, &fixture.target).unwrap();
    let trailing_slash = fixture.target.join("");
    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest {
            target: &trailing_slash,
            ..request
        }),
        Err(ScaffoldError::TargetIsSymlink)
    ));
    fs::remove_file(&fixture.target).unwrap();
    fs::create_dir(&fixture.target).unwrap();
    let hidden = fixture.target.join(".hidden");
    fs::write(&hidden, "").unwrap();
    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest { ..request }),
        Err(ScaffoldError::TargetNotEmpty)
    ));
    fs::remove_file(hidden).unwrap();
    let invalid = fixture.parent.join("New App");
    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest {
            target: &invalid,
            ..request
        }),
        Err(ScaffoldError::InvalidName)
    ));
    for name in ["1app", "my_app", "my~app"] {
        let target = fixture.parent.join(name);
        assert!(matches!(
            start(
                &tempest_scaffold::ScaffoldRequest {
                    target: &target,
                    ..fixture.request(Angular, TypeScript)
                },
                &fixture.trust
            ),
            Err(ScaffoldError::InvalidName)
        ));
    }
    assert!(matches!(
        run(fixture.request(Angular, JavaScript)),
        Err(ScaffoldError::UnsupportedLanguage)
    ));
    assert!(matches!(
        run(tempest_scaffold::ScaffoldRequest {
            path_env: empty.as_os_str(),
            ..request
        }),
        Err(ScaffoldError::NpmNotFound)
    ));
    assert!(!fixture.parent.join("npm.log").exists());
}

#[test]
fn requires_trust_for_the_nearest_enclosing_npm_folder() {
    let fixture = Fixture::new("");
    let ancestor = fixture.parent.parent().unwrap();
    fs::write(ancestor.join("package.json"), "{}").unwrap();
    let request = fixture.request(React, TypeScript);
    assert!(matches!(
        start(&request, &fixture.trust),
        Err(ScaffoldError::ParentUntrusted)
    ));
    assert!(!fixture.parent.join("npm.log").exists());
    let mut trust = TrustStore::load(fixture.trust.directory());
    trust.trust(ancestor).unwrap();
    // A marker nearer the target requires its own approval.
    fs::write(fixture.parent.join(".npmrc"), "").unwrap();
    assert!(matches!(
        start(&request, &trust),
        Err(ScaffoldError::ParentUntrusted)
    ));
    assert!(!fixture.parent.join("npm.log").exists());
    trust.trust(&fixture.parent).unwrap();
    let running = start(&request, &trust).unwrap();
    fixture.finish(&running).1.unwrap();
}

#[test]
fn ignores_relative_and_empty_path_entries() {
    let fixture = Fixture::new("");
    let planted = fixture.parent.join("planted");
    fs::create_dir(&planted).unwrap();
    for bin in [&fixture.parent, &planted] {
        super::shim_npm(bin, "printf 'planted\\n' > planted.log");
    }
    let mut request = fixture.request(React, TypeScript);
    request.path_env = OsStr::new("planted::.");
    assert!(matches!(
        start(&request, &fixture.trust),
        Err(ScaffoldError::NpmNotFound)
    ));
    assert!(!fixture.parent.join("planted.log").exists());
    let path = env::join_paths([Path::new("planted"), Path::new(""), &fixture.bin]).unwrap();
    request.path_env = &path;
    let running = start(&request, &fixture.trust).unwrap();
    fixture.finish(&running).1.unwrap();
    assert!(
        fixture
            .log()
            .contains(&format!("PATH={}\n", fixture.bin.display()))
    );
    assert!(!fixture.parent.join("planted.log").exists());
}

#[test]
fn reports_generator_failure_and_keeps_files() {
    let fixture = Fixture::new("exit 3");
    let running = fixture.start();
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Failed {
            phase: Phase::Generate,
            code: Some(3),
            signal: None
        })
    ));
    assert!(fixture.target.join("src/entry.js").is_file());
}

#[test]
fn bounds_the_summary_walk() {
    let fixture = Fixture::new(r#"/bin/mv large "$target/src/large""#);
    let large = fixture.parent.join("large");
    fs::create_dir(&large).unwrap();
    for index in 0..10_005 {
        fs::File::create(large.join(format!("file-{index}"))).unwrap();
    }
    let running = fixture.start();
    let files = fixture.finish(&running).1.unwrap().files;
    assert!(
        files.len() >= 9990 && files.len() <= 10_000,
        "{} entries",
        files.len()
    );
    assert!(files.windows(2).all(|pair| pair[0] < pair[1]));
}

pub(super) const SLEEPING_CHILD: &str = r#"
/bin/sleep 30 &
child=$!
trap 'wait "$child"; exit 143' TERM
printf '%s\n' "$child" > sleep.pid
wait "$child"
"#;

#[test]
fn cancelling_generation_terminates_its_child() {
    let fixture = Fixture::new(SLEEPING_CHILD);
    let running = fixture.start();
    let pid_file = fixture.parent.join("sleep.pid");
    wait_for_pid(&pid_file);
    let killer = running.killer();
    assert!(killer.kill());
    assert!(!killer.kill());
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Cancelled {
            phase: Phase::Generate
        })
    ));
    assert_exited(&pid_file);
}

#[test]
fn streams_output_while_the_generator_is_still_running() {
    let fixture = Fixture::new(SLEEPING_CHILD);
    let running = fixture.start();
    let deadline = Instant::now() + TIMEOUT;
    let mut stdout = Vec::new();
    while stdout != b"generator stdout\n" {
        match running
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(ScaffoldEvent::Output {
                stderr: false,
                bytes,
            }) => stdout.extend_from_slice(&bytes),
            Ok(ScaffoldEvent::Finished(result)) => {
                panic!("generator finished before its output arrived: {result:?}")
            }
            Ok(_) => {}
            Err(error) => panic!("generator output was not streamed ({error})"),
        }
    }
    let pid_file = fixture.parent.join("sleep.pid");
    wait_for_pid(&pid_file);
    let sleeper = read_pid(&pid_file).unwrap();
    assert_eq!(unsafe { libc::kill(sleeper, 0) }, 0);
    assert!(running.killer().kill());
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Cancelled {
            phase: Phase::Generate
        })
    ));
    assert_exited(&pid_file);
}

#[test]
fn dropping_the_handle_terminates_the_generator_child() {
    let fixture = Fixture::new(SLEEPING_CHILD);
    let running = fixture.start();
    let pid_file = fixture.parent.join("sleep.pid");
    wait_for_pid(&pid_file);
    drop(running);
    assert_exited(&pid_file);
    assert_exited(&fixture.parent.join("npm.pid"));
}
