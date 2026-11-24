use std::fs;

use crate::support::remote::{ALL, FakeRemote, REMOTE_ROOT};

use super::*;

#[test]
fn spawn_refuses_when_trust_is_revoked_between_preparation_and_spawn() {
    for kind in ALL {
        let fake = FakeRemote::new(true);
        let env = fake.env();
        let remote = Remote::connect(&fake.interpreter(kind), &env).unwrap();
        let trust_file = env.trust.directory().join("trust.json");
        let mut hook_ran = false;
        let result = remote.spawn_command(
            &RemoteCommand {
                program: "npm".into(),
                args: Vec::new(),
                cwd: REMOTE_ROOT.into(),
                env: Vec::new(),
            },
            || {
                fs::remove_file(trust_file).unwrap();
                hook_ran = true;
            },
        );
        assert!(hook_ran, "{kind:?}");
        assert!(
            matches!(result, Err(InterpreterError::Untrusted)),
            "{kind:?}"
        );
        assert!(fake.cli.children.pids().is_empty(), "{kind:?}");
    }
}
