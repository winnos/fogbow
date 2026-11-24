use bytes::Bytes;
use hyper::{Method, header};
use proptest::prelude::*;
use tempest_http::{Body, CurlError, RedirectPolicy, export_curl, import_curl, parse};

use crate::stream::request;

fn imported(command: &str) -> tempest_http::ParsedRequest {
    parse(&import_curl(command).unwrap())
        .requests
        .remove(0)
        .request
        .unwrap()
}

#[test]
fn imports_method_headers_and_data() {
    let req = imported(
        r#"curl -X PUT -H "X-Name: value" --url https://example.invalid --data-binary "hello" -A 'test agent' -e https://referer.invalid -b session=test -L"#,
    );
    assert_eq!(req.method, Method::PUT);
    assert_eq!(req.body, Body::Text("hello".into()));
    assert_eq!(
        req.headers,
        [
            (
                "x-name".parse::<hyper::header::HeaderName>().unwrap(),
                "value".into()
            ),
            (header::USER_AGENT, "test agent".into()),
            (header::REFERER, "https://referer.invalid".into()),
            (header::COOKIE, "session=test".into()),
            (
                header::CONTENT_TYPE,
                "application/x-www-form-urlencoded".into()
            ),
        ]
    );
    assert!(!req.directives.no_redirect);
    assert_eq!(
        imported("curl -I https://example.invalid").method,
        Method::HEAD
    );
}

#[test]
fn data_implies_post_and_joins_repeats() {
    let req = imported(
        "curl https://example.invalid -d 'a=1' --data 'b=2' --data-raw '@c=3' --data-ascii 'd=4'",
    );
    assert_eq!(req.method, Method::POST);
    assert_eq!(req.body, Body::Text("a=1&b=2&@c=3&d=4".into()));
}

#[test]
fn data_defaults_to_a_form_content_type_unless_overridden_or_moved_to_query() {
    let req = imported("curl -d 'x=1' https://example.invalid");
    assert_eq!(
        req.headers,
        [(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded".into()
        )]
    );
    let req = imported("curl -d 'x=1' -H 'Content-Type: text/plain' https://example.invalid");
    assert_eq!(req.headers, [(header::CONTENT_TYPE, "text/plain".into())]);
    let req = imported("curl -G -d 'x=1' https://example.invalid");
    assert!(req.headers.is_empty());
}

#[test]
fn repeated_json_flags_concatenate_fragments() {
    let req = imported("curl --json '[1' --json ',2]' https://example.invalid");
    assert_eq!(req.body, Body::Text("[1,2]".into()));
    let req = imported("curl --json 'A' -d 'B' --json 'C' https://example.invalid");
    assert_eq!(req.body, Body::Text("A&BC".into()));
}

#[test]
fn get_flag_moves_data_into_the_query() {
    let req = imported("curl -G 'https://example.invalid/search?a=1' -d 'b=hello world'");
    assert_eq!(req.method, Method::GET);
    assert_eq!(
        req.url,
        "https://example.invalid/search?a=1&b=hello%20world"
    );
    assert_eq!(req.body, Body::Empty);
}

