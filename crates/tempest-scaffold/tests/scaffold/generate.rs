use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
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
        let prefix = format!("--prefix={}", fixture.target.display());
        let argv: Vec<_> = lines.map_while(|line| line.strip_prefix("arg=")).collect();
        assert_eq!(
            argv,
            ["exec", "--yes", &pin, &prefix, "--"]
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
fn reserves_an_empty_target_while_generation_is_running() {
    let fixture = Fixture::new("");
    fs::write(
        fixture.bin.join("tool.sh"),
        format!(
            "set -eu\nif ! /bin/mkdir holding 2>/dev/null; then exit 0; fi\nprintf '%s\\n' \"$$\" > npm.pid\n{SLEEPING_CHILD}"
        ),
    )
    .unwrap();
    let request = fixture.request(Playwright, TypeScript);
    let first = start(&request, &fixture.trust).unwrap();
    let pid_file = fixture.parent.join("sleep.pid");
    wait_for_pid(&pid_file);
    let reserved = fs::read_dir(&fixture.target).is_ok_and(|mut entries| entries.next().is_none());
    let rejected = match start(&request, &fixture.trust) {
        Err(ScaffoldError::TargetNotEmpty) => true,
        Err(error) => panic!("unexpected reservation error: {error}"),
        Ok(second) => {
            let _ = super::drain(&second, Instant::now() + TIMEOUT);
            false
        }
    };
    assert!(first.killer().kill());
    assert!(matches!(
        fixture.finish(&first).1,
        Err(ScaffoldError::Cancelled {
            phase: Phase::Generate
        })
    ));
    assert_exited(&pid_file);
    assert!(
        rejected,
        "a second generator started for the reserved target"
    );
    assert!(
        reserved,
        "the first generator started before reserving the target"
    );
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
    fs::write(fixture.parent.join(".npmrc"), "").unwrap();
    let mut trust = TrustStore::load(fixture.trust.directory());
    trust.trust(&fixture.parent).unwrap();
    assert!(matches!(
        start(&request, &trust),
        Err(ScaffoldError::ParentUntrusted)
    ));
    assert!(!fixture.parent.join("npm.log").exists());
    trust.trust(ancestor).unwrap();
    let running = start(&request, &trust).unwrap();
    fixture.finish(&running).1.unwrap();
}

#[test]
fn home_npmrc_without_a_local_prefix_does_not_require_project_trust() {
    const NAME: &str = "generate::home_npmrc_without_a_local_prefix_does_not_require_project_trust";
    if let Some(home) = env::var_os("TEMPEST_TEST_HOME_NPMRC") {
        assert_eq!(env::var_os("HOME").unwrap(), home);
        let fixture = Fixture::new("");
        let target = Path::new(&home).join("new-app");
        let request = tempest_scaffold::ScaffoldRequest {
            target: &target,
            ..fixture.request(Playwright, TypeScript)
        };
        let running = start(&request, &fixture.trust).unwrap();
        super::drain(&running, Instant::now() + TIMEOUT).1.unwrap();
        super::assert_exited(&Path::new(&home).join("npm.pid"));
        return;
    }
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join(".npmrc"), "audit=false\n").unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env("TEMPEST_TEST_HOME_NPMRC", home.path())
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn removes_inherited_npm_prefix_overrides() {
    const NAME: &str = "generate::removes_inherited_npm_prefix_overrides";
    if env::var_os("TEMPEST_TEST_NPM_PREFIX").is_none() {
        let output = Command::new(env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture"])
            .env("TEMPEST_TEST_NPM_PREFIX", "1")
            .env("npm_config_prefix", "/outside-project")
            .env("NPM_CONFIG_LOCAL_PREFIX", "/another-project")
            .env("npm_config_userconfig", "/user-config")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let print_config = r#"
printf '%s\n' "${npm_config_prefix-unset}" "${NPM_CONFIG_LOCAL_PREFIX-unset}" "${npm_config_userconfig-unset}" > prefix-env
"#;
    let fixture = Fixture::with_behaviors(print_config, print_config);
    let running = fixture.start();
    fixture.finish(&running).1.unwrap();
    for dir in [&fixture.parent, &fixture.target] {
        assert_eq!(
            fs::read_to_string(dir.join("prefix-env")).unwrap(),
            "unset\nunset\n/user-config\n"
        );
    }
}

#[test]
fn uses_the_same_enclosing_prefix_as_npm() {
    let path = env::var_os("PATH").unwrap_or_default();
    let Some(npm) = tempest_process::find_executable(OsStr::new("npm"), &path) else {
        eprintln!("npm unavailable; skipping local prefix comparison");
        return;
    };
    let fixture = Fixture::new("");
    let cache = tempfile::tempdir().unwrap();
    let ancestor = fixture.parent.parent().unwrap();
    fs::create_dir(ancestor.join("node_modules")).unwrap();
    fs::write(fixture.parent.join(".npmrc"), "").unwrap();
    let output = Command::new(npm)
        .arg("prefix")
        .current_dir(&fixture.parent)
        .env_clear()
        .env("PATH", path)
        .env("npm_config_cache", cache.path())
        .env("npm_config_userconfig", cache.path().join("user-npmrc"))
        .env("npm_config_globalconfig", cache.path().join("global-npmrc"))
        .env("npm_config_offline", "true")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let prefix = String::from_utf8(output.stdout).unwrap();
    assert_eq!(Path::new(prefix.trim()), ancestor);
    let mut trust = TrustStore::load(fixture.trust.directory());
    trust.trust(prefix.trim()).unwrap();
    let running = start(&fixture.request(Playwright, TypeScript), &trust).unwrap();
    fixture.finish(&running).1.unwrap();
}

#[test]
fn pins_npm_project_config_to_the_validated_prefix() {
    let path = env::var_os("PATH").unwrap_or_default();
    let Some(npm) = tempest_process::find_executable(OsStr::new("npm"), &path) else {
        eprintln!("npm unavailable; skipping project config probe");
        return;
    };
    let cache = tempfile::tempdir().unwrap();
    let mut seen_prefixes = Vec::new();
    let mut expected_prefixes = Vec::new();
    let mut seen_shells = Vec::new();
    for workspace in [false, true] {
        let fixture = Fixture::new("");
        let outer = fixture.parent.parent().unwrap();
        let mut trust = TrustStore::load(fixture.trust.directory());
        if workspace {
            fs::write(
                outer.join("package.json"),
                r#"{"name":"outer","workspaces":["projects"]}"#,
            )
            .unwrap();
            fs::write(fixture.parent.join("package.json"), r#"{"name":"member"}"#).unwrap();
            fs::write(outer.join(".npmrc"), "script-shell=/test/outer-shell\n").unwrap();
            trust.trust(&fixture.parent).unwrap();
        } else {
            fs::write(
                fixture.parent.join(".npmrc"),
                "script-shell=/test/parent-shell\n",
            )
            .unwrap();
        }
        let run = start(&fixture.request(Playwright, TypeScript), &trust).unwrap();
        fixture.finish(&run).1.unwrap();
        let log = fixture.log();
        let flags: Vec<_> = log
            .lines()
            .filter_map(|line| line.strip_prefix("arg="))
            .filter(|arg| arg.starts_with("--prefix="))
            .collect();
        let probe = |args: &[&str]| {
            let output = Command::new(&npm)
                .args(&flags)
                .args(args)
                .current_dir(&fixture.parent)
                .env_clear()
                .env("PATH", &path)
                .env("npm_config_cache", cache.path())
                .env("npm_config_userconfig", cache.path().join("user-npmrc"))
                .env("npm_config_globalconfig", cache.path().join("global-npmrc"))
                .env("npm_config_offline", "true")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        seen_prefixes.push(probe(&["prefix"]));
        if !workspace {
            seen_shells.push(probe(&["config", "get", "script-shell"]));
        }
        expected_prefixes.push(if workspace {
            fixture.parent.clone()
        } else {
            fixture.target.clone()
        });
    }
    assert_eq!(
        (seen_prefixes, seen_shells),
        (
            expected_prefixes
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            vec!["null".into()]
        ),
    );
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
fn backs_up_generator_output_when_events_are_not_read() {
    let fixture = Fixture::new(
        r#"
printf '%s\n' "$$" > flooding.pid
i=0
while [ "$i" -lt 512 ]; do
    printf '%08192d' 0
    i=$((i + 1))
done
printf 'done\n' > flood-complete
"#,
    );
    let running = fixture.start();
    let pid_file = fixture.parent.join("flooding.pid");
    wait_for_pid(&pid_file);
    thread::sleep(Duration::from_secs(1));
    let finished_writing = fixture.parent.join("flood-complete").exists();
    let cancelled = running.killer().kill();
    let (_, result) = fixture.finish(&running);
    assert_exited(&pid_file);
    assert!(
        !finished_writing,
        "generator wrote 4 MiB while nobody read events"
    );
    assert!(cancelled);
    assert!(matches!(
        result,
        Err(ScaffoldError::Cancelled {
            phase: Phase::Generate
        })
    ));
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
