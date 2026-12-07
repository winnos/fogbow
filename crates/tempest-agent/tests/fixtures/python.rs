use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

pub(crate) fn python_executable() -> &'static Path {
    static PYTHON: OnceLock<PathBuf> = OnceLock::new();
    PYTHON.get_or_init(|| {
        // Resolve the macOS shim before any fake agent starts its handshake.
        let output = Command::new("/usr/bin/python3")
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .expect("run python3 to resolve the fake agent interpreter");
        assert!(
            output.status.success(),
            "python3 exited with {}",
            output.status
        );
        let stdout = String::from_utf8(output.stdout).expect("decode sys.executable");
        let path = PathBuf::from(stdout.trim_end_matches('\n'));
        assert!(
            path.is_absolute(),
            "sys.executable must be an absolute path"
        );
        path
    })
}
