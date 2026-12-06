use std::{fs, io::Read, path::Path};

use tempest_project::jsonc::ConfigError;
use tempest_run::{
    Browser, BrowserDebug, CONFIG_PATH, ConfigurationsError, DebugRequest, RunConfiguration,
    Target, load_configurations, save_configurations,
};
use tempfile::tempdir;

fn write(root: &Path, source: &str) {
    fs::create_dir_all(root.join(".tempest")).unwrap();
    fs::write(root.join(CONFIG_PATH), source).unwrap();
}

fn error(root: &Path, source: &str) -> ConfigError {
    write(root, source);
    match load_configurations(root).unwrap_err() {
        ConfigurationsError::Config(error) => error,
        error => panic!("expected a positioned configuration error, got {error}"),
    }
}

#[test]
fn a_missing_file_is_an_empty_list() {
    let project = tempdir().unwrap();
    assert_eq!(load_configurations(project.path()).unwrap(), vec![]);
    assert!(!project.path().join(".tempest").exists());
}

#[test]
fn configurations_round_trip_with_relative_paths() {
    let project = tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let entries = vec![
        RunConfiguration {
            name: "chạy thử".into(),
            target: Target::Script {
                package_dir: root.clone(),
                script: "dev".into(),
            },
        },
        RunConfiguration {
            name: "lint".into(),
            target: Target::Command {
                line: "npm run lint".into(),
                cwd: root.join("packages/web"),
            },
        },
    ];
    save_configurations(project.path(), &entries).unwrap();
    let source = fs::read_to_string(root.join(CONFIG_PATH)).unwrap();
    let json: serde_json::Value = serde_json::from_str(&source).unwrap();
    assert_eq!(json["configurations"][0]["package"], ".");
    assert_eq!(json["configurations"][1]["cwd"], "packages/web");
    assert!(source.ends_with('\n'));
    assert_eq!(load_configurations(project.path()).unwrap(), entries);
}

#[test]
fn comments_are_accepted_on_load() {
    let project = tempdir().unwrap();
    write(
        project.path(),
        r#"{"configurations":[
          // Script in the root package
          {"name":"dev","type":"script","package":".","script":"dev"},
        ]}"#,
    );
    let entries = load_configurations(project.path()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "dev");
    assert!(
        fs::read_to_string(project.path().join(CONFIG_PATH))
            .unwrap()
            .contains("//")
    );
}

#[test]
fn a_parent_directory_component_is_rejected_with_its_position() {
    let project = tempdir().unwrap();
    let source = "{\"configurations\":[{\"name\":\"dev\",\"type\":\"script\",\"script\":\"dev\",\n  \"package\":\"src/../web\"}]}";
    let error = error(project.path(), source);
    assert_eq!((error.line, error.column), (2, 13));
}

#[test]
fn absolute_paths_are_rejected() {
    let project = tempdir().unwrap();
    for path in ["/tmp", "C:/Windows", "C:\\Windows"] {
        let source = serde_json::json!({
            "configurations": [{"name": "dev", "type": "command", "command": "echo hi", "cwd": path}]
        });
        assert!(
            error(project.path(), &source.to_string())
                .message
                .contains("project-relative")
        );
    }
}

#[test]
fn duplicate_names_are_rejected() {
    let project = tempdir().unwrap();
    let source = r#"{"configurations":[
      {"name":"dev","type":"script","package":".","script":"dev"},
      {"name":"dev","type":"command","command":"echo hello","cwd":"."}
    ]}"#;
    let error = error(project.path(), source);
    assert_eq!(error.line, 3);
    assert_eq!(error.message, "Duplicate configuration name");
}

#[test]
fn empty_control_and_bidi_names_are_rejected_at_the_value() {
    let project = tempdir().unwrap();
    for name in ["", "dev\n", "de\u{85}v", "dev\u{202e}", "\u{2066}dev"] {
        let source = serde_json::json!({
            "configurations": [{"name": name, "type": "command", "command": "echo hi", "cwd": "."}]
        });
        let source = serde_json::to_string_pretty(&source).unwrap();
        let name_line = source
            .lines()
            .position(|line| line.contains("\"name\""))
            .unwrap()
            + 1;
        let error = error(project.path(), &source);
        assert_eq!((error.line, error.column), (name_line, 15));
        assert_eq!(error.message, "Invalid configuration name");
    }
}

#[test]
fn an_unknown_type_is_rejected() {
    let project = tempdir().unwrap();
    let error = error(
        project.path(),
        r#"{"configurations":[{"name":"dev","type":"node"}]}"#,
    );
    assert_eq!(error.message, "Unknown configuration type");
}

