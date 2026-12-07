use std::borrow::Cow;

use crate::{Node, NodeKind, canonical_schema_uri};

use super::RetainedTree;

pub(crate) fn without_userinfo(text: &str) -> Cow<'_, str> {
    let uri = Uri::parse(text);
    let Some((userinfo, _)) = uri
        .authority
        .and_then(|authority| authority.rsplit_once('@'))
    else {
        return Cow::Borrowed(text);
    };
    let authority_start = uri.scheme.map_or(2, |scheme| scheme.len() + 3);
    let host_start = authority_start + userinfo.len() + 1;
    Cow::Owned(format!(
        "{}{}",
        &text[..authority_start],
        &text[host_start..]
    ))
}

/// URI references are resolved as strings. No resolver or I/O is involved.
pub(super) fn resolve(base: &str, reference: &str) -> String {
    let base = Uri::parse(base);
    let reference = Uri::parse(reference);
    let (authority, path, query) = if reference.scheme.is_some() || reference.authority.is_some() {
        (
            reference.authority,
            remove_dots(reference.path),
            reference.query,
        )
    } else if reference.path.is_empty() {
        (
            base.authority,
            base.path.to_owned(),
            reference.query.or(base.query),
        )
    } else if reference.path.starts_with('/') {
        (base.authority, remove_dots(reference.path), reference.query)
    } else {
        let prefix = if base.path.is_empty() && base.authority.is_some() {
            "/"
        } else {
            base.path
                .rsplit_once('/')
                .map_or("", |(prefix, _)| &base.path[..=prefix.len()])
        };
        (
            base.authority,
            remove_dots(&format!("{prefix}{}", reference.path)),
            reference.query,
        )
    };

    let mut resolved = String::new();
    if let Some(scheme) = reference.scheme.or(base.scheme) {
        resolved.push_str(scheme);
        resolved.push(':');
    }
    if let Some(authority) = authority {
        resolved.push_str("//");
        resolved.push_str(authority);
    }
    resolved.push_str(&path);
    if let Some(query) = query {
        resolved.push('?');
        resolved.push_str(query);
    }
    if let Some(fragment) = reference.fragment {
        resolved.push('#');
        resolved.push_str(fragment);
    }
    match canonical_schema_uri(&resolved) {
        Cow::Owned(canonical) => canonical,
        Cow::Borrowed(_) => resolved,
    }
}

struct Uri<'a> {
    scheme: Option<&'a str>,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

impl<'a> Uri<'a> {
    fn parse(text: &'a str) -> Self {
        let (text, fragment) = split_fragment(text);
        let (text, query) = text
            .split_once('?')
            .map_or((text, None), |(a, b)| (a, Some(b)));
        let (scheme, rest) = text
            .split_once(':')
            .filter(|(scheme, _)| {
                scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                    && scheme
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
            })
            .map_or((None, text), |(scheme, rest)| (Some(scheme), rest));
        let (authority, path) = rest.strip_prefix("//").map_or((None, rest), |rest| {
            let end = rest.find('/').unwrap_or(rest.len());
            (Some(&rest[..end]), &rest[end..])
        });
        Self {
            scheme,
            authority,
            path,
            query,
            fragment,
        }
    }
}

fn remove_dots(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts = Vec::new();
    let mut input = path.strip_prefix('/').unwrap_or(path).split('/').peekable();
    while let Some(part) = input.next() {
        match part {
            "." => {
                if input.peek().is_none() {
                    parts.push("");
                }
            }
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
                if input.peek().is_none() {
                    parts.push("");
                }
            }
            ".." if absolute => {}
            part => parts.push(part),
        }
    }
    let prefix = if absolute { "/" } else { "" };
    format!("{prefix}{}", parts.join("/"))
}

pub(super) fn split_fragment(reference: &str) -> (&str, Option<&str>) {
    reference
        .split_once('#')
        .map_or((reference, None), |(a, b)| (a, Some(b)))
}

pub(super) fn decode_fragment(fragment: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(fragment.len());
    let mut input = fragment.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let high = char::from(input.next()?).to_digit(16)?;
            let low = char::from(input.next()?).to_digit(16)?;
            bytes.push((high * 16 + low) as u8);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

pub(super) fn pointer<'a>(
    tree: &'a RetainedTree,
    mut node: Node<'a>,
    pointer: &str,
) -> Option<Node<'a>> {
    for segment in pointer.strip_prefix('/')?.split('/') {
        let segment = unescape(segment)?;
        node = match node.kind() {
            NodeKind::Object => tree.property(node, &segment)?,
            NodeKind::Array => {
                if !segment.bytes().all(|byte| byte.is_ascii_digit())
                    || (segment.starts_with('0') && segment.len() > 1)
                {
                    return None;
                }
                node.items().nth(segment.parse::<usize>().ok()?)?
            }
            _ => return None,
        };
    }
    Some(node)
}

fn unescape(segment: &str) -> Option<String> {
    let mut decoded = String::with_capacity(segment.len());
    let mut chars = segment.chars();
    while let Some(c) = chars.next() {
        decoded.push(if c == '~' {
            match chars.next()? {
                '0' => '~',
                '1' => '/',
                _ => return None,
            }
        } else {
            c
        });
    }
    Some(decoded)
}
