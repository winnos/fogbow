use std::time::{Duration, Instant};

use bytes::Bytes;
use hyper::{HeaderMap, StatusCode, Version};
use tempest_http::{
    CollectedResponse, Head, ScriptErrorKind, Timings, Variables, run_pre_request,
    run_response_handler,
};

fn response(body: impl Into<Bytes>, content_type: &str) -> CollectedResponse {
    let body = body.into();
    let mut headers = HeaderMap::new();
    headers.insert("content-type", content_type.parse().unwrap());
    headers.append("x-demo", "first".parse().unwrap());
    headers.append("x-demo", "second".parse().unwrap());
    CollectedResponse {
        head: Head {
            status: StatusCode::CREATED,
            version: Version::HTTP_11,
            headers,
            insecure: false,
        },
        bytes: body.len() as u64,
        body,
        truncated: false,
        timings: Timings {
            first_head: Duration::ZERO,
            total: Duration::ZERO,
        },
    }
}

fn script(source: &str) -> tempest_http::HandlerOutcome {
    run_response_handler(
        source,
        &mut Variables::new(),
        &response("text", "text/plain"),
    )
}

#[test]
fn passing_and_failing_tests_are_reported_by_name() {
    let result = script(
        r#"client.test("pass", () => {}); client.test("fail", () => { throw new Error("no"); });"#,
    );
    assert!(result.error.is_none());
    assert_eq!(
        result
            .tests
            .iter()
            .map(|r| (r.name.as_str(), r.passed))
            .collect::<Vec<_>>(),
        [("pass", true), ("fail", false)]
    );
}

