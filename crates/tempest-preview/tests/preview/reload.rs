use crate::support::{Sse, get, request, request_line, start};
use std::{fs, path::PathBuf};

const SCRIPT_TAG: &str = "<script src=\"/__tempest/reload.js\"></script>";

#[test]
fn delivers_a_notification_to_every_open_stream() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let mut first = Sse::open(&server);
    let mut second = Sse::open(&server);
    server.notify_reload(&["index.html".into()]);
    assert_eq!(first.paths(), ["index.html"]);
    assert_eq!(second.paths(), ["index.html"]);
}

#[test]
fn sends_root_relative_paths_as_a_json_list() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    server.notify_reload(&[PathBuf::from("sub").join("file \"1\".html"), "é.css".into()]);
    assert_eq!(stream.paths(), ["sub/file \"1\".html", "é.css"]);
}

#[test]
fn sends_an_empty_list_for_reload_everything() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    server.notify_reload(&[]);
    assert!(stream.paths().is_empty());
}

#[test]
fn serves_the_reload_script() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let response = get(&server, "/__tempest/reload.js");
    assert_eq!(response.status, 200);
    assert_eq!(
        response.headers["content-type"],
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        response.headers["cross-origin-resource-policy"],
        "same-origin"
    );
    let script = std::str::from_utf8(&response.body).unwrap();
    assert!(script.contains("new EventSource(\"/__tempest/reload\")"));
    assert!(script.contains("location.reload()"));
}

#[test]
fn injects_the_script_before_the_last_body_tag() {
    let root = tempfile::tempdir().unwrap();
    let page = "<body>first</body><body>last</BODY>\n";
    fs::write(root.path().join("index.html"), page).unwrap();
    let (server, _lock) = start(root.path());
    let response = get(&server, "/");
    let expected = format!("<body>first</body><body>last{SCRIPT_TAG}</BODY>\n");
    assert_eq!(response.body, expected.as_bytes());
    assert_eq!(
        response.headers["content-length"],
        expected.len().to_string()
    );
    let addr = server.addr();
    let head = request(addr, &request_line(addr, "HEAD", "/"));
    assert_eq!(head.status, 200);
    assert_eq!(head.headers["content-length"], expected.len().to_string());
    assert!(head.body.is_empty());
}

#[test]
fn appends_the_script_when_html_has_no_body_tag() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "<p>hello</p>").unwrap();
    let (server, _lock) = start(root.path());
    assert_eq!(
        get(&server, "/").body,
        format!("<p>hello</p>{SCRIPT_TAG}").as_bytes()
    );
}

#[test]
fn leaves_non_html_untouched() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("file.txt"), "<body>hello</body>").unwrap();
    let (server, _lock) = start(root.path());
    assert_eq!(get(&server, "/file.txt").body, b"<body>hello</body>");
}

#[test]
fn reserves_the_tempest_prefix_over_files() {
    let root = tempfile::tempdir().unwrap();
    let reserved = root.path().join("__tempest");
    fs::create_dir(&reserved).unwrap();
    for name in ["reload.js", "reload", "other.txt", "index.html"] {
        fs::write(reserved.join(name), "shadow").unwrap();
    }
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    server.notify_reload(&[]);
    assert!(stream.paths().is_empty());
    let script = get(&server, "/__tempest/reload.js");
    assert_eq!(script.status, 200);
    assert_ne!(script.body, b"shadow");
    for path in [
        "/__tempest/other.txt",
        "/__tempest/",
        "/%5F_tempest/other.txt",
    ] {
        assert_eq!(get(&server, path).status, 404, "{path}");
    }
}

#[test]
fn a_closed_stream_does_not_block_later_notifications() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let closed = Sse::open(&server);
    let mut open = Sse::open(&server);
    drop(closed);
    server.notify_reload(&["after.css".into()]);
    assert_eq!(open.paths(), ["after.css"]);
}

#[test]
fn ends_open_streams_when_the_server_drops() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let mut stream = Sse::open(&server);
    drop(server);
    assert!(stream.read_chunk().unwrap().is_none());
}

#[test]
fn injects_html_up_to_sixteen_mib_and_streams_larger_html_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let limit = 16 * 1024 * 1024;
    let page = vec![b'a'; limit + 1];
    fs::write(root.path().join("at-limit.html"), &page[..limit]).unwrap();
    fs::write(root.path().join("over-limit.html"), &page).unwrap();
    let (server, _lock) = start(root.path());
    let at_limit = get(&server, "/at-limit.html");
    assert_eq!(at_limit.status, 200);
    assert_eq!(&at_limit.body[..limit], &page[..limit]);
    assert_eq!(&at_limit.body[limit..], SCRIPT_TAG.as_bytes());
    let over_limit = get(&server, "/over-limit.html");
    assert_eq!(over_limit.status, 200);
    assert_eq!(
        over_limit.headers["content-type"],
        "text/html; charset=utf-8"
    );
    assert_eq!(over_limit.headers["content-length"], page.len().to_string());
    assert_eq!(over_limit.body, page);
}