#[test]
fn json_flag_sets_both_headers() {
    let req = imported(r#"curl --json '{"hello":"there"}' https://example.invalid"#);
    assert_eq!(req.method, Method::POST);
    assert_eq!(
        req.headers,
        [
            (header::CONTENT_TYPE, "application/json".into()),
            (header::ACCEPT, "application/json".into())
        ]
    );
    assert_eq!(req.body, Body::Text(r#"{"hello":"there"}"#.into()));
    let overridden =
        imported(r#"curl --json '{}' -H 'Accept: text/plain' https://example.invalid"#);
    assert_eq!(
        overridden.headers,
        [
            (header::ACCEPT, "text/plain".into()),
            (header::CONTENT_TYPE, "application/json".into()),
        ]
    );
}

#[test]
fn user_flag_becomes_a_basic_header() {
    let req = imported("curl https://example.invalid -u 'aladdin:open sesame'");
    assert_eq!(
        req.headers[0],
        (
            header::AUTHORIZATION,
            "Basic YWxhZGRpbjpvcGVuIHNlc2FtZQ==".into()
        )
    );
}

#[test]
fn absent_location_flag_disables_redirects() {
    let text = import_curl("curl https://example.invalid -sS --compressed").unwrap();
    assert!(text.contains("# @no-redirect"));
    assert!(text.contains("# Ignored cURL flags -s, -S, --compressed"));
    assert!(
        imported("curl https://example.invalid")
            .directives
            .no_redirect
    );
}

#[test]
fn insecure_flag_becomes_a_comment() {
    let text = import_curl("curl -k https://example.invalid").unwrap();
    assert!(
        text.contains("# TLS verification is controlled by $tls.verify in http-env.private.json.")
    );
}

#[test]
fn keeps_the_original_command_as_comments() {
    let command = "curl  --url 'https://example.invalid' -H \"X-Original: Value\"";
    let text = import_curl(command).unwrap();
    assert!(text.starts_with(&format!("# {command}\n")));
}

#[test]
fn comments_redact_credentials_and_the_request_keeps_them() {
    let command = r#"curl https://example.invalid -H 'Authorization: Bearer first-fixture' \
    -HCOOKIE:second-fixture --user='demo:third-fixture' --cookie 'id=fourth-fixture' -u 'demo:fifth-fixture' -b'id=sixth-fixture'"#;
    let text = import_curl(command).unwrap();
    let comments: Vec<_> = text.lines().filter(|line| line.starts_with("# ")).collect();
    assert_eq!(
        comments[0],
        "# curl https://example.invalid -H 'Authorization: <redacted>' \\"
    );
    assert!(
        comments[1]
            .starts_with("#     -H'COOKIE: <redacted>' --user='<redacted>' --cookie '<redacted>'")
    );
    assert_eq!(comments[1].matches("<redacted>").count(), 5);
    for token in [
        "first-fixture",
        "second-fixture",
        "third-fixture",
        "fourth-fixture",
        "fifth-fixture",
        "sixth-fixture",
    ] {
        assert!(!comments.iter().any(|line| line.contains(token)));
    }
    let req = imported(command);
    assert_eq!(req.headers[0].1, "Bearer first-fixture");
    assert_eq!(req.headers[1].1, "second-fixture");
    assert!(req.headers[2].1.starts_with("Basic "));
    assert_eq!(req.headers[3].1, "id=fourth-fixture");
    assert!(req.headers[4].1.starts_with("Basic "));
    assert_eq!(req.headers[5].1, "id=sixth-fixture");
}

#[test]
fn handles_line_continuations_and_quotes() {
    let command = "curl \\\r\n  -XPOST \\\n  -H \"X-Name: don't\" \\\n  --data-raw 'it'\\''s fine' https://example.invalid";
    let req = imported(command);
    assert_eq!(req.method, Method::POST);
    assert_eq!(req.headers[0].1, "don't");
    assert_eq!(req.body, Body::Text("it's fine".into()));
}

#[test]
fn names_an_unsupported_flag() {
    assert_eq!(
        import_curl("curl https://example.invalid --output=file"),
        Err(CurlError::UnsupportedFlag("--output".into()))
    );
}

#[test]
fn the_imported_text_parses_back_to_the_same_request() {
    let req =
        imported("curl -L -X PATCH -H 'X-Demo: value' --data-raw 'text' https://example.invalid/r");
    assert_eq!(req.method, Method::PATCH);
    assert_eq!(req.url, "https://example.invalid/r");
    assert_eq!(req.headers[0].1, "value");
    assert_eq!(req.body, Body::Text("text".into()));
    assert!(!req.directives.no_redirect);
}

#[test]
fn refuses_bodies_that_would_turn_into_script_or_another_request() {
    for body in [
        "data\n### next\nGET https://example.invalid",
        "> {% client.log('try'); %}",
        "< ./file",
    ] {
        let quoted = body.replace('\'', "'\\''");
        assert_eq!(
            import_curl(&format!(
                "curl --data-raw '{quoted}' https://example.invalid"
            )),
            Err(CurlError::UnrepresentableBody)
        );
    }
}

#[test]
fn export_escapes_single_quotes() {
    let mut req = request("https://example.invalid/here's".into());
    req.method = Method::POST;
    req.headers
        .push(("x-test".parse().unwrap(), "it's".parse().unwrap()));
    req.body = Bytes::from_static(b"that's it");
    req.options.redirects = RedirectPolicy::Off;
    assert_eq!(
        export_curl(&req).unwrap(),
        r#"curl -X POST 'https://example.invalid/here'\''s' -H 'x-test: it'\''s' --data-raw 'that'\''s it'"#
    );
}

#[test]
fn export_never_contains_tls_options() {
    let mut req = request("https://example.invalid".into());
    req.tls.verify = false;
    req.tls.ca = Some("/ca-location".into());
    req.tls.client_cert = Some("/client-certificate".into());
    req.tls.client_key = Some("/client-key".into());
    let command = export_curl(&req).unwrap();
    assert_eq!(command, "curl -X GET 'https://example.invalid/' -L");
}

#[test]
fn export_renders_private_values_resolved_from_the_request_without_writes() {
    let project = tempfile::TempDir::new().unwrap();
    let app = tempfile::TempDir::new().unwrap();
    let env = tempest_http::Environments::load(project.path(), app.path()).unwrap();
    std::fs::create_dir_all(env.private_path().parent().unwrap()).unwrap();
    std::fs::write(env.private_path(), r#"{"test":{"local":"fixture-export"}}"#).unwrap();
    let env = tempest_http::Environments::load(project.path(), app.path()).unwrap();
    let file = parse("GET https://example.invalid/{{local}}\nX-Value: {{local}}");
    let vars = tempest_http::Variables::new();
    let resolved = tempest_http::resolve(
        file.requests[0].request.as_ref().unwrap(),
        &tempest_http::ResolveContext {
            project_root: project.path(),
            request_file: &project.path().join("sample.http"),
            trust: &tempest_project::TrustStore::load(app.path()),
            environment: "test",
            environments: &env,
            file_variables: &file.variables,
            globals: &vars,
            request_variables: &vars,
        },
    )
    .unwrap();
    let command = export_curl(&resolved).unwrap();
    assert_eq!(
        command,
        "curl -X GET 'https://example.invalid/fixture-export' -H 'x-value: fixture-export' -L"
    );
    assert_eq!(std::fs::read_dir(app.path()).unwrap().count(), 1);
}

proptest! {
    #[test]
    fn import_export_import_is_stable(path in "[a-z0-9]{1,30}", word in "[a-zA-Z0-9 ']{1,60}", follow: bool) {
        let escaped = word.replace('\'', "'\\''");
        let command = format!("curl -H 'X-Test: value' --data-raw 'x{escaped}x' 'https://example.invalid/{path}' {}", if follow { "-L" } else { "" });
        let first = imported(&command);
        let mut resolved = request(first.url.clone());
        resolved.method = first.method.clone();
        resolved.headers = first.headers.iter().map(|(name, value)| (name.clone(), value.parse().unwrap())).collect();
        let Body::Text(ref body) = first.body else { unreachable!() };
        resolved.body = Bytes::copy_from_slice(body.as_bytes());
        if first.directives.no_redirect { resolved.options.redirects = RedirectPolicy::Off; }
        let second = imported(&export_curl(&resolved).unwrap());
        prop_assert_eq!(first.method, second.method);
        prop_assert_eq!(first.url, second.url);
        prop_assert_eq!(first.headers, second.headers);
        prop_assert_eq!(first.body, second.body);
        prop_assert_eq!(first.directives.no_redirect, second.directives.no_redirect);
    }
}
