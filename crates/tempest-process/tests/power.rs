#![cfg(target_os = "macos")]

use std::process::{self, Command};
use tempest_process::power::IdleSleepAssertion;

fn assertions() -> String {
    let output = Command::new("/usr/bin/pmset")
        .args(["-g", "assertions"])
        .output()
        .expect("run pmset");
    assert!(output.status.success());
    String::from_utf8(output.stdout).expect("pmset output")
}

fn has_assertion(output: &str, name: &str) -> bool {
    let owner = format!("pid {}(", process::id());
    let assertion = format!("PreventUserIdleSystemSleep named: \"{name}\"");
    output
        .lines()
        .any(|line| line.trim_start().starts_with(&owner) && line.contains(&assertion))
}

#[test]
fn holds_and_releases_independent_idle_sleep_assertions() {
    let first_name = format!("Tempest power test {} first", process::id());
    let second_name = format!("Tempest power test {} second", process::id());
    let first = IdleSleepAssertion::hold(&first_name).expect("hold first assertion");
    let second = IdleSleepAssertion::hold(&second_name).expect("hold second assertion");

    let output = assertions();
    assert!(has_assertion(&output, &first_name), "{output}");
    assert!(has_assertion(&output, &second_name), "{output}");

    drop(first);
    let output = assertions();
    assert!(!has_assertion(&output, &first_name), "{output}");
    assert!(has_assertion(&output, &second_name), "{output}");

    drop(second);
    let output = assertions();
    assert!(!has_assertion(&output, &second_name), "{output}");
}
