//! Claude Code stream-json adapter.

pub mod edit;
#[cfg(unix)]
pub(crate) mod session;
pub mod wire;

use std::ffi::OsString;

use crate::event::PermissionMode;

pub fn launch_args(mode: PermissionMode, resume: Option<&str>) -> Vec<OsString> {
    let mode = match mode {
        PermissionMode::Ask => "default",
        PermissionMode::FullAccess => "acceptEdits",
    };
    let mut args: Vec<_> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        mode,
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    if let Some(id) = resume {
        args.extend([OsString::from("--resume"), OsString::from(id)]);
    }
    args
}
