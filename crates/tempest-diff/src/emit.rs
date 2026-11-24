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

/// Emit a patch for a nonempty set of hunks in file order.
/// Recompute the opposite side's line starts using only the selected changes.
pub fn emit_hunks(file: &FileDiff, hunks: &[usize], base: PatchBase) -> Option<Vec<u8>> {
    if hunks.is_empty() {
        return None;
    }
    let mut indices = hunks.to_vec();
    indices.sort_unstable();
    indices.dedup();

    let mut patch = file.header.clone();
    let mut delta = 0i64;
    for index in indices {
        let hunk = file.hunks.get(index)?;
        let (old_start, new_start) = match base {
            PatchBase::Old => (
                hunk.old_start,
                shifted_start(hunk.old_start, hunk.old_lines, hunk.new_lines, delta)?,
            ),
            PatchBase::New => (
                shifted_start(hunk.new_start, hunk.new_lines, hunk.old_lines, -delta)?,
                hunk.new_start,
            ),
        };
        emit_hunk_body(&mut patch, hunk, old_start, new_start);
        delta += i64::from(hunk.new_lines) - i64::from(hunk.old_lines);
    }
    Some(patch)
}

fn shifted_start(start: u32, base_count: u32, count: u32, delta: i64) -> Option<u32> {
    u32::try_from(i64::from(aligned_start(start, base_count, count)?) + delta).ok()
}

fn emit_hunk_body(patch: &mut Vec<u8>, hunk: &crate::Hunk, old_start: u32, new_start: u32) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_unified;

    const PATCH: &[u8] = b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -0,0 +1,2 @@\n+one\n+two\n@@ -10,2 +12,0 @@\n-three\n-four\n@@ -20 +20,2 @@ last\n-old\n+new\n+newer\n";

    #[test]
    fn emits_selected_hunks_with_shifted_starts() {
        let file = &parse_unified(PATCH).unwrap()[0];
        for (base, starts) in [
            (PatchBase::Old, [(0, 1), (20, 22)]),
            (PatchBase::New, [(0, 1), (18, 20)]),
        ] {
            let patch = emit_hunks(file, &[2, 0, 2], base).unwrap();
            let actual = &parse_unified(&patch).unwrap()[0];
            assert_eq!(actual.header, file.header);
            let mut expected = [file.hunks[0].clone(), file.hunks[2].clone()];
            for (hunk, (old, new)) in expected.iter_mut().zip(starts) {
                (hunk.old_start, hunk.new_start) = (old, new);
            }
            assert_eq!(actual.hunks, expected);
        }
    }

    #[test]
    fn one_selected_hunk_matches_the_single_hunk_patch() {
        let file = &parse_unified(PATCH).unwrap()[0];
        for base in [PatchBase::Old, PatchBase::New] {
            for index in 0..file.hunks.len() {
                assert_eq!(
                    emit_hunks(file, &[index], base),
                    emit_single_hunk(file, index, base)
                );
            }
        }
    }

    #[test]
    fn returns_none_for_an_absent_hunk() {
        let file = &parse_unified(PATCH).unwrap()[0];
        assert!(emit_hunks(file, &[0, 3], PatchBase::Old).is_none());
        assert!(emit_hunks(file, &[], PatchBase::New).is_none());
    }
}
