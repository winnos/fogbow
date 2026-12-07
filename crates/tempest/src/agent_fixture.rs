use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use tempest_ui::state::agent_chat_scenes::AgentChatScene;

pub fn stage(directory: &Path, kind: AgentChatScene) -> io::Result<PathBuf> {
    let bin = directory.join("bin");
    fs::create_dir(&bin)?;
    if kind != AgentChatScene::NotInstalled {
        let executable = bin.join("claude");
        fs::write(
            &executable,
            include_str!("../../../fixtures/agent-chat-sample/fake-claude.py"),
        )?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755))?;
    }
    Ok(bin)
}
