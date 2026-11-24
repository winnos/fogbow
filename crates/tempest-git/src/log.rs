use std::ffi::OsString;

use crate::{Edge, GitError, Repository, graph::Lanes, invoke::Mode};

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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPage {
    pub rows: Vec<GraphRow>,
    pub cursor: Option<LogCursor>,
}

impl Repository {
    pub fn log(&self, query: &LogQuery) -> Result<LogPage, GitError> {
        let starts = self.log_starts(&query.refs)?;
        self.log_more(
            &LogCursor {
                starts,
                skip: 0,
                lanes: Lanes::default(),
            },
            query.limit,
        )
    }

    pub fn log_more(&self, cursor: &LogCursor, limit: usize) -> Result<LogPage, GitError> {
        if limit == 0 || cursor.starts.is_empty() {
            return Ok(LogPage {
                rows: Vec::new(),
                cursor: None,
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
        let mut stdin = cursor.starts.join("\n");
        stdin.push('\n');
        let output = self.git.invoke(&args, stdin.as_bytes(), Mode::Read, None)?;
        let mut commits = parse_log(&output)?.into_iter().peekable();
        let mut lanes = cursor.lanes.clone();
        let mut rows = Vec::new();
        while rows.len() < limit {
            let Some(commit) = commits.next() else {
                break;
            };
            let placed = lanes.place(&commit.oid, &commit.parents)?;
            let edges = lanes.edges_to(&placed, commits.peek().map(|next| next.oid.as_str()));
            rows.push(GraphRow {
                commit,
                lane: placed.lane,
                edges,
                width: placed.width,
            });
        }
        let next = commits.peek().map(|_| LogCursor {
            starts: cursor.starts.clone(),
            skip: cursor.skip + rows.len(),
            lanes,
        });
        Ok(LogPage { rows, cursor: next })
    }

    fn log_starts(&self, refs: &LogRefs) -> Result<Vec<String>, GitError> {
        match refs {
            LogRefs::Head => Ok(self.resolve_commit("HEAD")?.into_iter().collect()),
            LogRefs::All => self.all_log_starts(),
            LogRefs::Refs(names) => {
                let mut starts = Vec::new();
                for name in names {
                    let oid = if name.starts_with('-') || name.is_empty() {
                        None
                    } else {
                        self.resolve_commit(name)?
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

    fn all_log_starts(&self) -> Result<Vec<String>, GitError> {
        let args = [
            "for-each-ref",
            "--format=%(objectname) %(objecttype) %(*objectname) %(*objecttype)",
            "refs/heads/",
            "refs/remotes/",
            "refs/tags/",
        ]
        .map(OsString::from);
        let output = self.git.invoke(&args, &[], Mode::Read, None)?;
        let text = String::from_utf8_lossy(&output);
        let mut starts = Vec::new();
        for line in text.lines() {
            let fields: Vec<_> = line.split(' ').collect();
            match fields.as_slice() {
                [oid, "commit", _, _] if valid_oid(oid) => starts.push((*oid).to_owned()),
                [_, "tag", oid, "commit"] if valid_oid(oid) => starts.push((*oid).to_owned()),
                [_, "tag", oid, "tag"] if valid_oid(oid) => {
                    starts.extend(self.resolve_commit(oid)?);
                }
                [oid, _, _, _] if valid_oid(oid) => {}
                _ => return Err(GitError::Parse("invalid ref record".into())),
            }
        }
        starts.extend(self.resolve_commit("HEAD")?);
        starts.sort_unstable();
        starts.dedup();
        Ok(starts)
    }

    pub(crate) fn resolve_commit(&self, name: &str) -> Result<Option<String>, GitError> {
        let revision = format!("{name}^{{commit}}");
        let args = [
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &revision,
        ]
        .map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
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
