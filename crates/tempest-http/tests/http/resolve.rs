use std::{fs, time::Duration};

use tempest_http::{
    Environments, RedirectPolicy, ResolveContext, ResolveError, ResolvedRequest, SensitiveField,
    Variables, parse, resolve,
};
use tempest_project::TrustStore;
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    app: TempDir,
    globals: Variables,
    request_variables: Variables,
}

impl Fixture {
    fn new(trusted: bool) -> Self {
        let root = TempDir::new().unwrap();
        let app = TempDir::new().unwrap();
        fs::create_dir(root.path().join(".tempest")).unwrap();
        fs::create_dir(root.path().join("requests")).unwrap();
        if trusted {
            TrustStore::load(app.path()).trust(root.path()).unwrap();
        }
        Self {
            root,
            app,
            globals: Variables::new(),
            request_variables: Variables::new(),
        }
    }

    fn environments(&self) -> Environments {
        Environments::load(self.root.path(), self.app.path()).unwrap()
    }

    fn shared(&self, contents: &str) {
        fs::write(self.root.path().join(".tempest/http-env.json"), contents).unwrap();
    }

    fn private(&self, contents: &str) {
        let env = self.environments();
        let path = env.private_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn resolve(&self, source: &str) -> Result<ResolvedRequest, ResolveError> {
        let mut parsed = parse(source);
        let request = parsed.requests.remove(0).request.unwrap();
        resolve(
            &request,
            &ResolveContext {
                project_root: self.root.path(),
                request_file: &self.root.path().join("requests/requests.http"),
                trust: &TrustStore::load(self.app.path()),
                environment: "test",
                environments: &self.environments(),
                file_variables: &parsed.variables,
                globals: &self.globals,
                request_variables: &self.request_variables,
            },
        )
    }
}

#[test]
fn applies_the_documented_precedence() {
    let mut f = Fixture::new(false);
    f.shared(r#"{"test":{"a":"skip","b":"skip","c":"skip","d":"skip","e":"shared"}}"#);
    f.private(r#"{"test":{"a":"skip","b":"skip","c":"skip","d":"private"}}"#);
    f.globals
        .extend([("a".into(), "skip".into()), ("b".into(), "global".into())]);
    f.request_variables.insert("a".into(), "request".into());
    let req = f.resolve("@a = skip\n@b = skip\n@c = file\nGET http://example.invalid/{{a}}/{{b}}/{{c}}/{{d}}/{{e}}").unwrap();
    assert_eq!(req.url.path(), "/request/global/file/private/shared");
}

#[test]
fn expands_each_builtin() {
    let request = Fixture::new(false)
        .resolve("POST http://example.invalid\n\n{{$uuid}} {{$timestamp}} {{$randomInt}}")
        .unwrap();
    let parts: Vec<_> = std::str::from_utf8(&request.body)
        .unwrap()
        .split_whitespace()
        .collect();
    assert_eq!(parts[0].len(), 36);
    assert_eq!(&parts[0][14..15], "4");
    assert!(parts[1].parse::<u64>().unwrap() > 0);
    assert!(parts[2].parse::<u32>().unwrap() < 1000);
}

#[test]
fn lists_every_unresolved_name_and_the_private_env_path() {
    let f = Fixture::new(false);
    let error = f
        .resolve("POST http://{{host}}\nX-Test: {{header}}\n\n{{body}}")
        .unwrap_err();
    assert!(
        matches!(error, ResolveError::Unresolved { names, private_env }
        if names == ["body", "header", "host"] && private_env == f.environments().private_path())
    );
}

#[test]
fn records_spans_filled_from_private_values() {
    let f = Fixture::new(false);
    f.private(r#"{"test":{"value":"a b"}}"#);
    let req = f
        .resolve(
            "POST http://example.invalid/{{value}}\nX-Key: pre{{value}}post\n\npre{{value}}post",
        )
        .unwrap();
    let fields = [
        req.url.as_str().as_bytes(),
        req.headers[0].1.as_bytes(),
        req.body.as_ref(),
    ];
    for ((span, actual), (field, expected)) in req.sensitive.iter().zip(fields).zip([
        (SensitiveField::Url, b"a%20b".as_slice()),
        (SensitiveField::Header(0), b"a b".as_slice()),
        (SensitiveField::Body, b"a b".as_slice()),
    ]) {
        assert_eq!(span.field, field);
        assert_eq!(&actual[span.range.clone()], expected);
        assert_eq!(span.names, ["value"]);
    }
    assert_eq!(req.sensitive.len(), 3);
}

#[test]
fn includes_a_body_file_inside_the_project() {
    let f = Fixture::new(true);
    fs::write(f.root.path().join("requests/data.bin"), b"\x00\xff").unwrap();
    let req = f
        .resolve("POST http://example.invalid\n\n< ./data.bin")
        .unwrap();
    assert_eq!(req.body.as_ref(), b"\x00\xff");
}

#[test]
fn refuses_an_include_that_escapes_the_project() {
    let f = Fixture::new(true);
    let outside = f.app.path().join("data");
    fs::write(&outside, b"outside").unwrap();
    let relative = format!(
        "../../{}/data",
        f.app.path().file_name().unwrap().to_string_lossy()
    );
    assert!(matches!(
        f.resolve(&format!("POST http://example.invalid\n\n< {relative}")),
        Err(ResolveError::IncludeOutsideProject(_))
    ));
}

#[cfg(unix)]
#[test]
fn refuses_an_include_through_a_symlink_out_of_the_project() {
    let f = Fixture::new(true);
    let outside = f.app.path().join("data");
    fs::write(&outside, b"outside").unwrap();
    std::os::unix::fs::symlink(&outside, f.root.path().join("requests/data")).unwrap();
    assert!(matches!(
        f.resolve("POST http://example.invalid\n\n< ./data"),
        Err(ResolveError::IncludeOutsideProject(_))
    ));
}

#[test]
fn refuses_includes_for_an_untrusted_project() {
    assert!(matches!(
        Fixture::new(false).resolve("POST http://example.invalid\n\n< ./data"),
        Err(ResolveError::UntrustedInclude)
    ));
}

#[test]
fn refuses_an_oversized_include() {
    let f = Fixture::new(true);
    fs::File::create(f.root.path().join("requests/data"))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    assert!(matches!(
        f.resolve("POST http://example.invalid\n\n< ./data"),
        Err(ResolveError::IncludeTooLarge(_))
    ));
}

#[test]
fn maps_directives_to_run_options() {
    let request = Fixture::new(false).resolve("# @timeout 250\n# @connect-timeout 2s\n# @no-redirect\n# @no-log\nGET http://example.invalid").unwrap();
    assert_eq!(request.options.connect_timeout, Duration::from_secs(2));
    assert_eq!(request.options.idle_timeout, Duration::from_secs(250));
    assert_eq!(request.options.redirects, RedirectPolicy::Off);
    assert!(request.options.no_log);
}

#[test]
fn takes_tls_options_only_from_the_private_environment() {
    let f = Fixture::new(false);
    f.shared(r#"{"test":{"verify":false}}"#);
    assert!(f.resolve("GET http://example.invalid").unwrap().tls.verify);
    f.private(r#"{"test":{"$tls":{"verify":false}}}"#);
    assert!(!f.resolve("GET http://example.invalid").unwrap().tls.verify);
}