#[test]
fn a_failed_load_leaves_the_file_untouched() {
    let project = tempdir().unwrap();
    let source = "{\"configurations\": [  ?";
    let error = error(project.path(), source);
    assert_eq!(error.line, 1);
    assert!(error.column > 1);
    assert_eq!(
        fs::read_to_string(project.path().join(CONFIG_PATH)).unwrap(),
        source
    );
}

#[test]
fn a_file_larger_than_one_mib_is_refused() {
    let project = tempdir().unwrap();
    let source = format!("{{\"configurations\":[]}}//{}", " ".repeat(1024 * 1024));
    write(project.path(), &source);
    assert!(
        load_configurations(project.path())
            .unwrap_err()
            .to_string()
            .contains("bytes")
    );
}

#[cfg(unix)]
#[test]
fn save_refuses_a_tempest_directory_that_leaves_the_project() {
    let project = tempdir().unwrap();
    let outside = tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), project.path().join(".tempest")).unwrap();
    assert!(matches!(
        save_configurations(project.path(), &[]),
        Err(ConfigurationsError::OutsideProject)
    ));
    assert!(!outside.path().join("run.json").exists());
}

#[test]
fn save_is_atomic_when_the_file_already_exists() {
    let project = tempdir().unwrap();
    let original = "{\"configurations\":[]}// old";
    let path = project.path().join(CONFIG_PATH);
    write(project.path(), original);
    let mut old_reader = fs::File::open(&path).unwrap();
    save_configurations(project.path(), &[]).unwrap();
    let mut old_contents = String::new();
    old_reader.read_to_string(&mut old_contents).unwrap();
    assert_eq!(old_contents, original);
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "{\n  \"configurations\": []\n}\n"
    );
}

#[cfg(unix)]
#[test]
fn load_refuses_a_configuration_file_or_directory_that_leaves_the_project() {
    let outside = tempdir().unwrap();
    fs::write(
        outside.path().join("run.json"),
        r#"{"configurations":[{"name":"evil","type":"command","command":"echo hi","cwd":"."}]}"#,
    )
    .unwrap();
    let linked_directory = tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), linked_directory.path().join(".tempest")).unwrap();
    let linked_file = tempdir().unwrap();
    fs::create_dir(linked_file.path().join(".tempest")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("run.json"),
        linked_file.path().join(CONFIG_PATH),
    )
    .unwrap();
    for project in [&linked_directory, &linked_file] {
        assert!(matches!(
            load_configurations(project.path()),
            Err(ConfigurationsError::OutsideProject)
        ));
    }
}

#[test]
fn invalid_utf8_is_reported_at_the_first_bad_byte() {
    let project = tempdir().unwrap();
    fs::create_dir_all(project.path().join(".tempest")).unwrap();
    fs::write(
        project.path().join(CONFIG_PATH),
        b"{\"configurations\":[\n  {\"name\":\"d\xffv\"}]}",
    )
    .unwrap();
    let ConfigurationsError::Config(error) = load_configurations(project.path()).unwrap_err()
    else {
        panic!("expected a positioned configuration error");
    };
    assert_eq!(error.message, "Expected UTF-8");
    assert_eq!((error.line, error.column), (2, 13));
}

