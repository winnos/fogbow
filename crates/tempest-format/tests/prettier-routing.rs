#![cfg(unix)]

mod support;

mod routing {
    use std::{
        fs, io,
        ops::Range,
        path::{Path, PathBuf},
        sync::atomic::{AtomicBool, Ordering},
        thread,
        time::{Duration, Instant},
    };

    use crate::support::{project, script_tool, stub_tool};
    use tempest_format::{
        Document, Formatted, Tool, ToolError, Unavailable, prettier_declared,
        prettier_format_cancellable,
    };
    use tempfile::TempDir;

    const DEV_DEPENDENCY: &str = r#"{"devDependencies":{"prettier":"3.9.10"}}"#;
    const TEXT: &str = "const x={a:1};\n";
    const FORMATTED: &str = "const x = { a: 1 };\n";
    const SERVER: &str = "textDocument/formatting";
    const TIMEOUT: Duration = Duration::from_secs(10);
    const STUB: &str = "pwd > prettier-ran\n/bin/cat >/dev/null\nprintf 'const x = { a: 1 };\\n'";

    struct Project {
        _directory: TempDir,
        root: PathBuf,
        file: PathBuf,
        node_path: PathBuf,
    }

    impl Project {
        fn new() -> Self {
            let directory = project();
            let root = directory.path().canonicalize().unwrap().join("root");
            let node = stub_tool(&root, "node", "exit 0");
            Self {
                _directory: directory,
                file: root.join("test.js"),
                root,
                node_path: node.parent().unwrap().to_owned(),
            }
        }

        fn manifest(&self, json: &str) {
            fs::write(self.root.join("package.json"), json).unwrap();
        }

        fn stub(&self, script: &str) {
            script_tool(&self.root, "prettier", script);
        }

        fn document<'a>(&'a self, text: &'a str, trusted: bool) -> Document<'a> {
            Document {
                project_root: &self.root,
                path: &self.file,
                text,
                trusted,
                path_env: Some(self.node_path.as_os_str()),
            }
        }

        // The editor supplies this branch after choosing a formatter. Record
        // what it would ask the server for while exercising real tool discovery
        // and invocation on the Prettier branch.
        fn reformat(
            &self,
            enabled: bool,
            trusted: bool,
            server_requests: &mut Vec<&'static str>,
        ) -> Option<Result<Formatted, ToolError>> {
            if enabled && prettier_declared(&self.root, &self.file) {
                Some(prettier_format_cancellable(
                    &self.document(TEXT, trusted),
                    None,
                    TIMEOUT,
                    &AtomicBool::new(false),
                ))
            } else {
                server_requests.push(SERVER);
                None
            }
        }

        fn assert_prettier(&self, cwd: &Path) {
            let mut server_requests = Vec::new();
            let output = self
                .reformat(true, true, &mut server_requests)
                .unwrap()
                .unwrap();
            assert_eq!(output.text, FORMATTED);
            assert_eq!(
                fs::read_to_string(cwd.join("prettier-ran"))
                    .unwrap()
                    .trim_end(),
                cwd.to_str().unwrap()
            );
            assert!(server_requests.is_empty());
        }

        fn assert_server(&self, enabled: bool) {
            let mut server_requests = Vec::new();
            assert!(self.reformat(enabled, true, &mut server_requests).is_none());
            assert_eq!(server_requests, [SERVER]);
            assert!(!self.root.join("prettier-ran").exists());
        }

        fn assert_prettier_error(&self, trusted: bool) -> ToolError {
            let mut server_requests = Vec::new();
            let mut text = TEXT.to_owned();
            let result = self.reformat(true, trusted, &mut server_requests).unwrap();
            if let Ok(output) = &result {
                text.clone_from(&output.text);
            }
            assert_eq!(text, TEXT);
            assert!(server_requests.is_empty());
            result.unwrap_err()
        }

        fn format(
            &self,
            text: &str,
            range: Option<Range<usize>>,
            cancelled: &AtomicBool,
        ) -> Result<Formatted, ToolError> {
            prettier_format_cancellable(&self.document(text, true), range, TIMEOUT, cancelled)
        }
    }

