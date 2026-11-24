use crate::mime::mime_for;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use std::path::{Path, PathBuf};

const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Target {
    File { path: PathBuf, mime: &'static str },
    Redirect(String),
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    BadRequest,
    NotFound,
}

pub(crate) fn resolve(canonical_root: &Path, request_target: &str) -> Result<Target, Refusal> {
    let (path, query) = match request_target.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (request_target, None),
    };
    let relative = path.strip_prefix('/').ok_or(Refusal::BadRequest)?;
    let trailing_slash = path.ends_with('/');
    let mut joined = canonical_root.to_owned();
    let mut location = String::new();
    let mut hidden = false;
    let mut reserved = false;
    if path != "/" {
        for (index, raw) in relative
            .strip_suffix('/')
            .unwrap_or(relative)
            .split('/')
            .enumerate()
        {
            let segment = decode_segment(raw)?;
            hidden |= segment.starts_with('.');
            reserved |= index == 0 && segment == "__tempest" && relative.contains('/');
            joined.push(segment.as_ref());
            location.push('/');
            location.push_str(&encode_segment(&segment).to_string());
        }
    }
    if hidden || reserved {
        return Err(Refusal::NotFound);
    }

    let canonical = checked_path(canonical_root, &joined)?;
    let path = if canonical.is_dir() {
        if !trailing_slash {
            location.push('/');
            if let Some(query) = query {
                location.push('?');
                location.push_str(query);
            }
            return Ok(Target::Redirect(location));
        }
        checked_path(canonical_root, &canonical.join("index.html"))?
    } else if trailing_slash {
        return Err(Refusal::NotFound);
    } else {
        canonical
    };
    if !path.is_file() {
        return Err(Refusal::NotFound);
    }
    Ok(Target::File {
        mime: mime_for(&path),
        path,
    })
}

pub(crate) fn encode_segment(segment: &str) -> impl std::fmt::Display + '_ {
    utf8_percent_encode(segment, PATH_SEGMENT)
}

fn decode_segment(raw: &str) -> Result<std::borrow::Cow<'_, str>, Refusal> {
    for (index, _) in raw.match_indices('%') {
        let valid = raw
            .as_bytes()
            .get(index + 1..index + 3)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit));
        if !valid {
            return Err(Refusal::BadRequest);
        }
    }
    let decoded = percent_decode_str(raw)
        .decode_utf8()
        .map_err(|_| Refusal::BadRequest)?;
    if matches!(decoded.as_ref(), "" | "." | "..")
        || decoded.contains(['/', '\\', '\0'])
        || (cfg!(windows) && decoded.contains(':'))
    {
        return Err(Refusal::BadRequest);
    }
    Ok(decoded)
}

fn checked_path(root: &Path, path: &Path) -> Result<PathBuf, Refusal> {
    let path = path.canonicalize().map_err(|_| Refusal::NotFound)?;
    check_containment(root, &path)?;
    Ok(path)
}