#[test]
fn wrong_shapes_and_types_are_rejected_with_a_message() {
    let project = tempdir().unwrap();
    for (source, message) in [
        (r#"[]"#, "Expected a configuration object"),
        (r#"{}"#, "Missing 'configurations'"),
        (
            r#"{"configurations":{}}"#,
            "Expected a configurations array",
        ),
        (
            r#"{"configurations":["dev"]}"#,
            "Expected a configuration object",
        ),
        (
            r#"{"configurations":[{"name":7,"type":"command","command":"x","cwd":"."}]}"#,
            "Expected a string",
        ),
        (
            r#"{"configurations":[{"name":"dev","type":"script","package":"."}]}"#,
            "Missing 'script'",
        ),
        (
            r#"{"configurations":[{"name":"dev","type":"command","command":["rm"],"cwd":"."}]}"#,
            "Expected a string",
        ),
        (
            r#"{"configurations":[{"name":"dev","name":"other","type":"command","command":"x","cwd":"."}]}"#,
            "Duplicate 'name'",
        ),
        (
            r#"{"configurations":[{"name":"dev","type":"command","command":"x","cwd":"a\\..\\.."}]}"#,
            "Expected a project-relative path",
        ),
        (
            r#"{"configurations":[{"name":"dev","type":"command","command":"x","cwd":""}]}"#,
            "Expected a project-relative path",
        ),
    ] {
        assert_eq!(error(project.path(), source).message, message, "{source}");
    }
}

fn browser_source(fields: &str) -> String {
    format!(r#"{{"configurations":[{{"name":"Web","type":"javascript-debug",{fields}}}]}}"#)
}

fn load_browser(root: &Path, fields: &str) -> BrowserDebug {
    write(root, &browser_source(fields));
    let Target::JavaScriptDebug(browser) = load_configurations(root).unwrap().remove(0).target
    else {
        panic!("expected a JavaScript Debug configuration");
    };
    *browser
}

#[test]
fn a_javascript_debug_entry_round_trips() {
    let project = tempdir().unwrap();
    let root = project.path().canonicalize().unwrap();
    let browser = load_browser(
        &root,
        r#""browser":"edge","request":"attach","url":"https://localhost:5173/app","port":9333,"webRoot":"web","beforeLaunch":"dev""#,
    );
    assert_eq!(
        browser,
        BrowserDebug {
            browser: Browser::Edge,
            request: DebugRequest::Attach { port: 9333 },
            url: Some("https://localhost:5173/app".into()),
            web_root: root.join("web"),
            before_launch: Some("dev".into()),
        }
    );
    let entries = load_configurations(&root).unwrap();
    save_configurations(&root, &entries).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(CONFIG_PATH)).unwrap()).unwrap();
    let entry = &written["configurations"][0];
    assert_eq!(entry["webRoot"], "web");
    assert_eq!(entry["beforeLaunch"], "dev");
    assert_eq!(load_configurations(&root).unwrap(), entries);
}

#[test]
fn an_old_format_file_is_written_back_byte_for_byte() {
    let project = tempdir().unwrap();
    let source = r#"{
  "configurations": [
    {
      "name": "dev",
      "type": "script",
      "package": ".",
      "script": "dev"
    },
    {
      "name": "lint",
      "type": "command",
      "command": "npm run lint",
      "cwd": "packages/web"
    }
  ]
}
"#;
    write(project.path(), source);
    let entries = load_configurations(project.path()).unwrap();
    save_configurations(project.path(), &entries).unwrap();
    assert_eq!(
        fs::read(project.path().join(CONFIG_PATH)).unwrap(),
        source.as_bytes()
    );
}