#[test]
fn assert_failure_carries_its_message() {
    let result =
        script(r#"client.test("assertion", () => client.assert(false, "expected value"));"#);
    assert_eq!(result.tests[0].message.as_deref(), Some("expected value"));
    assert!(!result.tests[0].passed);
}

#[test]
fn reads_status_headers_and_content_type() {
    let outcome = script(
        r#"
        client.test("head", () => {
            client.assert(response.status === 201);
            client.assert(response.headers.valueOf("X-DEMO") === "first");
            client.assert(response.headers.valuesOf("x-demo").join(",") === "first,second");
            client.assert(response.contentType.mimeType === "text/plain");
            client.assert(response.contentType.charset === null);
            client.assert(response.headers.valueOf("missing") === null);
            client.assert(!response.truncated);
        });
    "#,
    );
    assert!(outcome.error.is_none());
    assert!(outcome.tests[0].passed, "{outcome:?}");
}

#[test]
fn parses_a_json_body_and_decodes_text() {
    for (body, content_type, expected) in [
        (
            r#"{"token":"one"}"#,
            "application/problem+json; charset=utf-8",
            "one",
        ),
        ("plain text", "text/plain", "plain text"),
        ("partial {", "application/json", "partial {"),
    ] {
        let outcome = run_response_handler(
            "client.log(typeof response.body === 'string' ? response.body : response.body.token)",
            &mut Variables::new(),
            &response(body.to_owned(), content_type),
        );
        assert!(outcome.error.is_none(), "{outcome:?}");
        assert_eq!(outcome.log, expected);
    }
    let outcome = run_response_handler(
        "client.log(response.body, response.contentType.charset);",
        &mut Variables::new(),
        &response(
            Bytes::from_static(b"caf\xe9"),
            "text/plain; charset=iso-8859-1",
        ),
    );
    assert!(outcome.error.is_none(), "{outcome:?}");
    assert_eq!(outcome.log, "café iso-8859-1");
}

#[test]
fn globals_set_in_one_block_are_visible_to_the_next() {
    let mut globals = Variables::new();
    let first = run_pre_request(
        "client.global.set('token', 12)",
        &mut globals,
        &mut Variables::new(),
    );
    assert!(first.globals_changed);
    let next = run_response_handler(
        "client.log(client.global.get('token')); client.global.clear('token'); client.assert(client.global.isEmpty());",
        &mut globals,
        &response("", "text/plain"),
    );
    assert_eq!(next.log, "12");
    assert!(next.globals_changed);
    assert!(next.error.is_none());
}

#[test]
fn pre_request_block_sets_request_variables() {
    let mut variables = Variables::new();
    let result = run_pre_request(
        "request.variables.set('id', 42); client.log(request.variables.get('id'));",
        &mut Variables::new(),
        &mut variables,
    );
    assert_eq!(variables["id"], "42");
    assert_eq!(result.log, "42");
}

#[test]
fn caps_captured_log_output() {
    let outcome = script("client.log('x'.repeat(65535)); client.log('é'); client.log('end');");
    assert_eq!(outcome.log.len(), 64 * 1024);
    assert!(outcome.error.is_none());
}

fn timeout(source: &str) {
    let start = Instant::now();
    let result = script(source);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(
        result.error.map(|error| error.kind),
        Some(ScriptErrorKind::Timeout)
    );
}

#[test]
fn an_endless_loop_ends_with_a_timeout() {
    timeout("while (true) {}");
}

#[test]
fn an_endless_promise_chain_ends_with_a_timeout() {
    timeout("function again() { Promise.resolve().then(again); } again();");
}

#[test]
fn catastrophic_regex_ends_with_a_timeout() {
    timeout("/^(a+)+$/.test('a'.repeat(38) + '!');");
}

#[test]
fn test_and_global_caps_are_enforced() {
    let tests = script("for (let i = 0; i <= 1000; i++) client.test('x', () => {});");
    assert_eq!(tests.tests.len(), 1_000);
    assert_eq!(tests.error.unwrap().kind, ScriptErrorKind::Limit);
    let long = script("client.test('x'.repeat(1025), () => {});");
    assert!(long.tests.is_empty());
    assert_eq!(long.error.unwrap().kind, ScriptErrorKind::Limit);
    let mut globals = Variables::new();
    let keys = run_pre_request(
        "for (let i = 0; i <= 256; i++) client.global.set('key' + i, 'x');",
        &mut globals,
        &mut Variables::new(),
    );
    assert_eq!(globals.len(), 256);
    assert_eq!(keys.error.unwrap().kind, ScriptErrorKind::Limit);
    let bytes = run_pre_request(
        "client.global.set('huge', 'x'.repeat(1048576));",
        &mut globals,
        &mut Variables::new(),
    );
    assert!(!globals.contains_key("huge"));
    assert_eq!(bytes.error.unwrap().kind, ScriptErrorKind::Limit);
}

#[test]
fn runaway_allocation_ends_with_a_memory_error() {
    let result =
        script("const buffers = []; while (true) buffers.push(new ArrayBuffer(1024 * 1024));");
    assert_eq!(result.error.unwrap().kind, ScriptErrorKind::MemoryLimit);
}

#[test]
fn deep_recursion_does_not_crash_the_process() {
    let result = script("function again() { again(); } again();");
    let error = result.error.unwrap();
    assert_eq!(error.kind, ScriptErrorKind::Thrown);
    assert!(
        error.message.contains("Maximum call stack size exceeded"),
        "{error:?}"
    );
}

#[test]
fn a_syntax_error_is_reported_without_running() {
    let result = script("client.log('should not run'); let = ;");
    assert_eq!(result.error.unwrap().kind, ScriptErrorKind::Syntax);
    assert!(result.log.is_empty());
}

#[test]
fn require_import_fetch_and_timers_are_undefined() {
    let result = script(
        r#"
        client.test("ambient surface", () => {
            for (const name of ["require", "import", "fetch", "setTimeout", "setInterval", "process", "os", "std", "request", "Atomics", "SharedArrayBuffer"]) {
                client.assert(typeof globalThis[name] === "undefined", name);
            }
        });
    "#,
    );
    assert!(result.tests[0].passed, "{result:?}");
}

#[test]
fn dynamic_import_is_rejected() {
    let result =
        script("import('std').then(() => client.log('loaded'), () => client.log('rejected'));");
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(result.log, "rejected");
}

#[test]
fn a_block_cannot_see_an_earlier_blocks_scope() {
    let mut globals = Variables::new();
    let mut variables = Variables::new();
    run_pre_request("globalThis.hidden = 42;", &mut globals, &mut variables);
    let result = run_pre_request(
        "client.log(typeof hidden); client.log(typeof response); client.log(typeof client.test);",
        &mut globals,
        &mut variables,
    );
    assert_eq!(result.log, "undefined\nundefined\nundefined");
}
