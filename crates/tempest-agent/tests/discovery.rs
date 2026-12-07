#![cfg(unix)]

use std::{
    env,
    ffi::OsStr,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use tempest_agent::{
    discovery::{GeminiProbe, GeminiProbeError, Located, locate},
    preset::{AgentId, InstallHint, PRESETS, Preset},
};
use tempest_project::TrustStore;

fn preset(id: AgentId) -> &'static Preset {
    PRESETS.iter().find(|preset| preset.id == id).unwrap()
}

fn stub(dir: &Path, name: &str, body: &str) -> PathBuf {
    let file = dir.join(name);
    fs::write(&file, format!("#!/usr/bin/python3\n{body}\n")).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    file
}

#[test]
fn finds_a_program_on_the_supplied_path() {
    let root = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let executable = stub(bin.path(), "claude", "pass");
    assert_eq!(
        locate(
            preset(AgentId::Claude),
            None,
            root.path(),
            bin.path().as_os_str(),
            root.path(),
        ),
        Located::Executable(executable)
    );
}

#[test]
fn the_configured_path_wins_in_a_trusted_canonical_root() {
    let root = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let trust = tempfile::tempdir().unwrap();
    let link = bin.path().join("project");
    symlink(root.path(), &link).unwrap();
    TrustStore::load(trust.path()).trust(root.path()).unwrap();
    let fallback = stub(bin.path(), "claude", "pass");
    let executable = stub(root.path(), "preferred", "pass");
    let find = |configured| {
        locate(
            preset(AgentId::Claude),
            Some(Path::new(configured)),
            &link,
            bin.path().as_os_str(),
            trust.path(),
        )
    };
    assert_eq!(
        find("preferred"),
        Located::Executable(executable.canonicalize().unwrap())
    );
    assert_eq!(find("missing"), Located::Executable(fallback));
}

#[test]
fn a_custom_command_name_can_be_found_on_path() {
    let root = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let executable = stub(bin.path(), "custom-agent", "pass");
    assert_eq!(
        locate(
            preset(AgentId::Custom),
            Some(Path::new("custom-agent")),
            root.path(),
            bin.path().as_os_str(),
            root.path(),
        ),
        Located::Executable(executable)
    );
}

#[test]
fn missing_agents_report_their_exact_install_hints() {
    let root = tempfile::tempdir().unwrap();
    for (id, hint) in [
        (
            AgentId::Claude,
            Some(InstallHint {
                command: "curl -fsSL https://claude.ai/install.sh | bash",
                note: None,
            }),
        ),
        (
            AgentId::Gemini,
            Some(InstallHint {
                command: "npm install -g @google/gemini-cli",
                note: None,
            }),
        ),
        (
            AgentId::Codex,
            Some(InstallHint {
                command: "npm install -g @agentclientprotocol/codex-acp",
                note: Some("Sign in to Codex with its own CLI (`codex login`)"),
            }),
        ),
        (AgentId::Custom, None),
    ] {
        assert_eq!(
            locate(
                preset(id),
                None,
                root.path(),
                root.path().as_os_str(),
                root.path(),
            ),
            Located::NotInstalled(hint)
        );
    }
}

#[test]
fn a_non_executable_file_is_skipped() {
    let root = tempfile::tempdir().unwrap();
    let executable = stub(root.path(), "gemini", "pass");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        locate(
            preset(AgentId::Gemini),
            Some(&executable),
            root.path(),
            root.path().as_os_str(),
            root.path(),
        ),
        Located::NotInstalled(preset(AgentId::Gemini).install_hint)
    );
}

#[test]
fn a_symlinked_executable_keeps_its_spelling() {
    let root = tempfile::tempdir().unwrap();
    let executable = stub(root.path(), "dispatcher", "pass");
    let link = root.path().join("codex-acp");
    symlink(executable, &link).unwrap();
    assert_eq!(
        locate(
            preset(AgentId::Codex),
            None,
            root.path(),
            root.path().as_os_str(),
            root.path(),
        ),
        Located::Executable(link)
    );
}

#[test]
fn probes_current_legacy_and_unsupported_gemini_help() {
    let root = tempfile::tempdir().unwrap();
    let trust = tempfile::tempdir().unwrap();
    TrustStore::load(trust.path()).trust(root.path()).unwrap();
    let mut probe = GeminiProbe::default();
    for (name, script, expected) in [
        (
            "current",
            "print('--experimental-acp, --acp  Start in ACP mode')",
            Ok("--acp"),
        ),
        (
            "legacy",
            "print('--experimental-acp  Start in ACP mode', file=sys.stderr)",
            Ok("--experimental-acp"),
        ),
        (
            "unsupported",
            "print('--acp-disabled  Disable ACP mode')",
            Err(GeminiProbeError::NoAcpMode),
        ),
    ] {
        let file = stub(
            root.path(),
            name,
            &format!("import sys\nassert sys.argv[1:] == ['--help']\n{script}"),
        );
        assert_eq!(
            probe.probe(&file, root.path(), root.path().as_os_str(), trust.path()),
            expected,
        );
    }
    assert_eq!(
        GeminiProbeError::NoAcpMode.to_string(),
        "This Gemini CLI has no ACP mode. Update it."
    );
}

#[test]
fn unchanged_help_is_probed_once_until_the_executable_changes() {
    let root = tempfile::tempdir().unwrap();
    let trust = tempfile::tempdir().unwrap();
    TrustStore::load(trust.path()).trust(root.path()).unwrap();
    let file = stub(
        root.path(),
        "gemini",
        "with open('count', 'a') as counter: counter.write('probe\\n')\nprint('--acp')",
    );
    let mut cache = GeminiProbe::default();
    let mut probe = || cache.probe(&file, root.path(), root.path().as_os_str(), trust.path());
    assert_eq!(probe(), Ok("--acp"));
    assert_eq!(probe(), Ok("--acp"));
    let counter = root.path().join("count");
    assert_eq!(fs::read_to_string(&counter).unwrap(), "probe\n");
    fs::File::open(&file)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(60))
        .unwrap();
    assert_eq!(probe(), Ok("--acp"));
    assert_eq!(fs::read_to_string(&counter).unwrap(), "probe\nprobe\n");
}

#[test]
fn untrusted_relative_entries_are_skipped_and_never_probed() {
    let root = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let trust = tempfile::tempdir().unwrap();
    let file = stub(
        root.path(),
        "gemini",
        "open('ran', 'w').close()\nprint('--acp')",
    );
    let path = env::join_paths([Path::new("."), bin.path()]).unwrap();
    let find = |configured, path: &OsStr| {
        locate(
            preset(AgentId::Gemini),
            configured,
            root.path(),
            path,
            trust.path(),
        )
    };
    assert_eq!(
        find(Some(Path::new("./gemini")), bin.path().as_os_str()),
        Located::NeedsTrustedProject
    );
    assert_eq!(find(None, &path), Located::NeedsTrustedProject);
    let mut probe = GeminiProbe::default();
    for executable in [Path::new("./gemini"), file.as_path()] {
        assert_eq!(
            probe.probe(executable, root.path(), &path, trust.path()),
            Err(GeminiProbeError::Untrusted),
        );
    }
    let marker = root.path().join("ran");
    assert!(!marker.exists());

    TrustStore::load(trust.path()).trust(root.path()).unwrap();
    assert_eq!(
        find(None, &path),
        Located::Executable(file.canonicalize().unwrap())
    );
    assert_eq!(
        probe.probe(Path::new("./gemini"), root.path(), &path, trust.path()),
        Ok("--acp")
    );
    assert!(marker.exists());
}
