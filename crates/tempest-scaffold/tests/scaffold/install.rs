use std::fs;

use tempest_project::TrustStore;
use tempest_run::{PackageManager, RunConfiguration, Target};
use tempest_scaffold::{
    Language::TypeScript, Phase, ScaffoldError, ScaffoldEvent, Template::*, start,
};

use super::{Fixture, assert_exited, generate::SLEEPING_CHILD, wait_for_pid};

const VITE_ENTRY: &str = "node_modules/vite/bin/vite.js";

#[test]
fn installs_and_summarises_the_six_generated_projects() {
    for (template, dev_script) in [
        (React, Some("dev")),
        (Vite, Some("dev")),
        (Vue, Some("dev")),
        (Angular, Some("start")),
        (SvelteKit, Some("dev")),
        (Playwright, None),
    ] {
        let vite = r#"
/bin/mkdir -p node_modules/vite/bin
printf 'vite' > node_modules/vite/bin/vite.js
"#;
        let generated = format!("(cd \"$target\"\n{vite})");
        let fixture = if template == Playwright {
            Fixture::new(&generated)
        } else {
            Fixture::with_behaviors("", vite)
        };
        let running = start(&fixture.request(template, TypeScript), &fixture.trust).unwrap();
        let (events, result) = fixture.finish(&running);
        let summary = result.unwrap();
        let phases: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                ScaffoldEvent::Phase(phase) => Some(*phase),
                _ => None,
            })
            .collect();
        let log = fixture.log();
        if template == Playwright {
            assert_eq!(phases, [Phase::Generate]);
            assert!(!log.lines().any(|line| line == "arg=install"));
            assert_eq!(summary.next_steps, ["npx playwright install"]);
        } else {
            assert_eq!(phases, [Phase::Generate, Phase::Install]);
            assert!(log.ends_with(&format!(
                "arg=install\narg=--prefix={}\narg=--no-audit\narg=--no-fund\n",
                fixture.target.display()
            )));
            assert_eq!(
                log.lines()
                    .filter(|line| line.starts_with("cwd="))
                    .last()
                    .unwrap(),
                format!("cwd={}", fixture.target.display())
            );
            assert_eq!(
                log.lines()
                    .filter(|line| line.starts_with("offline="))
                    .collect::<Vec<_>>(),
                ["offline=true", "offline=true"]
            );
            assert!(fixture.target.join("package-lock.json").is_file());
            assert!(summary.next_steps.is_empty());
            let output_after_install: Vec<_> = events
                .iter()
                .skip_while(|event| !matches!(event, ScaffoldEvent::Phase(Phase::Install)))
                .skip(1)
                .flat_map(|event| match event {
                    ScaffoldEvent::Output {
                        stderr: false,
                        bytes,
                    } => bytes.as_slice(),
                    _ => panic!("unexpected install event: {event:?}"),
                })
                .copied()
                .collect();
            assert_eq!(output_after_install, b"install stdout\n");
        }
        assert!(TrustStore::load(fixture.trust.directory()).is_trusted(&fixture.target));
        assert_eq!(summary.package_manager, PackageManager::Npm);
        assert_eq!(
            summary.dev,
            dev_script.map(|script| RunConfiguration {
                name: script.into(),
                target: Target::Script {
                    package_dir: fixture.target.clone(),
                    script: script.into(),
                },
            })
        );
        assert!(fixture.target.join(VITE_ENTRY).is_file());
        if template == SvelteKit {
            let debug = summary.debug.unwrap();
            assert_eq!(debug.program, fixture.target.join(VITE_ENTRY));
            assert_eq!(debug.cwd, fixture.target);
            assert_eq!(debug.args, ["dev"]);
        } else {
            assert!(summary.debug.is_none());
        }
    }
}

#[test]
fn omits_dev_when_only_a_workspace_declares_it_and_debug_when_vite_is_missing() {
    let fixture = Fixture::new(
        r#"
printf '{"packageManager":"pnpm@10","workspaces":["packages/site"]}' > "$target/package.json"
/bin/mkdir -p "$target/packages/site"
printf '{"scripts":{"dev":"vite"}}' > "$target/packages/site/package.json"
"#,
    );
    let running = start(&fixture.request(SvelteKit, TypeScript), &fixture.trust).unwrap();
    let summary = fixture.finish(&running).1.unwrap();
    assert_eq!(summary.package_manager, PackageManager::Pnpm);
    assert!(summary.dev.is_none());
    assert!(summary.debug.is_none());
}

#[test]
fn reports_install_failure_and_keeps_generated_files() {
    let fixture = Fixture::with_behaviors("", "exit 7");
    let running = fixture.start();
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Failed {
            phase: Phase::Install,
            code: Some(7),
            signal: None
        })
    ));
    assert!(fixture.target.join("src/entry.js").is_file());
    assert!(TrustStore::load(fixture.trust.directory()).is_trusted(&fixture.target));
}

#[test]
fn refuses_install_if_trust_cannot_be_persisted() {
    let fixture = Fixture::new("");
    fs::write(
        fixture.trust.directory(),
        "file blocking the trust directory",
    )
    .unwrap();
    let running = fixture.start();
    let (events, result) = fixture.finish(&running);
    assert!(matches!(result, Err(ScaffoldError::Io(_))), "{result:?}");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ScaffoldEvent::Phase(Phase::Install)))
    );
    assert!(!fixture.log().lines().any(|line| line == "arg=install"));
    assert!(!TrustStore::load(fixture.trust.directory()).is_trusted(&fixture.target));
    assert!(fixture.target.join("src/entry.js").is_file());
}

#[test]
fn failed_generation_does_not_trust_or_install() {
    let fixture = Fixture::new("exit 3");
    let running = fixture.start();
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Failed {
            phase: Phase::Generate,
            ..
        })
    ));
    assert!(!fixture.log().lines().any(|line| line == "arg=install"));
    assert!(!TrustStore::load(fixture.trust.directory()).is_trusted(&fixture.target));
}

#[test]
fn cancelled_generation_does_not_trust_or_install() {
    let fixture = Fixture::new(SLEEPING_CHILD);
    let running = fixture.start();
    let pid_file = fixture.parent.join("sleep.pid");
    wait_for_pid(&pid_file);
    assert!(running.killer().kill());
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Cancelled {
            phase: Phase::Generate
        })
    ));
    assert_exited(&pid_file);
    assert!(!fixture.log().lines().any(|line| line == "arg=install"));
    assert!(!TrustStore::load(fixture.trust.directory()).is_trusted(&fixture.target));
}

#[test]
fn cancelled_install_terminates_its_child() {
    let fixture = Fixture::with_behaviors("", SLEEPING_CHILD);
    let running = fixture.start();
    let pid_file = fixture.target.join("sleep.pid");
    wait_for_pid(&pid_file);
    assert!(running.killer().kill());
    assert!(matches!(
        fixture.finish(&running).1,
        Err(ScaffoldError::Cancelled {
            phase: Phase::Install
        })
    ));
    assert_exited(&pid_file);
    assert!(fixture.target.join("src/entry.js").is_file());
}
