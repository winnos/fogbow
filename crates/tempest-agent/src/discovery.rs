//! Resolve agent commands without executing them. Gemini's separate probe
//! runs only in a trusted project.

use std::{
    collections::HashMap,
    env,
    ffi::OsStr,
    fmt,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime},
};

use tempest_process::{Limits, Spec, Termination, collect_cancellable, find_executable_in};
use tempest_project::TrustStore;

use crate::preset::{InstallHint, Preset};

#[derive(Debug, PartialEq, Eq)]
pub enum Located {
    Executable(PathBuf),
    NotInstalled(Option<InstallHint>),
    NeedsTrustedProject,
}

/// Prefer the configured executable, then search the supplied login-shell PATH.
/// Relative entries are considered only in a trusted canonical project.
pub fn locate(
    preset: &Preset,
    configured: Option<&Path>,
    root: &Path,
    path: &OsStr,
    trust_directory: &Path,
) -> Located {
    locate_with_path(preset, configured, root, path, trust_directory, true)
}

/// Check configured paths as usual, but search only absolute PATH entries.
pub fn locate_on_absolute_path(
    preset: &Preset,
    configured: Option<&Path>,
    root: &Path,
    path: &OsStr,
    trust_directory: &Path,
) -> Located {
    locate_with_path(preset, configured, root, path, trust_directory, false)
}

fn locate_with_path(
    preset: &Preset,
    configured: Option<&Path>,
    root: &Path,
    path: &OsStr,
    trust_directory: &Path,
    include_relative_path: bool,
) -> Located {
    let root = trusted_root(root, trust_directory);
    let configured = configured.filter(|path| !path.as_os_str().is_empty());
    let mut skipped_relative = false;
    if let Some(configured) = configured {
        let candidate = if configured.is_absolute() {
            Some(configured.to_owned())
        } else {
            skipped_relative = root.is_none();
            root.as_ref().map(|root| root.join(configured))
        };
        if let Some(executable) = candidate.as_deref().and_then(explicit_executable) {
            return Located::Executable(executable);
        }
    }
    let program = preset.program.map(OsStr::new).or_else(|| {
        let command = configured?;
        command
            .file_name()
            .filter(|name| *name == command.as_os_str())
    });
    if let Some(program) = program {
        let executable = if let Some(root) = root.as_deref().filter(|_| include_relative_path) {
            find_executable_in(program, path, root)
        } else {
            env::split_paths(path).find_map(|entry| {
                if entry.is_absolute() {
                    explicit_executable(&entry.join(program))
                } else {
                    skipped_relative |= root.is_none();
                    None
                }
            })
        };
        if let Some(executable) = executable {
            return Located::Executable(executable);
        }
    }
    if skipped_relative {
        Located::NeedsTrustedProject
    } else {
        Located::NotInstalled(preset.install_hint)
    }
}

fn explicit_executable(path: &Path) -> Option<PathBuf> {
    find_executable_in(path.as_os_str(), OsStr::new(""), Path::new(""))
}

pub(crate) fn trusted_root(root: &Path, trust_directory: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    TrustStore::load(trust_directory)
        .is_trusted(&root)
        .then_some(root)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeminiProbeError {
    Untrusted,
    Failed,
    NoAcpMode,
}

impl fmt::Display for GeminiProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Untrusted => "Open a trusted project to check",
            Self::Failed => "Could not check Gemini CLI for ACP support.",
            Self::NoAcpMode => "This Gemini CLI has no ACP mode. Update it.",
        })
    }
}

impl std::error::Error for GeminiProbeError {}

pub fn gemini_acp_flag(help_text: &str) -> Result<&'static str, GeminiProbeError> {
    let words = help_text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
    let mut legacy = false;
    for word in words {
        match word {
            "--acp" => return Ok("--acp"),
            "--experimental-acp" => legacy = true,
            _ => {}
        }
    }
    if legacy {
        Ok("--experimental-acp")
    } else {
        Err(GeminiProbeError::NoAcpMode)
    }
}

type AcpFlag = Result<&'static str, GeminiProbeError>;

/// Cache conclusions about an executable's help text until that file changes.
#[derive(Default)]
pub struct GeminiProbe {
    cache: HashMap<PathBuf, (SystemTime, AcpFlag)>,
}

impl GeminiProbe {
    /// Run a bounded help probe. Neither help text nor diagnostics leave the probe.
    pub fn probe(
        &mut self,
        executable: &Path,
        root: &Path,
        path: &OsStr,
        trust_directory: &Path,
    ) -> AcpFlag {
        self.probe_cancellable(
            executable,
            root,
            path,
            trust_directory,
            &AtomicBool::new(false),
        )
    }

    pub fn probe_cancellable(
        &mut self,
        executable: &Path,
        root: &Path,
        path: &OsStr,
        trust_directory: &Path,
        cancelled: &AtomicBool,
    ) -> AcpFlag {
        let root = trusted_root(root, trust_directory).ok_or(GeminiProbeError::Untrusted)?;
        let program = root.join(executable);
        let modified = program
            .metadata()
            .and_then(|metadata| metadata.modified())
            .map_err(|_| GeminiProbeError::Failed)?;
        if let Some(&(cached_modified, flag)) = self.cache.get(&program)
            && cached_modified == modified
        {
            return flag;
        }
        let spec = Spec {
            program: program.clone(),
            args: vec!["--help".into()],
            cwd: root,
            env: vec![("PATH".into(), path.to_owned())],
            env_remove: Vec::new(),
        };
        let output = collect_cancellable(
            &spec,
            &[],
            Duration::from_secs(5),
            Limits {
                stdout: 256 * 1024,
                stderr: 256 * 1024,
            },
            Termination::Immediate,
            cancelled,
        )
        .map_err(|_| GeminiProbeError::Failed)?;
        if output.code != Some(0) {
            return Err(GeminiProbeError::Failed);
        }
        let mut help = String::from_utf8_lossy(&output.stdout).into_owned();
        help.push('\n');
        help.push_str(&String::from_utf8_lossy(&output.stderr));
        let flag = gemini_acp_flag(&help);
        self.cache.insert(program, (modified, flag));
        flag
    }
}
