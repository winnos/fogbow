use crate::support::{
    get, request, request_line, serialize_servers, start, wait_for_listener_to_close,
};
use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::Path,
    time::Duration,
};
use tempest_preview::{PORT_WINDOW, PreviewError, PreviewServer, preferred_port};

#[test]
fn serves_files_with_type_length_and_no_store() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("site.css"), "body {}").unwrap();
    let (server, _lock) = start(root.path());
    let response = get(&server, "/site.css?ignored=yes");
    assert_eq!(response.status, 200);
    assert_eq!(response.headers["content-type"], "text/css; charset=utf-8");
    assert_eq!(response.headers["content-length"], "7");
    assert_eq!(response.headers["cache-control"], "no-store");
    assert_eq!(response.headers["x-content-type-options"], "nosniff");
    assert_eq!(response.body, b"body {}");
}

#[test]
fn answers_head_without_a_body() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("file.txt"), "hello").unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    let response = request(addr, &request_line(addr, "HEAD", "/file.txt"));
    assert_eq!(response.status, 200);
    assert_eq!(
        response.headers["content-type"],
        "text/plain; charset=utf-8"
    );
    assert_eq!(response.headers["content-length"], "5");
    assert!(response.body.is_empty());
}

#[test]
fn rejects_other_methods_with_405_and_allow() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    let response = request(addr, &request_line(addr, "POST", "/"));
    assert_eq!(response.status, 405);
    assert_eq!(response.headers["allow"], "GET, HEAD");
}

#[test]
fn binds_only_the_ipv4_loopback_address() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    assert_eq!(server.addr().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert!(PORT_WINDOW.contains(&server.addr().port()));
    assert!(TcpStream::connect(server.addr()).is_ok());
}

#[test]
fn refuses_connections_on_a_non_loopback_address() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    // UDP connect chooses a local interface without sending a packet.
    if let Err(error) = probe.connect("192.0.2.1:9") {
        eprintln!("no route to choose a non-loopback interface: {error}");
        return;
    }
    let local = probe.local_addr().unwrap().ip();
    if local.is_loopback() || local.is_unspecified() {
        eprintln!("no non-loopback interface to check");
        return;
    }
    let addr = SocketAddr::new(local, server.addr().port());
    let error = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
}

#[test]
fn rejects_a_foreign_missing_or_wrong_port_host_with_421() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    let port = addr.port();
    let wrong = port + 1;
    for header in [
        String::new(),
        format!("Host: preview.example:{port}\r\n"),
        format!("Host: 127.0.0.1:{wrong}\r\n"),
        "Host: localhost\r\n".to_owned(),
        format!("Host: {addr}\r\nHost: preview.example:{port}\r\n"),
    ] {
        let raw = format!("GET / HTTP/1.1\r\n{header}Connection: close\r\n\r\n");
        assert_eq!(request(addr, &raw).status, 421, "{header:?}");
    }
}

#[test]
fn accepts_127_0_0_1_and_localhost_hosts() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    for host in [addr.to_string(), format!("localhost:{}", addr.port())] {
        let raw = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        assert_eq!(request(addr, &raw).status, 200);
        let raw = format!(
            "GET / HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(request(addr, &raw).status, 200);
    }
}

#[test]
fn refuses_a_foreign_origin_without_fetch_metadata() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    let raw = format!(
        "GET / HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://example.com\r\nConnection: close\r\n\r\n"
    );
    let response = request(addr, &raw);
    assert_eq!(response.status, 403);
    assert!(
        !response
            .headers
            .keys()
            .any(|name| name.starts_with("access-control-"))
    );
}

#[test]
fn refuses_traversal_over_the_wire() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("secret"), "outside marker").unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let (server, _lock) = start(&root);
    for target in [
        "/../secret",
        "/%2e%2e/secret",
        "/..%2fsecret",
        &format!("http://{}/secret", server.addr()),
    ] {
        let response = get(&server, target);
        assert_eq!(response.status, 400, "{target}");
        assert!(response.body.is_empty());
    }
}

