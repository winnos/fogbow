use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{Cancel, GitError, Repository, log::valid_oid, path_from_bytes};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlameMoves {
    #[default]
    Off,
    WithinFile,
    AcrossFiles,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlameOptions<'a> {
    pub revision: Option<&'a str>,
    pub contents: Option<&'a [u8]>,
    pub ignore_whitespace: bool,
    pub moves: BlameMoves,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BlameCommit {
    pub oid: String,
    pub author_name: String,
    pub author_email: String,
    pub author_time: i64,
    pub author_tz: String,
    pub summary: String,
    pub filename: PathBuf,
    pub previous: Option<(String, PathBuf)>,
    pub boundary: bool,
    pub uncommitted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    pub commit: usize,
    pub orig_line: u32,
    pub final_line: u32,
    /// Raw line content without the porcelain record's terminating LF.
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blame {
    pub commits: Vec<BlameCommit>,
    pub lines: Vec<BlameLine>,
}

impl Repository {
    pub fn blame(&self, path: &Path, options: &BlameOptions<'_>) -> Result<Blame, GitError> {
        self.blame_cancellable(path, options, &Cancel::default())
    }

    /// Attribute lines, allowing an in-flight Git process to be cancelled and reaped.
    pub fn blame_cancellable(
        &self,
        path: &Path,
        options: &BlameOptions<'_>,
        cancel: &Cancel,
    ) -> Result<Blame, GitError> {
        if options.revision.is_some() && options.contents.is_some() {
            return Err(GitError::Failed {
                code: None,
                stderr: "Blame cannot combine a revision with unsaved contents".into(),
            });
        }
        if options.revision.is_some_and(|oid| !valid_oid(oid)) {
            return Err(GitError::Failed {
                code: None,
                stderr: "Blame revision must be a full commit ID".into(),
            });
        }
        let mut args = ["blame", "--porcelain", "--no-textconv"]
            .map(OsString::from)
            .to_vec();
        if options.ignore_whitespace {
            args.push("-w".into());
        }
        match options.moves {
            BlameMoves::Off => {}
            BlameMoves::WithinFile => args.push("-M".into()),
            BlameMoves::AcrossFiles => args.push("-C".into()),
        }
        if options.contents.is_some() {
            args.extend(["--contents", "-"].map(OsString::from));
        }
        if let Some(revision) = options.revision {
            args.push(revision.into());
        }
        args.extend(["--".into(), self.pathspec(path)]);
        let output = self.git.invoke_read(
            &args,
            options.contents.unwrap_or_default(),
            Some(Duration::from_secs(120)),
            cancel,
        )?;
        parse_blame(&output)
    }
}

fn parse_blame(output: &[u8]) -> Result<Blame, GitError> {
    let mut blame = Blame {
        commits: Vec::new(),
        lines: Vec::new(),
    };
    if output.is_empty() {
        return Ok(blame);
    }
    let records = output
        .strip_suffix(b"\n")
        .ok_or_else(|| parse_error("unterminated blame record"))?;
    let mut input = records.split(|&byte| byte == b'\n');
    let mut recent = HashMap::<String, usize>::new();
    let mut indexes = HashMap::<BlameCommit, usize>::new();
    while let Some(header) = input.next() {
        let header =
            std::str::from_utf8(header).map_err(|_| parse_error("invalid blame header"))?;
        let mut fields = header.split_ascii_whitespace();
        let oid = fields
            .next()
            .filter(|oid| valid_oid(oid))
            .ok_or_else(|| parse_error("invalid blame commit ID"))?;
        let orig_line = blame_line_number(fields.next())?;
        let final_line = blame_line_number(fields.next())?;
        let first = input
            .next()
            .ok_or_else(|| parse_error("missing blame content"))?;
        let (commit, content) = if let Some(content) = first.strip_prefix(b"\t") {
            let index = recent
                .get(oid)
                .ok_or_else(|| parse_error("missing blame commit metadata"))?;
            (*index, content)
        } else {
            let mut entry = recent
                .get(oid)
                .map(|&index| blame.commits[index].clone())
                .unwrap_or_else(|| BlameCommit {
                    oid: oid.to_owned(),
                    uncommitted: oid.bytes().all(|byte| byte == b'0'),
                    ..BlameCommit::default()
                });
            entry.previous = None;
            let mut metadata = std::iter::once(first).chain(input.by_ref());
            let content = loop {
                let line = metadata
                    .next()
                    .ok_or_else(|| parse_error("missing blame content"))?;
                if let Some(content) = line.strip_prefix(b"\t") {
                    break content;
                }
                parse_metadata(&mut entry, line)?;
            };
            if entry.filename.as_os_str().is_empty() {
                return Err(parse_error("missing blame filename"));
            }
            let index = *indexes.entry(entry).or_insert_with_key(|entry| {
                let index = blame.commits.len();
                blame.commits.push(entry.clone());
                index
            });
            recent.insert(oid.to_owned(), index);
            (index, content)
        };
        blame.lines.push(BlameLine {
            commit,
            orig_line,
            final_line,
            content: content.to_vec(),
        });
    }
    Ok(blame)
}

fn blame_line_number(value: Option<&str>) -> Result<u32, GitError> {
    value
        .and_then(|number| number.parse().ok())
        .filter(|&number| number > 0)
        .ok_or_else(|| parse_error("invalid blame line number"))
}

fn parse_metadata(commit: &mut BlameCommit, line: &[u8]) -> Result<(), GitError> {
    let mut fields = line.splitn(2, |&byte| byte == b' ');
    let key = fields.next().unwrap_or_default();
    let value = fields.next().unwrap_or_default();
    let text = || String::from_utf8_lossy(value).into_owned();
    match key {
        b"author" => commit.author_name = text(),
        b"author-mail" => {
            let email = value
                .strip_prefix(b"<")
                .and_then(|value| value.strip_suffix(b">"))
                .unwrap_or(value);
            commit.author_email = String::from_utf8_lossy(email).into_owned();
        }
        b"author-time" => {
            commit.author_time = text()
                .parse()
                .map_err(|_| parse_error("invalid blame author time"))?
        }
        b"author-tz" => commit.author_tz = text(),
        b"summary" => commit.summary = text(),
        b"filename" => commit.filename = blame_path(value)?,
        b"previous" => {
            let mut fields = value.splitn(2, |&byte| byte == b' ');
            let oid = fields
                .next()
                .and_then(|oid| std::str::from_utf8(oid).ok())
                .filter(|oid| valid_oid(oid))
                .ok_or_else(|| parse_error("invalid previous blame commit ID"))?;
            let path = fields
                .next()
                .ok_or_else(|| parse_error("missing previous blame path"))?;
            commit.previous = Some((oid.to_owned(), blame_path(path)?));
        }
        b"boundary" => commit.boundary = true,
        _ => {}
    }
    Ok(())
}

fn blame_path(raw: &[u8]) -> Result<PathBuf, GitError> {
    let invalid = || parse_error("invalid quoted blame path");
    let bytes = if let Some(quoted) = raw.strip_prefix(b"\"") {
        let mut chars = quoted
            .strip_suffix(b"\"")
            .ok_or_else(invalid)?
            .iter()
            .copied();
        let mut bytes = Vec::new();
        while let Some(byte) = chars.next() {
            let decoded = if byte == b'\\' {
                match chars.next().ok_or_else(invalid)? {
                    b'a' => 7,
                    b'b' => 8,
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'v' => 11,
                    b'f' => 12,
                    b'r' => b'\r',
                    b @ (b'\\' | b'"') => b,
                    first @ b'0'..=b'3' => {
                        let second = chars
                            .next()
                            .filter(|value| matches!(value, b'0'..=b'7'))
                            .ok_or_else(invalid)?;
                        let third = chars
                            .next()
                            .filter(|value| matches!(value, b'0'..=b'7'))
                            .ok_or_else(invalid)?;
                        (first - b'0') * 64 + (second - b'0') * 8 + (third - b'0')
                    }
                    _ => return Err(invalid()),
                }
            } else {
                byte
            };
            bytes.push(decoded);
        }
        bytes
    } else {
        raw.to_vec()
    };
    path_from_bytes(bytes).map_err(|error| GitError::Parse(error.to_string()))
}

fn parse_error(message: &str) -> GitError {
    GitError::Parse(message.into())
}
