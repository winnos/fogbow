use std::{
    env,
    ffi::OsStr,
    fs,
    path::PathBuf,
    process::{Command, Output},
};

pub struct Fixture {
    _temp: tempfile::TempDir,
    pub root: PathBuf,
    home: PathBuf,
    config: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("repo");
        let home = base.join("home");
        let config = base.join("gitconfig");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&home).unwrap();
        fs::write(&config, []).unwrap();
        let fixture = Self {
            _temp: temp,
            root,
            home,
            config,
        };
        fixture.git(&["init", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Tempest Test"),
            ("user.email", "tempest@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            fixture.git(&["config", key, value]);
        }
        fixture
    }

    pub fn git(&self, args: &[impl AsRef<OsStr>]) -> Vec<u8> {
        let output = self.git_output(args);
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    pub fn git_output(&self, args: &[impl AsRef<OsStr>]) -> Output {
        let mut command = Command::new("git");
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(&self.root)
            .env("HOME", &self.home)
            .env("GIT_CONFIG_GLOBAL", &self.config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .unwrap()
    }
}