#[test]
fn takes_the_preferred_port_and_returns_to_it_after_a_restart() {
    let root = tempfile::tempdir().unwrap();
    let preferred = preferred_port(&root.path().canonicalize().unwrap());
    let (first, _lock) = start(root.path());
    let selected = first.addr();
    if selected.port() == preferred {
        assert_eq!(selected, SocketAddr::from((Ipv4Addr::LOCALHOST, preferred)));
    }
    drop(first);
    wait_for_listener_to_close(selected);
    let second = PreviewServer::start(root.path()).unwrap();
    assert_eq!(second.addr(), selected);
}

#[test]
fn moves_to_the_next_slot_when_the_preferred_port_is_taken() {
    let root = tempfile::tempdir().unwrap();
    let _lock = serialize_servers();
    let (root, occupied, next) = (0..500)
        .find_map(|index| {
            let candidate = root.path().join(index.to_string());
            fs::create_dir(&candidate).unwrap();
            let port = preferred_port(&candidate.canonicalize().unwrap());
            let next = if port + 1 == PORT_WINDOW.end {
                PORT_WINDOW.start
            } else {
                port + 1
            };
            for port in [port, next] {
                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
                    return None;
                }
            }
            let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok()?;
            TcpListener::bind((Ipv4Addr::LOCALHOST, next)).ok()?;
            Some((candidate, occupied, next))
        })
        .expect("two consecutive free preview ports");
    let server = PreviewServer::start(&root).unwrap();
    assert_ne!(server.addr(), occupied.local_addr().unwrap());
    assert_eq!(server.addr().port(), next);
}

#[test]
fn stops_listening_when_dropped() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    assert!(TcpStream::connect(addr).is_ok());
    drop(server);
    wait_for_listener_to_close(addr);
}

#[test]
fn reports_a_missing_or_non_directory_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("file");
    assert!(
        matches!(PreviewServer::start(&root), Err(PreviewError::Root(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    fs::write(&root, "").unwrap();
    assert!(
        matches!(PreviewServer::start(&root), Err(PreviewError::Root(error)) if error.kind() == io::ErrorKind::NotADirectory)
    );
}

#[test]
fn builds_loopback_urls_for_relative_paths() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let base = format!("http://{}/", server.addr());
    assert_eq!(server.url(Path::new("")).unwrap().as_str(), base);
    let file = Path::new("assets").join("café #100%.html");
    assert_eq!(
        server.url(&file).unwrap().as_str(),
        format!("{base}assets/caf%C3%A9%20%23100%25.html"),
    );
    assert_eq!(
        server.url(Path::new("assets/")).unwrap().as_str(),
        format!("{base}assets/"),
    );
    for invalid in ["/etc/passwd", "../file", "nested/../../file"] {
        assert!(server.url(Path::new(invalid)).is_none(), "{invalid}");
    }
}

#[test]
fn refuses_cross_site_subresource_requests() {
    let root = tempfile::tempdir().unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    for site in ["cross-site", "same-site"] {
        for target in ["/", "/__tempest/reload", "/__tempest/reload.js"] {
            let raw = format!(
                "GET {target} HTTP/1.1\r\nHost: {addr}\r\nSec-Fetch-Site: {site}\r\nSec-Fetch-Mode: no-cors\r\nConnection: close\r\n\r\n"
            );
            assert_eq!(request(addr, &raw).status, 403, "{site} {target}");
        }
    }
}

#[test]
fn allows_top_level_navigation() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    for (site, mode) in [
        ("cross-site", "navigate"),
        ("same-origin", "cors"),
        ("none", "navigate"),
    ] {
        let raw = format!(
            "GET / HTTP/1.1\r\nHost: {addr}\r\nSec-Fetch-Site: {site}\r\nSec-Fetch-Mode: {mode}\r\nSec-Fetch-Dest: document\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(request(addr, &raw).status, 200, "{site} {mode}");
    }
}

#[test]
fn refuses_cross_site_framed_navigation() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    let raw = format!(
        "GET / HTTP/1.1\r\nHost: {addr}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\nSec-Fetch-Dest: iframe\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(request(addr, &raw).status, 403);
}

#[test]
fn sends_corp_same_origin() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    fs::create_dir(root.path().join("dir")).unwrap();
    let (server, _lock) = start(root.path());
    for (path, status) in [("/", 200), ("/dir", 302), ("/../x", 400), ("/missing", 404)] {
        let response = get(&server, path);
        assert_eq!(response.status, status);
        assert_eq!(
            response.headers["cross-origin-resource-policy"],
            "same-origin"
        );
    }
}

#[test]
fn redirects_with_an_encoded_location_and_no_store() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("some dir")).unwrap();
    let (server, _lock) = start(root.path());
    let response = get(&server, "/%73ome%20dir?x=1");
    assert_eq!(response.status, 302);
    assert_eq!(response.headers["location"], "/some%20dir/?x=1");
    assert_eq!(response.headers["cache-control"], "no-store");
    assert_eq!(get(&server, "//some%20dir").status, 400);
}

