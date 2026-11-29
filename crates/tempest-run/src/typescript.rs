//! Runner selection for TypeScript entry points.

use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::OsStr,
    fmt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime},
};

use tempest_process::{Limits, Spec, Termination, collect_cancellable, find_executable_in};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl NodeVersion {
    pub fn parse(output: &str) -> Option<Self> {
        let version = output.trim().strip_prefix('v')?;
        let numbers = if let Some((numbers, suffix)) = version.split_once('-') {
            if suffix.is_empty()
                || !suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
            {
                return None;
            }
            numbers
        } else {
            version
        };
        if !numbers
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            return None;
        }
        let mut parts = numbers.split('.');
        let version = Self {
            major: parts.next()?.parse().ok()?,
            minor: parts.next()?.parse().ok()?,
            patch: parts.next()?.parse().ok()?,
        };
        parts.next().is_none().then_some(version)
    }

    pub fn stripping(self) -> Stripping {
        match self.major {
            24.. => Stripping::Default,
            23 if self.minor >= 6 => Stripping::Default,
            22 if self.minor >= 18 => Stripping::Default,
            23 => Stripping::Flag,
            22 if self.minor >= 6 => Stripping::Flag,
            _ => Stripping::Unsupported,
        }
    }
}

impl fmt::Display for NodeVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stripping {
    Default,
    Flag,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Runner {
    Node { flag: bool },
    Tsx,
    TsNode,
}

/// The file and local runner paths are relative to the run working directory.
pub struct Probe<'a> {
    pub file: &'a Path,
    pub node: Option<NodeVersion>,
    pub tsx: Option<&'a Path>,
    pub ts_node: Option<&'a Path>,
    pub esm_package: bool,
}

#[derive(Debug)]
pub struct Choice {
    pub runner: Runner,
    pub line: String,
    pub note: String,
}

pub fn choose(probe: &Probe<'_>) -> Result<Choice, String> {
    let file = shell_path(probe.file, false)?;
    let stripping = probe.node.map(|node| (node, node.stripping()));
    let (runner, line, mut note) = if let Some((
        node,
        mode @ (Stripping::Default | Stripping::Flag),
    )) = stripping
    {
        let flag = mode == Stripping::Flag;
        let mut note =
            format!("Node.js {node} runs this file using built-in TypeScript type stripping.");
        let line = if flag {
            note.push_str(
                " It uses --experimental-strip-types and prints an experimental warning.",
            );
            format!("node --experimental-strip-types {file}")
        } else {
            format!("node {file}")
        };
        note.push_str(
            " Node type stripping does not support enums, namespaces with runtime code, \
             parameter properties, or decorators. Imports need their file extensions (such as .ts), \
             and tsconfig paths are ignored.",
        );
        (Runner::Node { flag }, line, note)
    } else {
        let reason = probe.node.map_or_else(
            || "No Node.js version was detected.".to_owned(),
            |node| format!("Node.js {node} does not support built-in TypeScript type stripping."),
        );
        let (runner, name, bin) = match (probe.tsx, probe.ts_node) {
            (Some(bin), _) => (Runner::Tsx, "tsx", bin),
            (_, Some(bin)) => (Runner::TsNode, "ts-node", bin),
            _ => {
                return Err(format!(
                    "{reason} The project has neither tsx nor ts-node available. \
                         Install tsx or ts-node in the project, or install a supported Node.js version."
                ));
            }
        };
        let esm = match probe.file.extension().and_then(OsStr::to_str) {
            Some("mts") => true,
            Some("cts") => false,
            _ => probe.esm_package,
        };
        let mut note = format!("Using the project's {name}. {reason}");
        let line = if runner == Runner::TsNode && esm {
            note.push_str(
                " This entry point is an ES module, so ts-node needs its ESM loader (\
                 --loader ts-node/esm). Consider using tsx.",
            );
            format!("node --loader ts-node/esm {file}")
        } else {
            let bin = shell_path(bin, true)?;
            format!("{bin} {file}")
        };
        (runner, line, note)
    };
    note.push_str(" Edit this run configuration to use another runner.");
    Ok(Choice { runner, line, note })
}

fn shell_path(path: &Path, executable: bool) -> Result<String, String> {
    let invalid = || {
        "The runner and file paths must be nonempty single-line UTF-8 without NUL bytes.".to_owned()
    };
    let path = path.to_str().ok_or_else(invalid)?;
    if path.is_empty() || path.contains(['\n', '\r', '\0']) {
        return Err(invalid());
    }
    let path = if path.starts_with('-') || (executable && !path.contains('/')) {
        Cow::Owned(format!("./{path}"))
    } else {
        Cow::Borrowed(path)
    };
    shlex::try_quote(&path)
        .map(Cow::into_owned)
        .map_err(|_| invalid())
}

pub fn is_runnable(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    matches!(
        path.extension().and_then(OsStr::to_str),
        Some("ts" | "mts" | "cts")
    ) && ![".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

#[derive(Eq, Hash, PartialEq)]
struct NodeKey {
    program: PathBuf,
    modified: SystemTime,
    size: u64,
    cwd: PathBuf,
}

/// Session cache for successful Node version probes.
#[derive(Default)]
pub struct NodeVersions {
    versions: HashMap<NodeKey, NodeVersion>,
}

impl NodeVersions {
    /// Use the same PATH and working directory as the run. The caller owns
    /// trust checks and cancellation, and runs this blocking probe off the UI thread.
    pub fn probe(
        &mut self,
        path_env: &OsStr,
        cwd: &Path,
        cancelled: &AtomicBool,
    ) -> Option<NodeVersion> {
        if cancelled.load(Ordering::Acquire) {
            return None;
        }
        let cwd = cwd.canonicalize().ok()?;
        let program = find_executable_in(OsStr::new("node"), path_env, &cwd)?;
        let canonical = program.canonicalize().ok()?;
        let metadata = canonical.metadata().ok()?;
        let key = NodeKey {
            program: canonical,
            modified: metadata.modified().ok()?,
            size: metadata.len(),
            cwd: cwd.clone(),
        };
        if let Some(version) = self.versions.get(&key) {
            return Some(*version);
        }
        let output = collect_cancellable(
            &Spec {
                program,
                args: vec!["--version".into()],
                cwd,
                env: vec![("PATH".into(), path_env.to_owned())],
                env_remove: Vec::new(),
            },
            &[],
            Duration::from_secs(5),
            Limits {
                stdout: 4096,
                stderr: 4096,
            },
            Termination::Immediate,
            cancelled,
        )
        .ok()?;
        if output.code != Some(0) {
            return None;
        }
        let version = NodeVersion::parse(std::str::from_utf8(&output.stdout).ok()?)?;
        self.versions.insert(key, version);
        Some(version)
    }
}
