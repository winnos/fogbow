use std::{env, ffi::OsStr, path::PathBuf};

/// Find the first executable regular file named `name` in the supplied PATH.
pub fn find_executable(name: &OsStr, path_env: &OsStr) -> Option<PathBuf> {
    env::split_paths(path_env).find_map(|directory| {
        let path = directory.join(name);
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
        path.canonicalize().ok()
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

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
        assert_eq!(
            find_executable(OsStr::new("tool"), &path),
            Some(executable.canonicalize().unwrap())
        );
    }
}
