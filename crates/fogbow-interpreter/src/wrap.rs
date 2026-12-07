use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

use crate::{
    Endpoint, RemoteCommand,
    script::{KILLER, LAUNCHER},
};

pub(crate) struct Wrapped {
    pub launch: Vec<OsString>,
    pub kill: Vec<OsString>,
}

pub(crate) fn ssh(
    destination: &Endpoint,
    node: &Path,
    token: &str,
    command: &RemoteCommand,
    cwd: &Path,
) -> Wrapped {
    let Endpoint { user, host, port } = destination;
    let mut prefix = vec!["-T".into(), "-o".into(), "BatchMode=yes".into()];
    if let Some(port) = port {
        prefix.extend(["-p".into(), port.to_string().into()]);
    }
    let target = match user {
        Some(user) => format!("{user}@{host}"),
        None => host.clone(),
    };
    prefix.extend(["--".into(), target.into()]);

    let mut words = Vec::from(node_words(node, LAUNCHER, token));
    words.push(command.program.clone());
    words.extend(command.args.iter().cloned());
    let mut launch = prefix.clone();
    launch.push(ssh_command(cwd, &command.env, &words));

    let mut kill = prefix;
    let mut kill_command = OsString::new();
    push_words(&mut kill_command, &node_words(node, KILLER, token));
    kill.push(kill_command);
    Wrapped { launch, kill }
}

fn node_words(node: &Path, source: &str, token: &str) -> [OsString; 5] {
    [
        node.as_os_str().into(),
        "-e".into(),
        source.into(),
        "--".into(),
        token.into(),
    ]
}

fn ssh_command(cwd: &Path, env: &[(OsString, OsString)], words: &[OsString]) -> OsString {
    let mut line = OsString::from("cd -- ");
    line.push(quote(cwd.as_os_str()));
    line.push(" && exec env ");
    for (name, value) in env {
        let mut assignment = name.clone();
        assignment.push("=");
        assignment.push(value);
        line.push(quote(&assignment));
        line.push(" ");
    }
    push_words(&mut line, words);
    line
}

fn push_words(line: &mut OsString, words: &[OsString]) {
    for (index, word) in words.iter().enumerate() {
        if index != 0 {
            line.push(" ");
        }
        line.push(quote(word));
    }
}

fn quote(word: &OsStr) -> OsString {
    let mut quoted = Vec::with_capacity(word.len() + 2);
    quoted.push(b'\'');
    for &byte in word.as_bytes() {
        if byte == b'\'' {
            quoted.extend_from_slice(b"'\\''");
        } else {
            quoted.push(byte);
        }
    }
    quoted.push(b'\'');
    OsString::from_vec(quoted)
}

#[cfg(test)]
mod tests;