pub(crate) fn check_containment(root: &Path, path: &Path) -> Result<(), Refusal> {
    let relative = path.strip_prefix(root).map_err(|_| Refusal::NotFound)?;
    if relative
        .components()
        .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
    {
        return Err(Refusal::NotFound);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        (dir, root)
    }

    fn file(path: PathBuf, mime: &'static str) -> Target {
        Target::File { path, mime }
    }

    #[test]
    fn serves_a_file_and_a_nested_file() {
        let (_dir, root) = root();
        fs::create_dir(root.join("sub")).unwrap();
        for name in ["a.txt", "sub/a b.txt"] {
            fs::write(root.join(name), "preview").unwrap();
            let url = format!("/{}", name.replace(' ', "%20"));
            assert_eq!(
                resolve(&root, &url),
                Ok(file(root.join(name), "text/plain; charset=utf-8"))
            );
        }
    }

    #[test]
    fn serves_index_html_for_a_directory_with_a_trailing_slash() {
        let (_dir, root) = root();
        fs::create_dir(root.join("sub")).unwrap();
        for (url, index) in [("/", "index.html"), ("/sub/", "sub/index.html")] {
            fs::write(root.join(index), "preview").unwrap();
            assert_eq!(
                resolve(&root, url),
                Ok(file(root.join(index), "text/html; charset=utf-8"))
            );
        }
    }

    #[test]
    fn redirects_a_directory_without_a_trailing_slash() {
        let (_dir, root) = root();
        fs::create_dir(root.join("sub dir")).unwrap();
        assert_eq!(
            resolve(&root, "/%73ub%20dir?x=1"),
            Ok(Target::Redirect("/sub%20dir/?x=1".into()))
        );
    }

    #[test]
    fn ignores_the_query_string() {
        let (_dir, root) = root();
        fs::write(root.join("a.txt"), "preview").unwrap();
        assert_eq!(
            resolve(&root, "/a.txt?anything=/../%GG"),
            Ok(file(root.join("a.txt"), "text/plain; charset=utf-8"))
        );
    }

    #[test]
    fn refuses_parent_segments_plain_and_encoded() {
        let (_dir, root) = root();
        for path in ["/../x", "/%2e%2e/x", "/a/%2E%2E/b", "/./x", "/%2e/x"] {
            assert_eq!(resolve(&root, path), Err(Refusal::BadRequest), "{path}");
        }
    }

    #[test]
    fn refuses_encoded_separators_and_nul() {
        let (_dir, root) = root();
        for path in ["/..%2fx", "/a%5cb", "/a%00"] {
            assert_eq!(resolve(&root, path), Err(Refusal::BadRequest), "{path}");
        }
    }

    #[test]
    fn refuses_invalid_percent_encoding() {
        let (_dir, root) = root();
        for path in ["/%", "/%f", "/%GG", "/%FF"] {
            assert_eq!(resolve(&root, path), Err(Refusal::BadRequest), "{path}");
        }
    }

    #[test]
    fn refuses_absolute_form_targets() {
        let (_dir, root) = root();
        for path in ["http://127.0.0.1/a", "a/b", "*"] {
            assert_eq!(resolve(&root, path), Err(Refusal::BadRequest), "{path}");
        }
    }

    #[test]
    fn refuses_empty_segments() {
        let (_dir, root) = root();
        for path in ["//", "//a", "/a//b", "/a//"] {
            assert_eq!(resolve(&root, path), Err(Refusal::BadRequest), "{path}");
        }
    }

    #[test]
    fn hides_dot_segments() {
        let (_dir, root) = root();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("a/.hidden")).unwrap();
        for path in [".git/config", ".env", "a/.hidden/x"] {
            fs::write(root.join(path), "hidden").unwrap();
            assert_eq!(resolve(&root, &format!("/{path}")), Err(Refusal::NotFound));
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlink_that_leaves_the_root() {
        let (_dir, root) = root();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "outside").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("alias")).unwrap();
        std::os::unix::fs::symlink(&secret, root.join("index.html")).unwrap();
        assert_eq!(resolve(&root, "/alias"), Err(Refusal::NotFound));
        assert_eq!(resolve(&root, "/"), Err(Refusal::NotFound));
    }

    #[cfg(unix)]
    #[test]
    fn follows_a_symlink_that_stays_inside_the_root() {
        let (_dir, root) = root();
        let path = root.join("real.txt");
        fs::write(&path, "preview").unwrap();
        std::os::unix::fs::symlink(&path, root.join("alias")).unwrap();
        assert_eq!(
            resolve(&root, "/alias"),
            Ok(file(path, "text/plain; charset=utf-8"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn hides_a_symlink_into_a_dot_directory() {
        let (_dir, root) = root();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "hidden").unwrap();
        std::os::unix::fs::symlink(root.join(".git"), root.join("alias")).unwrap();
        assert_eq!(resolve(&root, "/alias/config"), Err(Refusal::NotFound));
    }

    #[test]
    fn reports_a_missing_file() {
        let (_dir, root) = root();
        assert_eq!(resolve(&root, "/missing"), Err(Refusal::NotFound));
        assert_eq!(resolve(&root, "/"), Err(Refusal::NotFound));
    }
}
