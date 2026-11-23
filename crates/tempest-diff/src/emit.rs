use crate::{FileDiff, LineKind, unified::NO_NEWLINE};

/// The file version that the single-hunk patch will be applied to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchBase {
    /// Apply the patch forward to the old version.
    Old,
    /// Apply the patch in reverse to the new version.
    New,
}

/// Emit just one hunk, preserving the original file header.
///
/// Returns `None` if the hunk is absent or a rewritten start cannot fit in a line number.
pub fn emit_single_hunk(file: &FileDiff, hunk: usize, base: PatchBase) -> Option<Vec<u8>> {
    let hunk = file.hunks.get(hunk)?;
    let (old_start, new_start) = match base {
        PatchBase::Old => (
            hunk.old_start,
            aligned_start(hunk.old_start, hunk.old_lines, hunk.new_lines)?,
        ),
        PatchBase::New => (
            aligned_start(hunk.new_start, hunk.new_lines, hunk.old_lines)?,
            hunk.new_start,
        ),
    };

    let mut patch = file.header.clone();
    patch.extend_from_slice(
        format!(
            "@@ -{old_start},{} +{new_start},{} @@",
            hunk.old_lines, hunk.new_lines
        )
        .as_bytes(),
    );
    patch.extend_from_slice(&hunk.section);
    patch.push(b'\n');
    for line in &hunk.lines {
        patch.push(match line.kind {
            LineKind::Context => b' ',
            LineKind::Added => b'+',
            LineKind::Removed => b'-',
        });
        patch.extend_from_slice(&line.content);
        if line.no_newline {
            patch.push(b'\n');
            patch.extend_from_slice(NO_NEWLINE);
            patch.push(b'\n');
        }
    }
    Some(patch)
}

fn aligned_start(start: u32, base_count: u32, count: u32) -> Option<u32> {
    match (base_count == 0, count == 0) {
        (true, false) => start.checked_add(1),
        (false, true) => start.checked_sub(1),
        _ => Some(start),
    }
}
