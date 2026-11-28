use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use tempest_dap::{Inspector, InspectorPort, ProcessFacts, candidates, inspector, parse_target};

fn inspect(options: &[&str], node_options: Option<&str>) -> Option<Inspector> {
    let argv: Vec<_> = std::iter::once("node")
        .chain(options.iter().copied())
        .map(OsString::from)
        .collect();
    inspector(&argv, node_options.map(OsStr::new))
}

fn fixed(host: &str, port: u16) -> Option<Inspector> {
    Some(Inspector {
        host: host.into(),
        port: InspectorPort::Fixed(port),
    })
}

#[test]
fn inspect_flag_forms_resolve_host_and_port() {
    for (flag, host, port) in [
        ("--inspect", "127.0.0.1", 9229),
        ("--inspect=9333", "127.0.0.1", 9333),
        ("--inspect-brk=debug.local:9444", "debug.local", 9444),
        ("--inspect-brk=0.0.0.0:9444", "127.0.0.1", 9444),
        ("--inspect-wait=[::]:9555", "::1", 9555),
        ("--inspect=[::1]:9666", "::1", 9666),
    ] {
        assert_eq!(
            inspect(&[flag, "app.js"], None),
            fixed(host, port),
            "{flag}"
        );
    }
}

#[test]
fn inspect_port_alone_does_not_activate() {
    assert_eq!(inspect(&["--inspect-port=9333"], None), None);
    assert_eq!(inspect(&["--debug-port=9333"], None), None);
    assert_eq!(inspect(&[], Some("--inspect-port=9333")), None);
}

#[test]
fn inspect_port_sets_the_address_of_an_activating_flag() {
    for options in [
        &["--inspect-port=debug.local:9333", "--inspect"][..],
        &["--inspect-brk", "--debug-port=debug.local:9333"],
        &["--inspect", "--inspect-port", "debug.local:9333"],
    ] {
        assert_eq!(inspect(options, None), fixed("debug.local", 9333));
    }
}

#[test]
fn the_last_flag_wins() {
    assert_eq!(
        inspect(
            &[
                "--inspect=debug.local:9333",
                "--inspect-port=9444",
                "--inspect-brk=[::1]:9555",
            ],
            None,
        ),
        fixed("::1", 9555),
    );
}

#[test]
fn the_last_inspector_activation_flag_wins() {
    assert_eq!(
        [
            inspect(&["--inspect", "--no-inspect"], None),
            inspect(&["--no-inspect"], Some("--inspect")),
            inspect(&["--no-inspect", "--inspect"], None),
            inspect(&["--inspect-brk", "--no-inspect-brk"], None),
        ],
        [
            None,
            None,
            fixed("127.0.0.1", 9229),
            fixed("127.0.0.1", 9229),
        ]
    );
}

#[test]
fn flags_after_the_script_belong_to_the_program() {
    assert_eq!(inspect(&["app.js", "--inspect"], None), None);
    assert_eq!(inspect(&["-", "--inspect"], None), None);
    assert_eq!(
        inspect(&["--inspect", "app.js", "--inspect-port=9333"], None),
        fixed("127.0.0.1", 9229),
    );
}

#[test]
fn flags_after_double_dash_are_ignored() {
    assert_eq!(inspect(&["--", "--inspect"], None), None);
}

#[test]
fn option_values_are_not_mistaken_for_the_script() {
    for (option, value) in [
        ("--env-file", ".env"),
        ("--experimental-loader", "loader.js"),
        ("-C", "development"),
        ("--conditions", "development"),
        ("--input-type", "module"),
        ("--title", "my app"),
        ("--watch-path", "src"),
        ("--disable-warning", "DEP0001"),
        ("-e", "1 + 2"),
        ("-p", "1 + 2"),
        ("-r", "init.js"),
        ("--require", "init.js"),
        ("--eval", "1 + 2"),
        ("--print", "1 + 2"),
        ("--import", "init.js"),
        ("--loader", "loader.js"),
    ] {
        assert_eq!(
            inspect(&[option, value, "--inspect"], None),
            fixed("127.0.0.1", 9229),
            "{option} {value}",
        );
    }
    assert_eq!(inspect(&["-r", "--inspect", "app.js"], None), None);
    assert_eq!(
        inspect(&["--env-file=.env", "--inspect"], None),
        fixed("127.0.0.1", 9229),
    );
}

#[test]
fn node_options_activate_the_inspector_and_argv_overrides_them() {
    let node_options = Some("--require init.js  --inspect=debug.local:9333");
    assert_eq!(
        inspect(&["app.js"], node_options),
        fixed("debug.local", 9333)
    );
    assert_eq!(
        inspect(&["--inspect-brk=9444", "app.js"], node_options),
        fixed("debug.local", 9444),
    );
    assert_eq!(
        inspect(&["--inspect-port=9555", "app.js"], node_options),
        fixed("debug.local", 9555),
    );
}

#[test]
fn port_zero_is_reported_as_random() {
    assert_eq!(
        inspect(&["--inspect=0"], None),
        Some(Inspector {
            host: "127.0.0.1".into(),
            port: InspectorPort::Random,
        }),
    );
}

fn process(pid: u32, executable: &str, same_user: bool, script: &str) -> ProcessFacts {
    ProcessFacts {
        pid,
        executable: executable.into(),
        argv: vec![executable.into(), "--inspect".into(), script.into()],
        node_options: None,
        cwd: Some(PathBuf::from("/project")),
        same_user,
    }
}

#[test]
fn only_node_processes_of_the_current_user_are_candidates() {
    let rows = candidates([
        process(10, "/usr/bin/other", true, "app.js"),
        process(11, "/usr/bin/node", false, "app.js"),
        process(12, "/usr/bin/node", true, "app.js"),
    ]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].pid, 12);
    assert_eq!(rows[0].argv, ["/usr/bin/node", "--inspect", "app.js"]);
    assert_eq!(rows[0].cwd, Some(PathBuf::from("/project")));
    assert_eq!(rows[0].inspector.port, InspectorPort::Fixed(9229));
}

#[test]
fn the_debug_adapter_is_not_a_candidate() {
    let adapter = process(10, "/usr/bin/node", true, "/adapter/src/dapDebugServer.js");
    assert!(candidates([adapter]).is_empty());
}

#[test]
fn parse_target_accepts_the_four_forms_and_normalises_wildcard_hosts() {
    for (query, host, port) in [
        ("debug.local:9229", "debug.local", 9229),
        (" :9333 ", "127.0.0.1", 9333),
        ("9444", "127.0.0.1", 9444),
        ("[2001:db8::1]:9555", "2001:db8::1", 9555),
        ("0.0.0.0:9229", "127.0.0.1", 9229),
        ("[::]:65535", "::1", 65535),
        ("localhost:9229", "127.0.0.1", 9229),
    ] {
        assert_eq!(parse_target(query), Some((host.into(), port)), "{query}");
    }
}

#[test]
fn parse_target_rejects_garbage_and_out_of_range_ports() {
    for invalid in [
        "",
        " ",
        "host",
        "host:",
        "host:-1",
        "host:65536",
        "host:0",
        "host:+1",
        "bad host:9229",
        "ws://host:9229",
        "[host]:9229",
        "::1:9229",
        "host:9/path",
    ] {
        assert_eq!(parse_target(invalid), None, "{invalid:?}");
    }
}