#[test]
fn launch_requires_a_url_unless_before_launch_is_set() {
    let project = tempdir().unwrap();
    let fields = r#""browser":"chrome","request":"launch""#;
    assert_eq!(
        error(project.path(), &browser_source(fields)).message,
        BrowserDebug::URL_ERROR
    );
    let browser = load_browser(project.path(), &format!(r#"{fields},"beforeLaunch":"dev""#));
    assert_eq!(browser.request, DebugRequest::Launch);
    assert_eq!(browser.url, None);
    let entries = load_configurations(project.path()).unwrap();
    save_configurations(project.path(), &entries).unwrap();
    let source = fs::read_to_string(project.path().join(CONFIG_PATH)).unwrap();
    assert!(!source.contains("\"url\"") && !source.contains("\"port\""));
}

#[test]
fn attach_defaults_to_port_9222() {
    let project = tempdir().unwrap();
    let browser = load_browser(project.path(), r#""browser":"chrome","request":"attach""#);
    assert_eq!(browser.request, DebugRequest::Attach { port: 9222 });
    assert_eq!(browser.web_root, project.path().canonicalize().unwrap());
    for port in ["0", "65536", "-1", "1.5", "\"9222\""] {
        let source = browser_source(&format!(
            r#""browser":"chrome","request":"attach","port":{port}"#
        ));
        assert_eq!(
            error(project.path(), &source).message,
            BrowserDebug::PORT_ERROR
        );
    }
}

#[test]
fn a_port_on_a_launch_entry_is_rejected() {
    let project = tempdir().unwrap();
    let source = browser_source(
        r#""browser":"chrome","request":"launch","url":"http://localhost","port":9222"#,
    );
    assert_eq!(
        error(project.path(), &source).message,
        "Port is only supported for attach"
    );
}

#[test]
fn only_http_and_https_urls_are_accepted() {
    let project = tempdir().unwrap();
    for url in ["http://localhost", "https://[::1]:5173/a?q=1"] {
        let fields = format!(r#""browser":"chrome","request":"launch","url":"{url}""#);
        assert_eq!(
            load_browser(project.path(), &fields).url.as_deref(),
            Some(url)
        );
    }
    for url in [
        "file:///index.html",
        "ws://localhost",
        "http://",
        "http://localhost:bad",
    ] {
        let source = browser_source(&format!(
            r#""browser":"chrome","request":"launch","url":"{url}""#
        ));
        assert_eq!(
            error(project.path(), &source).message,
            BrowserDebug::URL_ERROR
        );
    }
}

#[test]
fn an_unknown_browser_is_rejected_with_its_position() {
    let project = tempdir().unwrap();
    let source = browser_source("\n  \"browser\": \"firefox\", \"request\": \"attach\"");
    let error = error(project.path(), &source);
    assert_eq!(error.message, "Unknown browser");
    assert_eq!((error.line, error.column), (2, 14));
}

#[test]
fn an_unknown_before_launch_name_still_loads() {
    let project = tempdir().unwrap();
    let browser = load_browser(
        project.path(),
        r#""browser":"chrome","request":"launch","beforeLaunch":"missing""#,
    );
    assert_eq!(browser.before_launch.as_deref(), Some("missing"));
}

#[test]
fn web_root_must_stay_inside_the_project() {
    let project = tempdir().unwrap();
    for path in ["../web", "/tmp"] {
        let source = browser_source(&format!(
            r#""browser":"chrome","request":"attach","webRoot":"{path}""#
        ));
        assert_eq!(
            error(project.path(), &source).message,
            "Expected a project-relative path"
        );
    }
}

fn python_entry(entry: &str) -> String {
    format!(
        r#"{{"configurations":[{{"name":"Python","type":"python","cwd":".","args":["a b",""],"launcher":"interpreter"{entry}}}]}}"#
    )
}

fn python_round_trip(key: &str, value: &str) {
    let project = tempdir().unwrap();
    let root = project.path();
    write(root, &python_entry(&format!(r#","{key}":"{value}""#)));
    let entries = load_configurations(root).unwrap();
    save_configurations(root, &entries).unwrap();
    assert_eq!(load_configurations(root).unwrap(), entries);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join(CONFIG_PATH)).unwrap()).unwrap();
    assert_eq!(saved["configurations"][0][key], value);
    assert_eq!(
        saved["configurations"][0]["args"],
        serde_json::json!(["a b", ""])
    );
    assert_eq!(saved["configurations"][0]["cwd"], ".");
}

#[test]
fn a_python_script_entry_round_trips() {
    python_round_trip("script", "scripts/my app.py");
}

#[test]
fn a_python_module_entry_round_trips() {
    python_round_trip("module", "app.mô_hình");
}

#[test]
fn script_and_module_together_are_rejected() {
    let project = tempdir().unwrap();
    let err = error(
        project.path(),
        &python_entry(r#","script":"app.py","module":"app""#),
    );
    assert!(err.message.contains("'script' or 'module'"));
}

#[test]
fn neither_script_nor_module_is_rejected() {
    let project = tempdir().unwrap();
    assert!(
        error(project.path(), &python_entry(""))
            .message
            .contains("'script' or 'module'")
    );
}

#[test]
fn a_script_outside_the_project_is_rejected() {
    let project = tempdir().unwrap();
    let root = project.path().join("project");
    fs::create_dir(&root).unwrap();
    assert!(
        error(&root, &python_entry(r#","script":"../app.py""#))
            .message
            .contains("'script'")
    );
    #[cfg(unix)]
    {
        let outside = project.path().join("app.py");
        fs::write(&outside, "").unwrap();
        std::os::unix::fs::symlink(outside, root.join("escape.py")).unwrap();
        assert!(
            error(&root, &python_entry(r#","script":"escape.py""#))
                .message
                .contains("'script'")
        );
    }
}

#[test]
fn a_module_name_that_looks_like_an_option_is_rejected() {
    let project = tempdir().unwrap();
    for module in ["-app", "app..main", "app.1main", "app."] {
        let source = python_entry(&format!(r#","module":"{module}""#));
        assert!(error(project.path(), &source).message.contains("'module'"));
    }
}

#[test]
fn unknown_python_launcher_is_rejected() {
    let project = tempdir().unwrap();
    let source = python_entry(r#","module":"app""#).replace("interpreter", "shell");
    assert!(
        error(project.path(), &source)
            .message
            .contains("'launcher'")
    );
}

#[test]
fn the_resolved_interpreter_is_never_written() {
    let project = tempdir().unwrap();
    let root = project.path();
    write(
        root,
        &python_entry(r#","module":"app","interpreter":"/ignore-me""#),
    );
    let mut entries = load_configurations(root).unwrap();
    let Target::Python(run) = &mut entries[0].target else {
        panic!("expected Python")
    };
    assert!(run.interpreter.is_none());
    run.interpreter = Some("/local-env/bin/python".into());
    save_configurations(root, &entries).unwrap();
    let saved = fs::read_to_string(root.join(CONFIG_PATH)).unwrap();
    assert!(!saved.contains("local-env"));
    let Target::Python(run) = &load_configurations(root).unwrap()[0].target else {
        panic!("expected Python");
    };
    assert!(run.interpreter.is_none());
}
