use std::{env, ffi::OsString, fs, io, path::Path};

use tempest_process::ProcessError;

use crate::{ConflictKind, Entry, GitError, Repository, invoke::Mode};

const DEFAULT_MARKER_SIZE: usize = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Region {
    Common(Vec<u8>),
    Conflict {
        ours: Vec<u8>,
        base: Option<Vec<u8>>,
        theirs: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreeWay {
    Regions(Vec<Region>),
    Sides {
        base: Option<Vec<u8>>,
        ours: Option<Vec<u8>>,
        theirs: Option<Vec<u8>>,
    },
}

#[derive(Clone, Copy)]
struct MarkerLine {
    start: usize,
    end: usize,
}

struct Block {
    open: MarkerLine,
    base: Option<MarkerLine>,
    separator: Option<MarkerLine>,
}

impl Block {
    fn region(&self, input: &[u8], close: MarkerLine) -> Option<Region> {
        let separator = self.separator?;
        let ours_end = self.base.map_or(separator.start, |base| base.start);
        Some(Region::Conflict {
            ours: input[self.open.end..ours_end].to_vec(),
            base: self
                .base
                .map(|base| input[base.end..separator.start].to_vec()),
            theirs: input[separator.end..close.start].to_vec(),
        })
    }
}

fn marker(line: &[u8], size: usize) -> Option<u8> {
    let line = line
        .strip_suffix(b"\r\n")
        .or_else(|| line.strip_suffix(b"\n"))
        .unwrap_or(line);
    let kind = *line.first()?;
    if size > 0
        && matches!(kind, b'<' | b'|' | b'=' | b'>')
        && line
            .get(..size)
            .is_some_and(|prefix| prefix.iter().all(|&byte| byte == kind))
        && matches!(line.get(size), None | Some(b' '))
    {
        Some(kind)
    } else {
        None
    }
}

/// Parse complete Git conflict blocks, preserving the bytes of each side and
/// common region, including line endings. Incomplete blocks remain common text.
pub fn parse_conflict_markers(bytes: &[u8], marker_size: usize) -> Vec<Region> {
    let mut regions = Vec::new();
    let mut common_start = 0;
    let mut offset = 0;
    let mut active: Option<Block> = None;
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        let span = MarkerLine {
            start: offset,
            end: offset + line.len(),
        };
        offset = span.end;
        match (marker(line, marker_size), &mut active) {
            (Some(b'<'), _) => {
                active = Some(Block {
                    open: span,
                    base: None,
                    separator: None,
                })
            }
            (Some(b'|'), Some(block)) if block.base.is_none() && block.separator.is_none() => {
                block.base = Some(span);
            }
            (Some(b'='), Some(block)) if block.separator.is_none() => {
                block.separator = Some(span);
            }
            (Some(b'>'), Some(block)) => {
                if let Some(conflict) = block.region(bytes, span) {
                    if common_start < block.open.start {
                        regions.push(Region::Common(
                            bytes[common_start..block.open.start].to_vec(),
                        ));
                    }
                    regions.push(conflict);
                    common_start = span.end;
                    active = None;
                }
            }
            _ => {}
        }
    }
    if common_start < bytes.len() {
        regions.push(Region::Common(bytes[common_start..].to_vec()));
    }
    regions
}

impl Repository {
    /// Parse the remaining conflict blocks in a worktree-relative or absolute file.
    pub fn conflict_regions(&self, path: &Path) -> Result<Vec<Region>, GitError> {
        let attrs = self.git.invoke(
            &[
                "check-attr".into(),
                "-z".into(),
                "conflict-marker-size".into(),
                "--".into(),
                self.pathspec(path),
            ],
            &[],
            Mode::Read,
            None,
        )?;
        let mut fields = attrs.split(|&byte| byte == 0);
        let marker_size = match (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) {
            (Some(_), Some(b"conflict-marker-size"), Some(value), Some(b""), None) => {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|&size| size > 0)
                    .unwrap_or(DEFAULT_MARKER_SIZE)
            }
            _ => {
                return Err(GitError::Parse(
                    "invalid conflict-marker-size attribute record".into(),
                ));
            }
        };
        let file = self.worktree.join(path).canonicalize().map_err(io_error)?;
        if !file.starts_with(&self.worktree) {
            return Err(GitError::OutsideProject);
        }
        let bytes = fs::read(file).map_err(io_error)?;
        Ok(parse_conflict_markers(&bytes, marker_size))
    }

    /// Build a three-way view from the base, ours and theirs blobs in a conflicted status entry.
    /// For paths without a three-way text merge, return the available whole-file sides.
    pub fn conflict_three_way(&self, entry: &Entry) -> Result<ThreeWay, GitError> {
        let Entry::Conflicted { kind, stages, .. } = entry else {
            return Err(GitError::Failed {
                code: None,
                stderr: "Expected a conflicted status entry".into(),
            });
        };

        let read = |oid: &Option<String>| {
            oid.as_deref()
                .map(|oid| self.read_stage_blob(oid))
                .transpose()
        };
        let [base, ours, theirs] = stages;
        let (base, ours, theirs) = (read(base)?, read(ours)?, read(theirs)?);
        if *kind == ConflictKind::BothModified
            && let (Some(base), Some(ours), Some(theirs)) = (&base, &ours, &theirs)
            && [base, ours, theirs].iter().all(|bytes| !bytes.contains(&0))
        {
            return self
                .merge_stage_blobs(ours, base, theirs)
                .map(ThreeWay::Regions);
        }
        Ok(ThreeWay::Sides { base, ours, theirs })
    }

    fn read_stage_blob(&self, oid: &str) -> Result<Vec<u8>, GitError> {
        if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(GitError::Parse("invalid conflict stage object ID".into()));
        }
        self.git.invoke(
            &["cat-file", "blob", oid].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )
    }

    fn merge_stage_blobs(
        &self,
        ours: &[u8],
        base: &[u8],
        theirs: &[u8],
    ) -> Result<Vec<Region>, GitError> {
        let temp_root = env::temp_dir().canonicalize().map_err(io_error)?;
        if temp_root.starts_with(&self.worktree) {
            return Err(io_error(io::Error::other(
                "Git merge previews require a temp directory outside the worktree",
            )));
        }
        let temporary = tempfile::tempdir_in(temp_root).map_err(io_error)?;
        let mut args = ["merge-file", "-p", "--diff3", "--"]
            .map(OsString::from)
            .to_vec();
        for (name, bytes) in [("ours", ours), ("base", base), ("theirs", theirs)] {
            let path = temporary.path().join(name);
            fs::write(&path, bytes).map_err(io_error)?;
            args.push(path.into_os_string());
        }

        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        match output.code {
            // merge-file caps its conflict count at 127. Error exits are separate.
            Some(0..=127) => Ok(parse_conflict_markers(&output.stdout, DEFAULT_MARKER_SIZE)),
            code => Err(GitError::Failed {
                code,
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }),
        }
    }
}

