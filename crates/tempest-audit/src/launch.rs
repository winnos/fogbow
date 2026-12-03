use std::{
    ffi::OsStr,
    fmt, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use tempest_process::{
    Collected, Limits, ProcessError, Spec, Termination, collect_cancellable, find_executable_in,
};
use tempest_project::TrustStore;
use tempest_run::{PackageManager, detect_package_manager};

use crate::{
    AuditReport, ManifestError, berry,
    manifest::read_package_manager,
    npm,
    parser::{OutputError, ReportBuilder},
    read_declared_dependencies, v1,
};

const AUDIT_TIMEOUT: Duration = Duration::from_secs(120);
const LIMITS: Limits = Limits {
    stdout: 64 * 1024 * 1024,
    stderr: 1024 * 1024,
};

pub struct AuditRequest<'a> {
    pub project_root: &'a Path,
    pub package_dir: &'a Path,
    pub trust_directory: &'a Path,
    pub path_env: &'a OsStr,
}

#[derive(Debug)]
pub enum AuditError {
    Untrusted,
    InvalidPackageDirectory(PathBuf),
    PackageDirectoryOutsideRoot,
    Manifest(ManifestError),
    UnsupportedManager(PackageManager),
    ManagerNotFound(PackageManager),
    NoLockfile {
        summary: String,
    },
    InvalidOutput {
        summary: String,
    },
    Manager {
        code: Option<i32>,
        summary: String,
        stderr: String,
    },
    Process(ProcessError),
}

impl fmt::Display for AuditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Project is not trusted"),
            Self::InvalidPackageDirectory(path) => {
                write!(f, "Invalid package directory: {}", path.display())
            }
            Self::PackageDirectoryOutsideRoot => {
                f.write_str("Package directory is outside the trusted project")
            }
            Self::Manifest(error) => error.fmt(f),
            Self::UnsupportedManager(manager) => write!(
                f,
                "Package manager {manager:?} does not support dependency audit"
            ),
            Self::ManagerNotFound(manager) => {
                write!(f, "Package manager {manager:?} is not on PATH")
            }
            Self::NoLockfile { summary } => {
                write!(f, "Dependency audit requires a lockfile: {summary}")
            }
            Self::InvalidOutput { summary } => {
                write!(f, "Invalid package-manager audit output: {summary}")
            }
            Self::Manager { code, summary, .. } => match code {
                Some(code) => write!(f, "Package manager exited with code {code}: {summary}"),
                None => write!(f, "Package manager was interrupted: {summary}"),
            },
            Self::Process(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AuditError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Manifest(error) => Some(error),
            Self::Process(error) => Some(error),
            _ => None,
        }
    }
}

/// Run the project's package-manager audit for an explicit user request.
pub fn audit(request: AuditRequest<'_>) -> Result<AuditReport, AuditError> {
    audit_cancellable(request, &AtomicBool::new(false))
}

#[cfg(test)]
pub(crate) fn audit_with_timeout(
    request: AuditRequest<'_>,
    timeout: Duration,
) -> Result<AuditReport, AuditError> {
    run_audit(request, timeout, &AtomicBool::new(false))
}

fn run_audit(
    request: AuditRequest<'_>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<AuditReport, AuditError> {
    let started = Instant::now();
    let root = request
        .project_root
        .canonicalize()
        .map_err(|_| AuditError::Untrusted)?;
    require_trust(request.trust_directory, &root)?;
    let package = canonical_package(request.package_dir, &root)?;
    let manager = detect_package_manager(&package, &root);
    let executable = match manager {
        PackageManager::Npm => "npm",
        PackageManager::Pnpm => "pnpm",
        PackageManager::Yarn => "yarn",
        PackageManager::Bun => return Err(AuditError::UnsupportedManager(manager)),
    };
    let declarations = read_declared_dependencies(&package).map_err(AuditError::Manifest)?;
    let program = find_executable_in(OsStr::new(executable), request.path_env, &package)
        .ok_or(AuditError::ManagerNotFound(manager))?;
    let runner = Runner {
        root: &root,
        package: &package,
        program,
        trust_directory: request.trust_directory,
        path_env: request.path_env,
        started,
        timeout,
        cancelled,
    };

    let lock_root = match manager {
        PackageManager::Yarn => marker_root(&package, &root, "yarn.lock"),
        PackageManager::Pnpm => marker_root(&package, &root, "pnpm-lock.yaml")
            .or_else(|| marker_root(&package, &root, "pnpm-workspace.yaml")),
        _ => None,
    };
    let mut version = declared_version(&package, lock_root.unwrap_or(&root), executable);
    let mut out = ReportBuilder::new(&declarations);
    match manager {
        PackageManager::Npm => {
            let output = runner.run(&["audit", "--json"])?;
            let parsed = npm::parse(&output.stdout, &mut out);
            parse_result(output, parsed)?;
        }
        PackageManager::Pnpm => {
            let importer = package_id(&package, lock_root.unwrap_or(&package))?;
            let output = runner.run(&["audit", "--json"])?;
            let parsed = v1::parse_pnpm(&output.stdout, importer, &mut out);
            parse_result(output, parsed)?;
        }
        PackageManager::Yarn => {
            if version.as_deref().and_then(yarn_major).is_none() {
                let probe = runner.run(&["--version"])?;
                let parsed = std::str::from_utf8(&probe.stdout)
                    .ok()
                    .map(str::trim)
                    .filter(|version| yarn_major(version).is_some())
                    .map(str::to_owned)
                    .ok_or_else(|| OutputError::Invalid("Expected a Yarn version number".into()));
                version = Some(parse_result(probe, parsed)?);
            }
            let major = version
                .as_deref()
                .and_then(yarn_major)
                .expect("validated Yarn version");
            if major < 2 {
                let output = runner.run(&["audit", "--json"])?;
                let parsed = v1::parse_classic(&output.stdout, &mut out);
                parse_result(output, parsed)?;
            } else {
                let workspace = package_id(&package, lock_root.unwrap_or(&root))?;
                let output = runner.run(&["npm", "audit", "--json", "--all", "--recursive"])?;
                let parsed = berry::parse_audit(&output.stdout);
                let audit = parse_result(output, parsed)?;
                let graph = match runner.run(&["info", "--all", "--recursive", "--json"]) {
                    Ok(output) if output.code == Some(0) => Some(output.stdout),
                    Ok(_) | Err(AuditError::Process(_)) => None,
                    Err(error) => return Err(error),
                };
                audit.map(graph.as_deref(), workspace, &mut out);
            }
        }
        PackageManager::Bun => unreachable!("unsupported manager rejected above"),
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(AuditError::Process(ProcessError::Io(
            io::ErrorKind::Interrupted.into(),
        )));
    }
    Ok(out.finish(manager, version, package))
}