#[test]
fn streams_large_non_html_files_with_the_original_length() {
    let root = tempfile::tempdir().unwrap();
    let bytes: Vec<_> = (0..1_100_007).map(|index| (index % 251) as u8).collect();
    fs::write(root.path().join("data.bin"), &bytes).unwrap();
    let (server, _lock) = start(root.path());
    let response = get(&server, "/data.bin");
    assert_eq!(response.status, 200);
    assert_eq!(response.headers["content-type"], "application/octet-stream");
    assert_eq!(response.headers["content-length"], bytes.len().to_string());
    assert_eq!(response.body, bytes);
}

#[cfg(unix)]
#[test]
fn refuses_a_directory_symlink_that_leaves_the_root() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.txt"), "outside marker").unwrap();
    fs::write(outside.join("index.html"), "outside marker").unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
    let (server, _lock) = start(&root);
    for target in ["/escape/secret.txt", "/escape/", "/escape/index.html"] {
        let response = get(&server, target);
        assert_eq!(response.status, 404, "{target}");
        assert!(response.body.is_empty(), "{target}");
    }
}

#[cfg(unix)]
#[test]
fn refuses_a_symlink_created_after_the_server_started() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("secret.txt"), "outside marker").unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("late.txt"), "inside").unwrap();
    let (server, _lock) = start(&root);
    assert_eq!(get(&server, "/late.txt").body, b"inside");
    fs::remove_file(root.join("late.txt")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("late.txt")).unwrap();
    let response = get(&server, "/late.txt");
    assert_eq!(response.status, 404);
    assert!(response.body.is_empty());
}

#[test]
fn refuses_double_encoded_overlong_and_backslash_traversal() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("secret"), "outside marker").unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let (server, _lock) = start(&root);
    for (target, status) in [
        // Decoded once, these name a literal "%2e%2e" segment that does not exist.
        ("/%252e%252e/secret", 404),
        ("/%252e%252e%252fsecret", 404),
        ("/%2E%2e/secret", 400),
        ("/%c0%ae%c0%ae/secret", 400),
        ("/..%5csecret", 400),
        ("/..%5Csecret", 400),
        ("/.%2e/secret", 400),
        ("/%2e./secret", 400),
    ] {
        let response = get(&server, target);
        assert_eq!(response.status, status, "{target}");
        assert!(response.body.is_empty(), "{target}");
    }
}

#[test]
fn rejects_rebinding_and_alias_host_headers_on_every_route() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    let (server, _lock) = start(root.path());
    let addr = server.addr();
    let port = addr.port();
    for host in [
        format!("[::1]:{port}"),
        format!("0.0.0.0:{port}"),
        format!("127.1:{port}"),
        format!("127.0.0.2:{port}"),
        format!("localhost.:{port}"),
        format!("127.0.0.1.attacker.example:{port}"),
        format!("user@127.0.0.1:{port}"),
        "127.0.0.1".to_owned(),
        format!("127.0.0.1:{port}0"),
    ] {
        for target in [
            "/",
            "/index.html",
            "/__tempest/reload",
            "/__tempest/reload.js",
        ] {
            let raw = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
            let response = request(addr, &raw);
            assert_eq!(response.status, 421, "{host} {target}");
            assert!(response.body.is_empty(), "{host} {target}");
        }
    }
}

#[test]
fn two_servers_for_the_same_root_take_different_ports() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("index.html"), "hello").unwrap();
    let (first, _lock) = start(root.path());
    let second = PreviewServer::start(root.path()).unwrap();
    assert_ne!(first.addr(), second.addr());
    for server in [&first, &second] {
        assert!(PORT_WINDOW.contains(&server.addr().port()));
        assert_eq!(get(server, "/").status, 200);
    }
    let addr = second.addr();
    drop(second);
    wait_for_listener_to_close(addr);
    assert_eq!(get(&first, "/").status, 200);
}