fn io_error(error: io::Error) -> GitError {
    GitError::Process(ProcessError::Io(error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_two_conflicts_with_lf_crlf_and_missing_final_newline() {
        let input = b"heading\n<<<<<<< HEAD\r\nours\r\n=======\r\ntheirs\r\n>>>>>>> other\r\n\
                      gap\n<<<<<<< HEAD\nours 2\n||||||| base\nbase 2\n=======\ntheirs 2\n>>>>>>> other";
        let regions = parse_conflict_markers(input, 7);
        assert_eq!(
            regions,
            [
                Region::Common(b"heading\n".to_vec()),
                Region::Conflict {
                    ours: b"ours\r\n".to_vec(),
                    base: None,
                    theirs: b"theirs\r\n".to_vec()
                },
                Region::Common(b"gap\n".to_vec()),
                Region::Conflict {
                    ours: b"ours 2\n".to_vec(),
                    base: Some(b"base 2\n".to_vec()),
                    theirs: b"theirs 2\n".to_vec()
                },
            ]
        );

        let markers: [&[&[u8]]; 2] = [
            &[b"<<<<<<< HEAD\r\n", b"=======\r\n", b">>>>>>> other\r\n"],
            &[
                b"<<<<<<< HEAD\n",
                b"||||||| base\n",
                b"=======\n",
                b">>>>>>> other",
            ],
        ];
        let mut markers = markers.into_iter().map(|lines| lines.iter());
        let mut reconstructed = Vec::new();
        for region in &regions {
            match region {
                Region::Common(bytes) => reconstructed.extend(bytes),
                Region::Conflict { ours, base, theirs } => {
                    let mut lines = markers.next().unwrap();
                    reconstructed.extend_from_slice(lines.next().unwrap());
                    reconstructed.extend(ours);
                    if let Some(base) = base {
                        reconstructed.extend_from_slice(lines.next().unwrap());
                        reconstructed.extend(base);
                    }
                    reconstructed.extend_from_slice(lines.next().unwrap());
                    reconstructed.extend(theirs);
                    reconstructed.extend_from_slice(lines.next().unwrap());
                }
            }
        }
        assert_eq!(reconstructed, input);
    }

    #[test]
    fn preserves_wrong_width_wrong_separator_and_unterminated_markers_as_text() {
        let input =
            b"<<<<<<<< long\n=======\n>>>>>>>> long\n<<<<<<<\tlabel\n=======\n>>>>>>> label\n\
                      <<<<<<< unfinished\nours\n||||||| base\nbase\n=======\ntheirs\n";
        assert_eq!(
            parse_conflict_markers(input, 7),
            [Region::Common(input.to_vec())]
        );
        assert_eq!(
            parse_conflict_markers(input, 0),
            [Region::Common(input.to_vec())]
        );
    }
}
