use std::time::Duration;

use tempest_process::{Limits, Spec, Termination, collect};

use super::*;

const TOKEN: &str = "012345678901234567890123456789ab";

fn command() -> RemoteCommand {
    RemoteCommand {
        program: "npm".into(),
        args: ["run".into(), "build".into()].into(),
        cwd: "/app/member".into(),
        env: vec![("MARK".into(), "value with spaces".into())],
    }
}

#[test]
fn builds_the_exec_launch_and_kill_tails_for_a_container() {
    let wrapped = container(
        "web",
        Path::new("/usr/bin/node"),
        TOKEN,
        &command(),
        Path::new("/app/member"),
    );
    assert_eq!(
        wrapped.launch,
        [
            "exec",
            "-w",
            "/app/member",
            "-e",
            "MARK",
            "web",
            "/usr/bin/node",
            "-e",
            LAUNCHER,
            "--",
            TOKEN,
            "npm",
            "run",
            "build"
        ]
    );
    assert_eq!(
        wrapped.kill,
        ["exec", "web", "/usr/bin/node", "-e", KILLER, "--", TOKEN]
    );
}

#[test]
fn builds_the_run_tail_for_an_image_with_a_quoted_bind_mount() {
    let wrapped = image(
        "node:22",
        Path::new("/work/a,b"),
        Path::new("/app"),
        TOKEN,
        &command(),
        Path::new("/app/member"),
    );
    let name = format!("tempest-{TOKEN}");
    assert_eq!(
        wrapped.launch,
        [
            "run",
            "--rm",
            "--init",
            "--name",
            &name,
            "--mount",
            "type=bind,\"source=/work/a,b\",\"target=/app\"",
            "-w",
            "/app/member",
            "-e",
            "MARK",
            "node:22",
            "npm",
            "run",
            "build"
        ]
    );
    assert_eq!(wrapped.kill, ["rm", "-f", &name]);
}

#[test]
fn builds_the_ssh_argv_with_port_user_and_option_terminator() {
    let launch = format!(
        "cd -- '/app/member' && exec env 'MARK=value with spaces' 'node' '-e' '{}' '--' '{TOKEN}' 'npm' 'run' 'build'",
        LAUNCHER.replace('\'', "'\\''")
    );
    let kill = format!(
        "'node' '-e' '{}' '--' '{TOKEN}'",
        KILLER.replace('\'', "'\\''")
    );
    for (url, prefix) in [
        (
            "ssh://dev@build.invalid:2222",
            vec![
                "-T",
                "-o",
                "BatchMode=yes",
                "-p",
                "2222",
                "--",
                "dev@build.invalid",
            ],
        ),
        (
            "ssh://build.invalid",
            vec!["-T", "-o", "BatchMode=yes", "--", "build.invalid"],
        ),
        (
            "ssh://[::1]",
            vec!["-T", "-o", "BatchMode=yes", "--", "::1"],
        ),
    ] {
        let endpoint = Endpoint::parse(url).unwrap();
        let wrapped = ssh(
            &endpoint,
            Path::new("node"),
            TOKEN,
            &command(),
            Path::new("/app/member"),
        );
        assert_eq!(wrapped.launch, [prefix.as_slice(), &[&launch]].concat());
        assert_eq!(wrapped.kill, [prefix.as_slice(), &[&kill]].concat());
    }
}

#[test]
fn passes_docker_environment_by_name_and_keeps_values_off_the_argv() {
    let command = command();
    for wrapped in [
        container("web", Path::new("node"), TOKEN, &command, &command.cwd),
        image(
            "node",
            Path::new("/local"),
            Path::new("/app"),
            TOKEN,
            &command,
            &command.cwd,
        ),
    ] {
        assert_eq!(wrapped.env, command.env);
        assert!(wrapped.launch.windows(2).any(|pair| pair == ["-e", "MARK"]));
        assert!(
            !wrapped
                .launch
                .iter()
                .chain(&wrapped.kill)
                .any(|arg| arg.to_string_lossy().contains("value with spaces"))
        );
    }
    let ssh = ssh(
        &Endpoint::parse("ssh://example.invalid").unwrap(),
        Path::new("node"),
        TOKEN,
        &command,
        &command.cwd,
    );
    assert!(
        ssh.launch
            .last()
            .unwrap()
            .to_string_lossy()
            .contains("'MARK=value with spaces'")
    );
    assert!(ssh.env.is_empty());
}

#[test]
fn ssh_command_round_trips_hostile_words_through_sh() {
    let dir = tempfile::tempdir().unwrap();
    let args = [
        "with space",
        "quo'te",
        "quo\"te",
        "$PATH",
        "\x60echo broken\x60",
        "*",
        "a\nline",
        "-flag",
        "",
    ];
    let run = |line| {
        collect(
            &Spec {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), line],
                cwd: dir.path().into(),
                env: vec![],
                env_remove: vec![],
            },
            &[],
            Duration::from_secs(5),
            Limits {
                stdout: 65536,
                stderr: 65536,
            },
            Termination::Immediate,
        )
        .unwrap()
    };
    let mut words: Vec<OsString> = ["/usr/bin/printf", "%s\\0"].map(OsString::from).into();
    words.extend(args.map(OsString::from));
    let output = run(ssh_command(dir.path(), &[], &words));
    assert_eq!(output.code, Some(0));
    assert_eq!(
        output.stdout,
        args.join("\0")
            .into_bytes()
            .into_iter()
            .chain([0])
            .collect::<Vec<_>>()
    );
    let value = "sp'ace";
    let words = ["/bin/sh", "-c", "printf '%s' \"$MARK\""].map(OsString::from);
    assert_eq!(
        run(ssh_command(
            dir.path(),
            &[("MARK".into(), value.into())],
            &words
        ))
        .stdout,
        value.as_bytes()
    );
    let naive = run(format!("/usr/bin/printf '%s' '{}'", args[1]).into());
    assert_ne!(naive.stdout, args[1].as_bytes());
}
