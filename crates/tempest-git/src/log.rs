use std::{
    ffi::{OsStr, OsString},
    io::ErrorKind,
    path::PathBuf,
};

use tempest_process::ProcessError;

use crate::{Cancel, Edge, GitError, Repository, graph::Lanes, invoke::Mode};

pub(crate) const LOG_FORMAT: &str = "%H%x00%P%x00%an%x00%ae%x00%at%x00%s%x00%D";
pub(crate) const LOG_FLAGS: &[&str] = &[
    "--no-color",
    "--no-show-signature",
    "--no-ext-diff",
    "--no-textconv",
    "--no-relative",
    "--decorate=full",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSummary {
    pub oid: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub author_time: i64,
    pub subject: String,
    pub refs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogRefs {
    Head,
    All,
    Refs(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogQuery {
    pub refs: LogRefs,
    pub limit: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogFilter {
    pub author: Option<String>,
    pub text: Option<String>,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphRow {
    pub commit: CommitSummary,
    pub lane: u16,
    pub edges: Vec<Edge>,
    pub width: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogCursor {
    starts: Vec<String>,
    skip: usize,
    lanes: Lanes,
    filter: LogFilter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPage {
    pub rows: Vec<GraphRow>,
    pub cursor: Option<LogCursor>,
    pub graph: bool,
}

impl Repository {
    /// Compare the names, targets and symbolic destinations of refs shown in the Log.
    /// The caller also tracks HEAD, which can change independently of these refs.
    pub fn log_refs_fingerprint(&self, cancel: &Cancel) -> Result<Vec<u8>, GitError> {
        self.read_log_refs("--format=%(refname) %(objectname) %(symref)", cancel)
    }

    pub fn log(&self, query: &LogQuery) -> Result<LogPage, GitError> {
        self.log_filtered(query, &LogFilter::default(), &Cancel::new())
    }

    pub fn log_filtered(
        &self,
        query: &LogQuery,
        filter: &LogFilter,
        cancel: &Cancel,
    ) -> Result<LogPage, GitError> {
        check_log_cancelled(cancel)?;
        let starts = self.log_starts(&query.refs, cancel)?;
        self.log_more_cancellable(
            &LogCursor {
                starts,
                skip: 0,
                lanes: Lanes::default(),
                filter: filter.clone(),
            },
            query.limit,
            cancel,
        )
    }

    pub fn log_more(&self, cursor: &LogCursor, limit: usize) -> Result<LogPage, GitError> {
        self.log_more_cancellable(cursor, limit, &Cancel::new())
    }

    pub fn log_more_cancellable(
        &self,
        cursor: &LogCursor,
        limit: usize,
        cancel: &Cancel,
    ) -> Result<LogPage, GitError> {
        check_log_cancelled(cancel)?;
        let filter = &cursor.filter;
        let graph = filter.author.is_none() && filter.text.is_none();
        if limit == 0 || cursor.starts.is_empty() {
            return Ok(LogPage {
                rows: Vec::new(),
                cursor: None,
                graph,
            });
        }
        let mut args = ["log", "--topo-order", "-z"].map(OsString::from).to_vec();
        args.extend(LOG_FLAGS.iter().map(OsString::from));
        args.extend([
            format!("--format={LOG_FORMAT}").into(),
            format!("--max-count={}", limit.saturating_add(1)).into(),
            format!("--skip={}", cursor.skip).into(),
            "--stdin".into(),
        ]);
        if !graph {
            args.extend(["-i", "-F"].map(OsString::from));
        }
        if let Some(author) = &filter.author {
            args.push(format!("--author={author}").into());
        }
        if let Some(text) = &filter.text {
            args.push(format!("--grep={text}").into());
        }
        if !filter.paths.is_empty() {
            args.extend(["--parents", "--"].map(OsString::from));
            args.extend(filter.paths.iter().map(|path| self.pathspec(path)));
        }
        let mut stdin = cursor.starts.join("\n");
        stdin.push('\n');
        let output = if graph {
            self.git
                .invoke_read(&args, stdin.as_bytes(), None, cancel)?
        } else {
            self.git.invoke_with_env_cancellable(
                &args,
                stdin.as_bytes(),
                Mode::Read,
                None,
                &[("LC_ALL", OsStr::new("C.UTF-8"))],
                Some(cancel),
            )?
        };
        let mut commits = parse_log(&output)?.into_iter().peekable();
        let mut lanes = cursor.lanes.clone();
        let mut rows = Vec::new();
        while rows.len() < limit {
            let Some(commit) = commits.next() else {
                break;
            };
            let (lane, edges, width) = if graph {
                let placed = lanes.place(&commit.oid, &commit.parents)?;
                let edges = lanes.edges_to(&placed, commits.peek().map(|next| next.oid.as_str()));
                (placed.lane, edges, placed.width)
            } else {
                (0, Vec::new(), 0)
            };
            rows.push(GraphRow {
                commit,
                lane,
                edges,
                width,
            });
        }
        let next = commits.peek().map(|_| LogCursor {
            starts: cursor.starts.clone(),
            skip: cursor.skip + rows.len(),
            lanes,
            filter: filter.clone(),
        });
        check_log_cancelled(cancel)?;
        Ok(LogPage {
            rows,
            cursor: next,
            graph,
        })
    }

    fn log_starts(&self, refs: &LogRefs, cancel: &Cancel) -> Result<Vec<String>, GitError> {
        match refs {
            LogRefs::Head => Ok(self
                .resolve_commit_with_cancel("HEAD", Some(cancel))?
                .into_iter()
                .collect()),
            LogRefs::All => self.all_log_starts(cancel),
            LogRefs::Refs(names) => {
                let mut starts = Vec::new();
                for name in names {
                    let oid = if name.starts_with('-') || name.is_empty() {
                        None
                    } else {
                        self.resolve_commit_with_cancel(name, Some(cancel))?
                    };
                    starts.push(oid.ok_or_else(|| GitError::Failed {
                        code: None,
                        stderr: format!("No commit named {name:?}"),
                    })?);
                }
                starts.dedup();
                Ok(starts)
            }
        }
    }

    fn all_log_starts(&self, cancel: &Cancel) -> Result<Vec<String>, GitError> {
        let output = self.read_log_refs(
            "--format=%(objectname) %(objecttype) %(*objectname) %(*objecttype)",
            cancel,
        )?;
        let text = String::from_utf8_lossy(&output);
        let mut starts = Vec::new();
        for line in text.lines() {
            let fields: Vec<_> = line.split(' ').collect();
            match fields.as_slice() {
                [oid, "commit", _, _] if valid_oid(oid) => starts.push((*oid).to_owned()),
                [_, "tag", oid, "commit"] if valid_oid(oid) => starts.push((*oid).to_owned()),
                [_, "tag", oid, "tag"] if valid_oid(oid) => {
                    starts.extend(self.resolve_commit_with_cancel(oid, Some(cancel))?);
                }
                [oid, _, _, _] if valid_oid(oid) => {}
                _ => return Err(GitError::Parse("invalid ref record".into())),
            }
        }
        starts.extend(self.resolve_commit_with_cancel("HEAD", Some(cancel))?);
        starts.sort_unstable();
        starts.dedup();
        Ok(starts)
    }

    fn read_log_refs(&self, format: &str, cancel: &Cancel) -> Result<Vec<u8>, GitError> {
        let args = [
            "for-each-ref",
            format,
            "refs/heads/",
            "refs/remotes/",
            "refs/tags/",
        ]
        .map(OsString::from);
        self.git.invoke_read(&args, &[], None, cancel)
    }

    pub(crate) fn resolve_commit(&self, name: &str) -> Result<Option<String>, GitError> {
        self.resolve_commit_with_cancel(name, None)
    }

    pub fn resolve_commit_cancellable(
        &self,
        name: &str,
        cancel: &Cancel,
    ) -> Result<Option<String>, GitError> {
        self.resolve_commit_with_cancel(name, Some(cancel))
    }

    pub(crate) fn resolve_commit_with_cancel(
        &self,
        name: &str,
        cancel: Option<&Cancel>,
    ) -> Result<Option<String>, GitError> {
        let revision = format!("{name}^{{commit}}");
        let args = [
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &revision,
        ]
        .map(OsString::from);
        let output = self.git.invoke_read_raw(&args, &[], None, cancel)?;
        match output.code {
            Some(0) => {
                let oid = String::from_utf8_lossy(&output.stdout);
                let oid = oid.trim_end();
                if valid_oid(oid) {
                    Ok(Some(oid.to_owned()))
                } else {
                    Err(GitError::Parse("invalid resolved commit ID".into()))
                }
            }
            Some(1) if output.stderr.is_empty() => Ok(None),
            code => Err(GitError::Failed {
                code,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }),
        }
    }
}

fn check_log_cancelled(cancel: &Cancel) -> Result<(), GitError> {
    if cancel.is_cancelled() {
        Err(GitError::Process(ProcessError::Io(
            ErrorKind::Interrupted.into(),
        )))
    } else {
        Ok(())
    }
}

pub(crate) fn valid_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_log(output: &[u8]) -> Result<Vec<CommitSummary>, GitError> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let records = output
        .strip_suffix(b"\0")
        .ok_or_else(|| GitError::Parse("unterminated commit record".into()))?;
    let fields: Vec<_> = records.split(|&byte| byte == 0).collect();
    fields.chunks(7).map(parse_summary).collect()
}

pub(crate) fn parse_summary(fields: &[&[u8]]) -> Result<CommitSummary, GitError> {
    let [oid, parents, name, email, time, subject, refs] = fields else {
        return Err(GitError::Parse("incomplete commit record".into()));
    };
    let oid = String::from_utf8_lossy(oid);
    let parents = String::from_utf8_lossy(parents)
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if !valid_oid(&oid) || parents.iter().any(|parent| !valid_oid(parent)) {
        return Err(GitError::Parse("invalid commit ID in summary".into()));
    }
    let author_time = String::from_utf8_lossy(time)
        .parse()
        .map_err(|_| GitError::Parse("invalid commit author time".into()))?;
    let mut decorations = Vec::new();
    if !refs.is_empty() {
        for decoration in String::from_utf8_lossy(refs).split(", ") {
            if let Some(branch) = decoration.strip_prefix("HEAD -> ") {
                decorations.extend(["HEAD".to_owned(), branch.to_owned()]);
            } else {
                decorations.push(
                    decoration
                        .strip_prefix("tag: ")
                        .unwrap_or(decoration)
                        .to_owned(),
                );
            }
        }
    }
    Ok(CommitSummary {
        oid: oid.into_owned(),
        parents,
        author_name: String::from_utf8_lossy(name).into_owned(),
        author_email: String::from_utf8_lossy(email).into_owned(),
        author_time,
        subject: String::from_utf8_lossy(subject).into_owned(),
        refs: decorations,
    })
}
