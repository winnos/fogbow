use std::{
    ffi::{OsStr, OsString},
    fmt, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
}

impl Platform {
    pub fn current() -> Option<Self> {
        match std::env::consts::OS {
            "macos" => Some(Self::MacOs),
            "linux" => Some(Self::Linux),
            "windows" => Some(Self::Windows),
            _ => None,
        }
    }
}

/// A validated browser launch built by [`browser_command`].
///
/// ```compile_fail,E0451
/// use tempest_preview::BrowserCommand;
///
/// let _ = BrowserCommand { program: Default::default(), args: Vec::new() };
/// ```
#[derive(Debug, Eq, PartialEq)]
pub struct BrowserCommand {
    program: PathBuf,
    args: Vec<OsString>,
}

impl BrowserCommand {
    pub fn program(&self) -> &Path {
        &self.program
    }

    pub fn args(&self) -> &[OsString] {
        &self.args
    }
}

#[derive(Debug)]
pub enum BrowserError {
    InvalidUrl,
    UnsupportedScheme(String),
    OpenerNotFound,
    Launch(io::Error),
}

impl fmt::Display for BrowserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => f.write_str("Invalid browser URL"),
            Self::UnsupportedScheme(scheme) => {
                write!(f, "Unsupported browser URL scheme: {scheme}")
            }
            Self::OpenerNotFound => f.write_str("xdg-open was not found on PATH"),
            Self::Launch(error) => write!(f, "Could not launch the browser opener: {error}"),
        }
    }
}

impl std::error::Error for BrowserError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Launch(error) => Some(error),
            _ => None,
        }
    }
}

/// Builds a platform opener command without launching it. Accepts only HTTP and HTTPS.
pub fn browser_command(
    platform: Platform,
    url: &str,
    path_env: &OsStr,
) -> Result<BrowserCommand, BrowserError> {
    let url = Url::parse(url).map_err(|_| BrowserError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(BrowserError::UnsupportedScheme(url.scheme().to_owned()));
    }
    let url = OsString::from(url.as_str());
    let (program, args) = match platform {
        Platform::MacOs => ("/usr/bin/open".into(), vec!["-u".into(), url]),
        Platform::Linux => (
            tempest_process::find_executable(OsStr::new("xdg-open"), path_env)
                .ok_or(BrowserError::OpenerNotFound)?,
            vec![url],
        ),
        Platform::Windows => (
            "rundll32.exe".into(),
            vec!["url.dll,FileProtocolHandler".into(), url],
        ),
    };
    Ok(BrowserCommand { program, args })
}

/// Starts the opener detached and returns as soon as it has launched.
/// The reaper waits independently for the opener to exit.
pub fn launch(command: &BrowserCommand) -> Result<(), BrowserError> {
    let mut opener = Command::new(&command.program);
    opener
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        opener.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        opener.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    // Create the reaper first so a thread creation error cannot leave a child unreaped.
    let (started, ready) = mpsc::channel();
    thread::Builder::new()
        .name("preview-browser".into())
        .spawn(move || match opener.spawn() {
            Ok(mut child) => {
                let _ = started.send(Ok(()));
                let _ = child.wait();
            }
            Err(error) => {
                let _ = started.send(Err(error));
            }
        })
        .map_err(BrowserError::Launch)?;
    ready
        .recv()
        .map_err(|error| BrowserError::Launch(io::Error::other(error)))?
        .map_err(BrowserError::Launch)
}