struct Runner<'a> {
    root: &'a Path,
    package: &'a Path,
    program: PathBuf,
    trust_directory: &'a Path,
    path_env: &'a OsStr,
    started: Instant,
    timeout: Duration,
    cancelled: &'a AtomicBool,
}

impl Runner<'_> {
    fn run(&self, args: &[&str]) -> Result<Collected, AuditError> {
        let spec = Spec {
            program: self.program.clone(),
            args: args.iter().map(Into::into).collect(),
            cwd: self.package.to_owned(),
            env: vec![("PATH".into(), self.path_env.to_owned())],
            env_remove: Vec::new(),
        };
        if canonical_package(self.package, self.root)? != self.package {
            return Err(AuditError::InvalidPackageDirectory(self.package.to_owned()));
        }
        require_trust(self.trust_directory, self.root)?;
        let remaining = self.timeout.saturating_sub(self.started.elapsed());
        if remaining.is_zero() {
            return Err(AuditError::Process(ProcessError::TimedOut));
        }
        collect_cancellable(
            &spec,
            &[],
            remaining,
            LIMITS,
            Termination::Graceful,
            self.cancelled,
        )
        .map_err(AuditError::Process)
    }
}

fn require_trust(directory: &Path, root: &Path) -> Result<(), AuditError> {
    if TrustStore::load(directory).is_trusted(root) {
        Ok(())
    } else {
        Err(AuditError::Untrusted)
    }
}

fn canonical_package(package_dir: &Path, root: &Path) -> Result<PathBuf, AuditError> {
    let package = package_dir
        .canonicalize()
        .ok()
        .filter(|path| path.is_dir())
        .ok_or_else(|| AuditError::InvalidPackageDirectory(package_dir.to_owned()))?;
    if !package.starts_with(root) {
        return Err(AuditError::PackageDirectoryOutsideRoot);
    }
    Ok(package)
}

fn marker_root<'a>(package: &'a Path, root: &Path, file: &str) -> Option<&'a Path> {
    package
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| dir.join(file).is_file())
}

fn package_id<'a>(package: &'a Path, manager_root: &Path) -> Result<&'a str, AuditError> {
    let path = package
        .strip_prefix(manager_root)
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| AuditError::InvalidPackageDirectory(package.to_owned()))?;
    Ok(if path.is_empty() { "." } else { path })
}

fn declared_version(package: &Path, root: &Path, manager: &str) -> Option<String> {
    package
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .filter_map(read_package_manager)
        .find_map(|value| {
            let (name, version) = value.split_once('@')?;
            let version = version.split('+').next()?.trim();
            (name == manager && !version.is_empty()).then(|| version.to_owned())
        })
}

fn yarn_major(version: &str) -> Option<u64> {
    let version = version.strip_prefix('v').unwrap_or(version);
    if version.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return None;
    }
    version.split('.').next()?.parse().ok()
}

fn parse_result<T>(output: Collected, result: Result<T, OutputError>) -> Result<T, AuditError> {
    match result {
        Ok(report) => Ok(report),
        Err(OutputError::NoLockfile(summary)) => Err(AuditError::NoLockfile { summary }),
        Err(OutputError::Invalid(summary) | OutputError::Manager(summary))
            if output.code != Some(0) =>
        {
            Err(AuditError::Manager {
                code: output.code,
                summary,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            })
        }
        Err(OutputError::Invalid(summary) | OutputError::Manager(summary)) => {
            Err(AuditError::InvalidOutput { summary })
        }
    }
}

/// Run an explicit audit that can be cancelled, reaping the active process group.
pub fn audit_cancellable(
    request: AuditRequest<'_>,
    cancelled: &AtomicBool,
) -> Result<AuditReport, AuditError> {
    run_audit(request, AUDIT_TIMEOUT, cancelled)
}