    #[test]
    fn declared_in_dev_dependencies_routes_to_prettier_and_sends_no_formatting_request() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        fs::write(project.root.join(".prettierrc"), "{}").unwrap();
        project.stub(STUB);
        project.assert_prettier(&project.root);
    }

    #[test]
    fn declared_in_dependencies_routes_to_prettier() {
        let project = Project::new();
        project.manifest(r#"{"dependencies":{"prettier":"3.9.10"}}"#);
        project.stub(STUB);
        project.assert_prettier(&project.root);
    }

    #[test]
    fn declared_without_any_config_file_routes_to_prettier() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub(STUB);
        project.assert_prettier(&project.root);
    }

    #[test]
    fn a_prettierrc_without_a_declaration_routes_to_tsserver() {
        let project = Project::new();
        project.manifest("{}");
        fs::write(project.root.join(".prettierrc"), "{}").unwrap();
        project.stub(STUB);
        project.assert_server(true);
    }

    #[test]
    fn nothing_declared_routes_to_tsserver() {
        Project::new().assert_server(true);
    }

    #[test]
    fn a_root_declaration_covers_a_package_without_one_and_runs_in_that_package() {
        let mut project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        stub_tool(&project.root, "prettier", STUB);
        let package = project.root.join("packages/app");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), "{}").unwrap();
        project.file = package.join("test.js");
        project.assert_prettier(&package);
    }

    #[test]
    fn a_declaration_above_the_project_root_is_ignored() {
        let project = Project::new();
        fs::write(
            project.root.parent().unwrap().join("package.json"),
            DEV_DEPENDENCY,
        )
        .unwrap();
        project.stub(STUB);
        project.assert_server(true);
    }

    #[test]
    fn prettier_enabled_false_routes_to_tsserver() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub(STUB);
        project.assert_server(false);
    }

    #[test]
    fn a_missing_bin_leaves_the_buffer_unchanged_names_the_tool_and_asks_tsserver_nothing() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        let error = project.assert_prettier_error(true);
        assert_eq!(error.to_string(), "Project-local prettier was not found");
        assert!(matches!(
            error,
            ToolError::Unavailable(Unavailable::ToolMissing(Tool::Prettier))
        ));
    }

    #[test]
    fn an_untrusted_folder_never_runs_prettier_and_names_trust() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub(STUB);
        let error = project.assert_prettier_error(false);
        assert!(matches!(
            error,
            ToolError::Unavailable(Unavailable::Untrusted)
        ));
        assert_eq!(error.to_string(), "Folder is not trusted");
        assert!(!project.root.join("prettier-ran").exists());
    }

    #[test]
    fn an_ignored_file_is_unchanged_without_an_error() {
        let mut project = Project::new();
        project.file = project.root.join("ignored.js");
        project.manifest(DEV_DEPENDENCY);
        fs::write(project.root.join(".prettierignore"), "ignored.js\n").unwrap();
        project.stub(
            "pwd > prettier-ran\n/usr/bin/grep -Fx \"${2##*/}\" .prettierignore >/dev/null || exit 2\n/bin/cat",
        );
        let mut server_requests = Vec::new();
        let output = project
            .reformat(true, true, &mut server_requests)
            .unwrap()
            .unwrap();
        assert!(project.root.join("prettier-ran").is_file());
        assert!(server_requests.is_empty());
        assert_eq!(output.text, TEXT);
        assert_eq!(output.edit, None);
        assert_eq!(output.line_ending, None);
    }

    #[test]
    fn a_prettier_failure_leaves_the_buffer_unchanged_and_shows_its_reason() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub("pwd > prettier-ran\nprintf 'SyntaxError: invalid expression\\n' >&2\nexit 2");
        let error = project.assert_prettier_error(true);
        assert!(
            matches!(&error, ToolError::Failed { code: Some(2), message } if message == "SyntaxError: invalid expression")
        );
        assert!(project.root.join("prettier-ran").is_file());
    }

    #[test]
    fn a_non_string_version_or_malformed_manifest_routes_to_tsserver() {
        let project = Project::new();
        project.stub(STUB);
        for json in [
            r#"{"dependencies":{"prettier":true}}"#,
            r#"{"devDependencies":{"prettier":"3.9.10""#,
        ] {
            project.manifest(json);
            project.assert_server(true);
        }
    }

    #[test]
    fn declaring_prettier_while_the_project_is_open_routes_on_the_next_press() {
        let project = Project::new();
        project.manifest("{}");
        project.stub(STUB);
        project.assert_server(true);
        project.manifest(DEV_DEPENDENCY);
        project.assert_prettier(&project.root);
    }

    #[test]
    fn prettier_two_uses_one_ignore_path_preferring_the_project_root() {
        let mut project = Project::new();
        project.manifest(r#"{"devDependencies":{"prettier":"^2.0.0"}}"#);
        let install = project.root.join("node_modules/prettier");
        fs::create_dir_all(&install).unwrap();
        fs::write(install.join("package.json"), r#"{"version":"2.8.8"}"#).unwrap();
        stub_tool(
            &project.root,
            "prettier",
            "printf '%s\n' \"$@\" > args\n/bin/cat",
        );
        let package = project.root.join("packages/app");
        let source = package.join("src");
        fs::create_dir_all(&source).unwrap();
        fs::write(package.join("package.json"), "{}").unwrap();
        project.file = source.join("generated.js");
        let root_ignore = project.root.join(".prettierignore");
        let package_ignore = package.join(".prettierignore");
        let nearest_ignore = source.join(".prettierignore");
        for path in [&root_ignore, &package_ignore, &nearest_ignore] {
            fs::write(path, "generated.js\n").unwrap();
        }
        let check = |ignore: &Path| {
            let output = project.format(TEXT, None, &AtomicBool::new(false)).unwrap();
            assert_eq!(output.text, TEXT);
            let args = fs::read_to_string(package.join("args")).unwrap();
            assert_eq!(
                args.lines().collect::<Vec<_>>(),
                [
                    "--stdin-filepath",
                    project.file.to_str().unwrap(),
                    "--ignore-path",
                    ignore.to_str().unwrap()
                ]
            );
        };
        check(&root_ignore);
        fs::remove_file(&root_ignore).unwrap();
        check(&nearest_ignore);
    }

    #[test]
    fn selection_reformat_passes_range_offsets_in_prettiers_unit() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub("printf '%s\\n' \"$@\" > args\n/bin/cat");
        let prefix = "const pre={value:\"tiếng Việt 🦀\"};\r\n";
        let text = format!("{prefix}{TEXT}const y={{b:2}};\n");
        fs::write(&project.file, &text).unwrap();
        let start = prefix.len();
        let output = project
            .format(
                &text,
                Some(start..start + TEXT.len()),
                &AtomicBool::new(false),
            )
            .unwrap();
        let args = fs::read_to_string(project.root.join("args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "--stdin-filepath",
                project.file.to_str().unwrap(),
                "--range-start",
                "36",
                "--range-end",
                "51"
            ]
        );
        assert_eq!(output.text, text);
    }

    #[test]
    fn an_invalid_byte_range_does_not_spawn_prettier() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub(STUB);
        let range = Range { start: 4, end: 3 };
        for range in [1..4, 0..5, range] {
            let result = project.format("🦀", Some(range), &AtomicBool::new(false));
            assert!(matches!(result, Err(ToolError::Unsupported(_))));
        }
        assert!(!project.root.join("prettier-ran").exists());
    }

    #[test]
    fn a_precancelled_call_does_not_spawn_prettier() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub(STUB);
        let result = project.format(TEXT, None, &AtomicBool::new(true));
        assert!(matches!(result, Err(ToolError::Cancelled)));
        assert!(!project.root.join("prettier-ran").exists());
    }

    #[test]
    fn cancelling_a_running_prettier_kills_and_reaps_its_group() {
        let project = Project::new();
        project.manifest(DEV_DEPENDENCY);
        project.stub("/bin/sleep 60 &\nprintf '%s %s\\n' \"$$\" \"$!\" > pids\nwait");
        let cancelled = AtomicBool::new(false);
        let (pids, result) = thread::scope(|scope| {
            let job = scope.spawn(|| project.format(TEXT, None, &cancelled));
            let pids = loop {
                if let Some(pids) = fs::read_to_string(project.root.join("pids"))
                    .ok()
                    .filter(|text| text.ends_with('\n'))
                {
                    break pids;
                }
                assert!(!job.is_finished(), "Prettier exited before publishing PIDs");
                thread::sleep(Duration::from_millis(10));
            };
            cancelled.store(true, Ordering::Release);
            (pids, job.join().unwrap())
        });
        let mut pids = pids
            .split_whitespace()
            .map(|pid| pid.parse::<libc::pid_t>().unwrap());
        let leader = pids.next().unwrap();
        let descendant = pids.next().unwrap();
        for pid in [leader, descendant, -leader] {
            let started = Instant::now();
            loop {
                if unsafe { libc::kill(pid, 0) } == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                {
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(2),
                    "process {pid} survived"
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
        assert!(matches!(result, Err(ToolError::Cancelled)), "{result:?}");
    }
}

mod declared_boundary {
    use std::{fs, os::unix::fs::symlink, path::Path};

    use tempest_format::prettier_declared;

    const DECLARED: &str = r#"{"devDependencies":{"prettier":"3.9.10"}}"#;

    #[test]
    fn a_declaration_seen_through_a_symlinked_root_routes_to_prettier() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join("package.json"), DECLARED).unwrap();
        let alias = dir.path().join("alias");
        symlink(&project, &alias).unwrap();
        assert!(prettier_declared(&alias, &alias.join("src/a.ts")));
        assert!(prettier_declared(&alias, Path::new("src/a.ts")));
    }

    #[test]
    fn a_file_symlinked_in_from_outside_the_root_is_not_declared() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("package.json"), DECLARED).unwrap();
        fs::write(outside.join("a.ts"), "").unwrap();
        symlink(outside.join("a.ts"), project.join("a.ts")).unwrap();
        assert!(!prettier_declared(&project, &project.join("a.ts")));
    }

    #[test]
    fn a_missing_project_root_is_not_declared() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        assert!(!prettier_declared(&gone, &gone.join("a.ts")));
    }
}
