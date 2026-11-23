use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// Find the first executable regular file named `name` in the supplied PATH.
/// The absolute path retains the executable name and any symlink components.
pub fn find_executable(name: &OsStr, path_env: &OsStr) -> Option<PathBuf> {
    find_executable_in(name, path_env, Path::new(""))
}

/// Find an executable, resolving relative PATH entries against `directory`.
pub fn find_executable_in(name: &OsStr, path_env: &OsStr, directory: &Path) -> Option<PathBuf> {
    env::split_paths(path_env).find_map(|entry| {
        let path = directory.join(entry).join(name);
        let metadata = path.metadata().ok()?;
        if !metadata.is_file() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};

            let path_bytes = CString::new(path.as_os_str().as_bytes()).ok()?;
            if unsafe { libc::access(path_bytes.as_ptr(), libc::X_OK) } != 0 {
                return None;
            }
        }
        std::path::absolute(path).ok()
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn preserves_the_name_of_a_symlinked_executable() {
        use std::{os::unix::fs::symlink, process::Command};

        let dir = tempfile::tempdir().unwrap();
        let dispatcher = dir.path().join("dispatcher");
        fs::write(
            &dispatcher,
            r#"#!/bin/sh
printf "%s" "${0##*/}"
"#,
        )
        .unwrap();
        fs::set_permissions(&dispatcher, fs::Permissions::from_mode(0o755)).unwrap();
        let shim = dir.path().join("npm");
        symlink(&dispatcher, &shim).unwrap();

        let program = find_executable(OsStr::new("npm"), dir.path().as_os_str()).unwrap();
        let output = Command::new(program).output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"npm");
    }

    #[test]
    fn skips_a_non_executable_earlier_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let second = dir.path().join("bin");
        fs::create_dir(&second).unwrap();
        fs::write(dir.path().join("tool"), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(dir.path().join("tool"), fs::Permissions::from_mode(0o644)).unwrap();
        let executable = second.join("tool");
        fs::write(&executable, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();

        let path = env::join_paths([dir.path(), &second]).unwrap();
        assert_eq!(find_executable(OsStr::new("tool"), &path), Some(executable));
    }
}
