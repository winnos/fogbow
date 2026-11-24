use std::time::Duration;

use hyper::{Method, Version};
use proptest::prelude::*;
use tempest_http::{Body, ParseError, ParsedRequest, Unsupported, parse};

fn one(source: &str) -> ParsedRequest {
    parse(source).requests.remove(0).request.unwrap()
}

#[test]
fn splits_requests_on_separators() {
    let file = parse("GET http://a\n###\nPOST http://b\n\nhello\n###");
    assert_eq!(file.requests.len(), 2);
    assert_eq!(
        file.requests[1].request.as_ref().unwrap().body,
        Body::Text("hello".into())
    );
}

#[test]
fn names_a_request_from_its_separator_line() {
    assert_eq!(
        one("### health check\nGET http://a").name.as_deref(),
        Some("health check")
    );
}

#[test]
fn treats_a_bare_url_as_get() {
    let request = one("https://example.invalid HTTP/2");
    assert_eq!(request.method, Method::GET);
    assert_eq!(request.version, Some(Version::HTTP_2));
}

#[test]
fn joins_query_continuation_lines() {
    assert_eq!(one("GET http://a\n  ?q=1\n &r=2").url, "http://a?q=1&r=2");
}

#[test]
fn reads_headers_until_the_blank_line() {
    let request = one("GET http://a\r\nX-Foo: bar\r\n// comment\r\n\r\nx-test: text");
    assert_eq!(request.headers.len(), 1);
    assert_eq!(request.headers[0].0.as_str(), "x-foo");
    assert_eq!(request.headers[0].1, "bar");
    assert_eq!(request.body, Body::Text("x-test: text".into()));
}

#[test]
fn keeps_hash_lines_inside_a_body() {
    assert_eq!(
        one("POST http://a\n\n# sample\n// sample").body,
        Body::Text("# sample\n// sample".into())
    );
}

#[test]
fn preserves_body_line_endings_between_lines() {
    assert_eq!(
        one("POST http://a\r\n\r\nfirst\r\nsecond\r\n\r\n").body,
        Body::Text("first\r\nsecond".into())
    );
}

#[test]
fn trims_trailing_blank_body_lines() {
    assert_eq!(
        one("POST http://a\n\n  content  \n  \n\n").body,
        Body::Text("  content  ".into())
    );
}

#[test]
fn reads_each_directive() {
    let request = one(
        "### old\n# @name new\n// @no-log\n@no-redirect\n# @timeout 200ms\n@connect-timeout 1\nGET http://a",
    );
    assert_eq!(request.name.as_deref(), Some("new"));
    assert!(request.directives.no_log);
    assert!(request.directives.no_redirect);
    assert_eq!(request.directives.timeout, Some(Duration::from_millis(200)));
    assert_eq!(
        request.directives.connect_timeout,
        Some(Duration::from_secs(1))
    );
}

#[test]
fn reads_file_variables() {
    let file = parse("@host = http://a\n@empty =\n\nGET {{host}}");
    assert_eq!(file.variables["host"], "http://a");
    assert_eq!(file.variables["empty"], "");
}

#[test]
fn reads_pre_request_and_response_blocks() {
    let request = one("< {%\nclient.log('pre');\n%}\nGET http://a\n> {% client.log('post'); %}");
    assert_eq!(
        request.pre_request.as_deref().unwrap().trim(),
        "client.log('pre');"
    );
    assert_eq!(
        request.response_handler.as_deref().unwrap().trim(),
        "client.log('post');"
    );
}

#[test]
fn reads_a_body_file_include() {
    assert_eq!(
        one("POST http://a\n\n< ./some file.txt").body,
        Body::Include("./some file.txt".into())
    );
}

#[test]
fn reports_byte_spans_for_each_request() {
    let source = "# é\nGET http://a\n### 二\r\nGET http://b";
    let file = parse(source);
    let separator = source.find("###").unwrap();
    assert_eq!(file.requests[0].span, 0..separator);
    assert_eq!(file.requests[1].span, separator..source.len());
}

#[test]
fn rejects_an_unknown_method() {
    assert_eq!(
        parse("BOGUS http://a")
            .requests
            .remove(0)
            .request
            .unwrap_err(),
        ParseError::UnknownMethod("BOGUS".into())
    );
}

#[test]
fn reports_each_unsupported_construct() {
    for (source, unsupported) in [
        (
            "GET http://a/{{before.response.body.token}}",
            Unsupported::ResponseReference,
        ),
        (
            "GET http://a\n\n>> ./result",
            Unsupported::OutputRedirection,
        ),
        ("WEBSOCKET ws://a", Unsupported::WebSocket),
        ("GRAPHQL http://a", Unsupported::GraphQl),
        ("GRPC http://a", Unsupported::Grpc),
        (
            "POST http://a\nContent-Type: multipart/form-data",
            Unsupported::Multipart,
        ),
        ("<> previous", Unsupported::ResponseReference),
        ("GET http://a\n> ./handler.js", Unsupported::ExternalHandler),
    ] {
        let file = parse(source);
        assert_eq!(
            file.requests[0].request.as_ref().unwrap_err(),
            &ParseError::Unsupported(unsupported)
        );
    }
}

proptest! {
    #[test]
    fn never_panics_on_arbitrary_input(source: String) {
        for entry in parse(&source).requests {
            prop_assert!(source.get(entry.span).is_some());
        }
    }
}
