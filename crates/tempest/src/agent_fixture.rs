use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use tempest_ui::{
    agent_chat_scenes::seed_saved_agent_chat_scene, state::agent_chat_scenes::AgentChatScene,
};

pub fn stage(directory: &Path, root: &Path, kind: AgentChatScene) -> io::Result<PathBuf> {
    let bin = directory.join("bin");
    fs::create_dir(&bin)?;
    if kind != AgentChatScene::NotInstalled {
        let executable = bin.join("claude");
        fs::write(
            &executable,
            "#!/bin/sh\nbin=${0%/*}\nexec /usr/bin/python3 \"$bin/fake-claude.py\" --script \"$bin/scenario.ndjson\" --log \"$bin/claude.pid\" \"$@\"\n",
        )?;
        fs::write(
            bin.join("fake-claude.py"),
            include_str!("agent_fixture/fake-claude.py"),
        )?;
        let scenario = match kind {
            AgentChatScene::Busy | AgentChatScene::Sessions => {
                include_str!("agent_fixture/busy.ndjson")
            }
            AgentChatScene::PermissionEdit | AgentChatScene::DiffTab => {
                include_str!("agent_fixture/permission-edit.ndjson")
            }
            AgentChatScene::PermissionCommand => {
                include_str!("agent_fixture/permission-command.ndjson")
            }
            _ => "",
        };
        fs::write(bin.join("scenario.ndjson"), scenario)?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
        if kind == AgentChatScene::Settings {
            for name in ["codex-acp", "sample-acp"] {
                fs::copy(&executable, bin.join(name))?;
            }
        }
    }
    seed_saved_agent_chat_scene(directory, root, kind)?;
    Ok(bin)
}
