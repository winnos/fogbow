use std::{
    collections::HashSet,
    env,
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use tempest_process::find_executable;
use tempest_project::TrustStore;
use tempest_scaffold::{Language, ScaffoldRequest, Template, catalogue, start};

use super::{drain, shim_npm};

#[test]
#[ignore = "requires npm, network access and disk space for six real generators"]
fn scaffolds_every_template_with_the_real_tools() {
    let caller_path = env::var_os("PATH").unwrap_or_default();
    let mut paths = env::split_paths(&caller_path)
        .filter(|path| path.is_absolute())
        .peekable();
    let npm = paths
        .peek()
        .is_some()
        .then(|| {
            let path = env::join_paths(paths).unwrap();
            find_executable(OsStr::new("npm"), &path)
        })
        .flatten();
    let Some(npm) = npm else {
        eprintln!("skipped: npm is not on an absolute PATH entry");
        return;
    };

    let cache = tempfile::tempdir().unwrap();
    let cache_root = cache.path().canonicalize().unwrap();
    let browsers = cache_root.join("browsers");
    fs::create_dir(&browsers).unwrap();
    let shim = cache_root.join("bin");
    fs::create_dir(&shim).unwrap();
    let mut npm_line = npm.as_os_str().as_bytes().to_vec();
    npm_line.push(b'\n');
    fs::write(shim.join("real-npm"), npm_line).unwrap();
    shim_npm(
        &shim,
        r#"
set -eu
shim=${0%/*}
printf '%s\n' "$$" >> "$shim/pids"
IFS= read -r npm < "$shim/real-npm"
cache=${shim%/*}
export npm_config_cache="$cache" PLAYWRIGHT_BROWSERS_PATH="$cache/browsers"
exec "$npm" "$@"
"#,
    );
    let path = env::join_paths(std::iter::once(shim.clone()).chain(env::split_paths(&caller_path)))
        .unwrap();
    let pid_file = shim.join("pids");

    for info in catalogue() {
        if !has_disk_space(&cache_root) {
            eprintln!("skipped: less than 12 GiB free before {}", info.name);
            break;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let target = root.join("new-app");
        if matches!(info.template, Template::Angular | Template::SvelteKit) {
            fs::create_dir(&target).unwrap();
        }
        fs::write(&pid_file, "").unwrap();
        let trust = TrustStore::load(root.join("trust"));
        let children = ToolProcesses::snapshot(&root, &cache_root, &pid_file);
        let scaffold = start(
            &ScaffoldRequest {
                template: info.template,
                language: Language::TypeScript,
                target: &target,
                path_env: &path,
                network: true,
                confirmed_trust: true,
            },
            &trust,
        )
        .unwrap();
        let (events, result) = drain(&scaffold, Instant::now() + Duration::from_secs(300));
        children.assert_exited();
        assert!(!fs::read_to_string(&pid_file).unwrap().is_empty());
        let summary = result.unwrap_or_else(|error| {
            let output: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    tempest_scaffold::ScaffoldEvent::Output { bytes, .. } => Some(bytes.as_slice()),
                    _ => None,
                })
                .flatten()
                .copied()
                .collect();
            panic!(
                "{} failed: {error}\n{}",
                info.name,
                String::from_utf8_lossy(&output)
            )
        });
        assert_eq!(
            summary.dev.as_ref().map(|dev| dev.script.as_str()),
            info.dev_script
        );
        assert!(
            target.join("node_modules").is_dir(),
            "{} has no node_modules",
            info.name
        );
        if info.template == Template::SvelteKit {
            let debug = summary.debug.unwrap();
            assert_eq!(debug.program, target.join("node_modules/vite/bin/vite.js"));
            assert_eq!(debug.cwd, target);
            assert_eq!(debug.args, ["dev"]);
        } else {
            assert!(summary.debug.is_none());
        }
        eprintln!("{} passed", info.name);
        scratch.close().unwrap();
    }
    assert!(fs::read_dir(&browsers).unwrap().next().is_none());
    cache.close().unwrap();
}

fn has_disk_space(dir: &Path) -> bool {
    let output = Command::new("/bin/df")
        .arg("-Pk")
        .arg(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "df failed: {:?}", output.status);
    let text = String::from_utf8_lossy(&output.stdout);
    let available_kib: u64 = text
        .lines()
        .nth(1)
        .unwrap()
        .split_whitespace()
        .nth(3)
        .unwrap()
        .parse()
        .unwrap();
    available_kib >= 12 * 1024 * 1024
}

struct ToolProcesses<'a> {
    scratch: &'a Path,
    cache: &'a Path,
    pid_file: &'a Path,
    baseline: HashSet<libc::pid_t>,
    checked: bool,
}

impl<'a> ToolProcesses<'a> {
    fn snapshot(scratch: &'a Path, cache: &'a Path, pid_file: &'a Path) -> Self {
        let baseline = processes()
            .unwrap()
            .into_iter()
            .map(|(pid, _, _)| pid)
            .collect();
        Self {
            scratch,
            cache,
            pid_file,
            baseline,
            checked: false,
        }
    }

    fn remaining(&self) -> std::io::Result<Vec<(libc::pid_t, String)>> {
        let scratch = self.scratch.to_string_lossy();
        let cache = self.cache.to_string_lossy();
        // npm can rewrite its command line. Its process group still identifies
        // descendants that are no longer attached to the original parent.
        let groups: HashSet<libc::pid_t> = fs::read_to_string(self.pid_file)?
            .lines()
            .filter_map(|pid| pid.parse().ok())
            .collect();
        Ok(processes()?
            .into_iter()
            .filter_map(|(pid, group, command)| {
                (!self.baseline.contains(&pid)
                    && (groups.contains(&group)
                        || command.contains(&*scratch)
                        || command.contains(&*cache)))
                .then_some((pid, command))
            })
            .collect())
    }

    fn assert_exited(mut self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let remaining = self.remaining().unwrap();
            if remaining.is_empty() {
                self.checked = true;
                return;
            }
            assert!(
                Instant::now() < deadline,
                "scaffold processes survived: {remaining:?}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for ToolProcesses<'_> {
    fn drop(&mut self) {
        if !self.checked {
            for (pid, _) in self.remaining().unwrap_or_default() {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

fn processes() -> std::io::Result<Vec<(libc::pid_t, libc::pid_t, String)>> {
    let output = Command::new("/bin/ps")
        .args(["-ww", "-axo", "pid=,ppid=,pgid=,command="])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other("could not list scaffold processes"));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((
                fields.next()?.parse().ok()?,
                fields.nth(1)?.parse().ok()?,
                line.to_owned(),
            ))
        })
        .collect())
}
