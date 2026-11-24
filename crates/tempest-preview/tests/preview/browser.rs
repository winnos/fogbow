use std::{ffi::OsStr, path::Path};
use tempest_preview::{BrowserError, Platform, browser_command};

#[cfg(unix)]
use crate::support::opener::Opener;

const URL: &str = "https://example.com/preview?a=1&b=%5E";

#[test]
fn builds_the_macos_command() {
    let command = browser_command(Platform::MacOs, "HTTPS://EXAMPLE.COM", OsStr::new("")).unwrap();
    assert_eq!(command.program(), Path::new("/usr/bin/open"));
    assert_eq!(command.args(), ["-u", "https://example.com/"]);
}

#[cfg(unix)]
#[test]
fn builds_the_linux_command_from_the_supplied_path() {
    let shim = Opener::new("/bin/sh -c 'exit 0'");
    let command = browser_command(Platform::Linux, URL, shim.directory().as_os_str()).unwrap();
    assert_eq!(command.program(), shim.directory().join("xdg-open"));
    assert_eq!(command.args(), [URL]);
}

#[test]
fn reports_a_missing_linux_opener() {
    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(
        browser_command(Platform::Linux, URL, empty.path().as_os_str()),
        Err(BrowserError::OpenerNotFound)
    ));
}

#[test]
fn builds_the_windows_command_without_a_shell() {
    let command = browser_command(Platform::Windows, URL, OsStr::new("")).unwrap();
    assert_eq!(command.program(), Path::new("rundll32.exe"));
    assert_eq!(command.args(), ["url.dll,FileProtocolHandler", URL]);
}

#[test]
fn refuses_file_javascript_and_custom_schemes() {
    for (url, expected) in [
        ("file:///tmp/foo", "file"),
        ("javascript:alert(1)", "javascript"),
        ("myapp://open/location", "myapp"),
    ] {
        assert!(
            matches!(browser_command(Platform::MacOs, url, OsStr::new("")), Err(BrowserError::UnsupportedScheme(scheme)) if scheme == expected)
        );
    }
}

#[test]
fn refuses_text_that_is_not_a_url() {
    for text in ["", "--some-flag", "google.com", "http://"] {
        assert!(matches!(
            browser_command(Platform::MacOs, text, OsStr::new("")),
            Err(BrowserError::InvalidUrl)
        ));
    }
}

#[cfg(unix)]
#[test]
fn launches_detached_and_reaps_the_child() {
    let mut shim = Opener::new("/bin/sh -c 'exit 0'");
    let command = browser_command(Platform::Linux, URL, shim.directory().as_os_str()).unwrap();
    shim.launch(&command);
    shim.assert_gone();
    assert_eq!(shim.args(), format!("{URL}\n"));
}

#[cfg(unix)]
#[test]
fn does_not_kill_a_long_running_opener() {
    let mut shim = Opener::new("/bin/sleep 60");
    let command = browser_command(Platform::Linux, URL, shim.directory().as_os_str()).unwrap();
    shim.launch(&command);
    let pid = shim.pid();
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
    assert_eq!(unsafe { libc::kill(-pid, 0) }, 0);
    let unwind = std::panic::catch_unwind(move || {
        let _shim = shim;
        std::panic::resume_unwind(Box::new(()));
    });
    assert!(unwind.is_err());
    for target in [pid, -pid] {
        assert_eq!(unsafe { libc::kill(target, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }
}
