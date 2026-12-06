//! Comment markers provide named regions through the ordinary folding queries.
use std::sync::Arc;
use tempest_text::Buffer;
use tree_sitter::Node;

use crate::{CommentTokens, FoldCandidate, TreeSnapshot, languages};

pub(crate) fn candidates(
    tree: &TreeSnapshot,
    buffer: &Buffer,
    language: &str,
) -> Arc<Vec<FoldCandidate>> {
    if language == "python" {
        return Arc::default();
    }
    let Some(tokens) = languages()
        .iter()
        .find(|config| config.id == language)
        .and_then(|config| config.comment_tokens)
    else {
        return Arc::default();
    };
    Arc::clone(
        tree.1
            .get_or_init(|| Arc::new(scan(tree.0.root_node(), buffer, tokens))),
    )
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Style {
    Region,
    EditorFold,
}

fn marker(node: Node<'_>, buffer: &Buffer, tokens: CommentTokens) -> Option<(Style, bool)> {
    if node.start_position().row != node.end_position().row {
        return None;
    }
    let text = buffer.slice(node.byte_range()).ok()?.to_string();
    let body = text
        .strip_prefix(tokens.line)
        .or_else(|| {
            text.strip_prefix(tokens.block_open)?
                .strip_suffix(tokens.block_close)
        })?
        .trim_start();
    match body.split_whitespace().next()? {
        "region" | "#region" => Some((Style::Region, true)),
        "endregion" | "#endregion" => Some((Style::Region, false)),
        "</editor-fold>" => Some((Style::EditorFold, false)),
        "<editor-fold>" => Some((Style::EditorFold, true)),
        "<editor-fold" if body.trim_end().ends_with('>') => Some((Style::EditorFold, true)),
        _ => None,
    }
}

const REGION: &str = "region";
const EDITOR_FOLD: &str = "editor-fold";

fn hits(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut regions = text.match_indices(REGION).peekable();
    let mut folds = text.match_indices(EDITOR_FOLD).peekable();
    std::iter::from_fn(move || match (regions.peek(), folds.peek()) {
        (Some((region, _)), Some((fold, _))) if region < fold => regions.next(),
        (Some(_), None) => regions.next(),
        _ => folds.next(),
    })
}

#[cfg(test)]
thread_local! {
    static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn scan(root: Node<'_>, buffer: &Buffer, tokens: CommentTokens) -> Vec<FoldCandidate> {
    #[cfg(test)]
    SCANS.set(SCANS.get() + 1);

    let mut style = None;
    let mut starts = Vec::new();
    let mut result = Vec::new();
    let mut comment_end = 0;
    let mut visit = |start, end| {
        // All hits in one comment describe the same potential marker.
        if start < comment_end {
            return;
        }
        let Some(node) = root
            .named_descendant_for_byte_range(start, end)
            .filter(|node| node.kind() == "comment")
        else {
            return;
        };
        comment_end = node.end_byte();
        let Some((family, begin)) = marker(node, buffer, tokens) else {
            return;
        };
        if begin {
            if *style.get_or_insert(family) == family {
                starts.push(node.start_byte());
            }
        } else if style == Some(family)
            && let Some(start) = starts.pop()
        {
            result.push(FoldCandidate {
                start,
                end: node.end_byte(),
                closer: None,
                group: true,
            });
        }
    };

    let mut offset = 0;
    let keep = EDITOR_FOLD.len() - 1;
    let mut boundary = Vec::with_capacity(2 * keep);
    for chunk in buffer.chunks(0..buffer.len_bytes()).expect("whole buffer") {
        // Retain enough text to catch a keyword split across rope chunks.
        let bytes = chunk.as_bytes();
        let split = boundary.len();
        boundary.extend_from_slice(&bytes[..keep.min(bytes.len())]);
        for (index, first) in boundary[..split].iter().enumerate() {
            let keyword = match first {
                b'r' => REGION,
                b'e' => EDITOR_FOLD,
                _ => continue,
            };
            if index + keyword.len() > split && boundary[index..].starts_with(keyword.as_bytes()) {
                let start = offset - split + index;
                visit(start, start + keyword.len());
            }
        }
        for (index, keyword) in hits(chunk) {
            visit(offset + index, offset + index + keyword.len());
        }
        if bytes.len() >= keep {
            boundary.clear();
            boundary.extend_from_slice(&bytes[bytes.len() - keep..]);
        } else {
            boundary.drain(..boundary.len().saturating_sub(keep));
        }
        offset += chunk.len();
    }
    result.sort_unstable_by_key(|candidate| candidate.start);
    result
}

#[cfg(test)]
mod tests {
    use crate::{
        FoldCandidate, SyntaxState, fold_candidates, fold_candidates_all, language_for_path,
        structure::{fold_at, fold_candidates_in_windows},
    };
    use std::sync::Arc;
    use tempest_text::{Buffer, Change, SelectionSet, Transaction};

    fn group(start: usize, end: usize) -> FoldCandidate {
        FoldCandidate {
            start,
            end,
            closer: None,
            group: true,
        }
    }

    fn groups(path: &str, source: &str) -> Vec<FoldCandidate> {
        let buffer = Buffer::new(source);
        let language = language_for_path(path).unwrap();
        let state = SyntaxState::new(language, &buffer).unwrap();
        fold_candidates_all(&state.snapshot(), &buffer, language.id)
            .into_iter()
            .filter(|candidate| candidate.group)
            .collect()
    }

    #[test]
    fn every_line_and_block_marker_form_pairs() {
        for (path, begin, end) in [
            ("a.ts", "//#region utilities", "//#endregion"),
            ("a.tsx", "// #region utilities", "// #endregion"),
            ("a.js", "//region utilities", "//endregion"),
            ("a.ts", "//region", "// endregion"),
            ("a.js", "// <editor-fold>", "// </editor-fold>"),
            (
                "a.ts",
                "// <editor-fold desc=\"café\">",
                "// </editor-fold>",
            ),
            ("a.ts", "/* #region utilities */", "/* #endregion */"),
            ("a.ts", "/* region */", "/* endregion */"),
            (
                "a.ts",
                "/* <editor-fold desc=\"café\"> */",
                "/* </editor-fold> */",
            ),
            ("a.jsonc", "// #region utilities", "// #endregion"),
            ("a.json5", "/* #region utilities */", "/* #endregion */"),
        ] {
            let source = format!("  {begin}\n{{}}\n  {end}");
            assert_eq!(groups(path, &source), [group(2, source.len())], "{source}");
        }
    }

    #[test]
    fn a_marker_must_be_the_first_word_of_its_comment() {
        for (begin, end) in [
            ("// see #region", "// #endregion"),
            ("//regional", "// #endregion"),
            ("//region-name", "// #endregion"),
            ("// #region", "//endregion-name"),
            ("// #region", "// see #endregion"),
            ("// <editor-folder>", "// </editor-fold>"),
            ("// <editor-fold desc=\">\" ", "// </editor-fold>"),
        ] {
            let source = format!("{begin}\nbody();\n{end}");
            assert!(groups("a.ts", &source).is_empty(), "{source}");
        }
    }

    #[test]
    fn markers_inside_strings_and_templates_are_ignored() {
        let source = "const a = `text\n//#region\n//#endregion\n`;\n\
                      const b = 'text\\\n//#region\\\n//#endregion';";
        assert!(groups("a.ts", source).is_empty());
    }

    #[test]
    fn a_block_comment_spanning_lines_is_not_a_marker() {
        for source in [
            "/* #region\n */\nbody();\n/* #endregion */",
            "/* #region */\nbody();\n/* #endregion\n */",
        ] {
            assert!(groups("a.ts", source).is_empty());
        }
    }

    #[test]
    fn nested_regions_pair_innermost_first() {
        let source = "//#region outer\n//#region inner\nbody();\n//#endregion\n//#endregion";
        let inner_end = source.rfind('\n').unwrap();
        let inner_start = source.find('\n').unwrap() + 1;
        assert_eq!(
            groups("a.ts", source),
            [group(0, source.len()), group(inner_start, inner_end)]
        );
    }

    #[test]
    fn unmatched_markers_are_ignored() {
        let source = "//#endregion\n//#region unclosed\n//#region paired\nbody();\n//#endregion";
        assert_eq!(
            groups("a.ts", source),
            [group(
                source.find("//#region paired").unwrap(),
                source.len()
            )]
        );
    }

    #[test]
    fn the_first_marker_style_in_a_file_wins() {
        let hash = "//#region hash\nbody();\n//#endregion";
        let xml = "// <editor-fold>\nbody();\n// </editor-fold>";
        for (first, second) in [(hash, xml), (xml, hash)] {
            let source = format!("{first}\n{second}");
            assert_eq!(groups("a.ts", &source), [group(0, first.len())]);
        }
        let source = format!("// </editor-fold>\n{hash}");
        assert_eq!(groups("a.ts", &source), [group(18, source.len())]);
        let source = format!("//#region unmatched\n{xml}");
        assert!(groups("a.ts", &source).is_empty());
    }

    #[test]
    fn region_candidates_follow_the_header_windows() {
        let source = "above();\n//#region\nbody();\n//#endregion\nbelow();";
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path("a.ts").unwrap(), &buffer)
            .unwrap()
            .snapshot();
        let header = buffer.line_to_byte(1)..buffer.line_to_byte(2);
        let body = buffer.line_to_byte(2)..buffer.line_to_byte(4);
        let expected = [group(header.start, body.end - 1)];
        assert!(fold_candidates(&tree, &buffer, "typescript", &[body]).is_empty());
        assert_eq!(
            fold_candidates(&tree, &buffer, "typescript", std::slice::from_ref(&header)),
            expected
        );
        assert_eq!(
            fold_candidates_in_windows(&tree, &buffer, "typescript", &[header]),
            expected
        );
    }

    #[test]
    fn fold_all_includes_regions() {
        let source = "function f() {\n  body();\n}\n//#region\nbody();\n//#endregion";
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path("a.ts").unwrap(), &buffer)
            .unwrap()
            .snapshot();
        let folds = fold_candidates_all(&tree, &buffer, "typescript");
        assert_eq!(folds.len(), 2);
        assert_eq!(folds[0].hidden_rows(&buffer), Some((0, 2)));
        assert_eq!(
            folds[1],
            group(source.find("//#region").unwrap(), source.len())
        );
    }

    #[test]
    fn fold_at_inside_a_region_body_picks_the_region_when_no_node_is_closer() {
        let source = "//#region outer\n//#region inner\nfunction f() {\n  body();\n}\n\nfunction g() {}\n//#endregion\n//#endregion";
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path("a.ts").unwrap(), &buffer)
            .unwrap()
            .snapshot();
        let inner = group(buffer.line_to_byte(1), source.rfind('\n').unwrap());
        assert_eq!(
            fold_at(&tree, &buffer, "typescript", buffer.line_to_byte(5)),
            Some(inner)
        );
        let function = fold_at(&tree, &buffer, "typescript", buffer.line_to_byte(3)).unwrap();
        assert_eq!(function.hidden_rows(&buffer), Some((2, 4)));
    }

    #[test]
    fn one_scan_serves_every_snapshot_of_a_tree() {
        let source = "//#region\nbody();\n//#endregion";
        let mut buffer = Buffer::new(source);
        let language = language_for_path("a.ts").unwrap();
        let mut state = SyntaxState::new(language, &buffer).unwrap();
        let first = state.snapshot();
        let second = state.snapshot();
        super::SCANS.set(0);
        let expected = group(0, source.len());
        assert_eq!(
            fold_candidates(&first, &buffer, language.id, &[0..buffer.line_to_byte(1)]),
            [expected.clone()]
        );
        assert_eq!(
            fold_candidates_all(&second, &buffer, language.id),
            [expected.clone()]
        );
        assert_eq!(fold_at(&second, &buffer, language.id, 0), Some(expected));
        assert!(Arc::ptr_eq(&first.1, &second.1));
        assert_eq!(super::SCANS.get(), 1);

        let mut carets = SelectionSet::caret(0);
        let above = "above();\n";
        let edit = Transaction::new(
            vec![Change::new(0..0, above)],
            carets.clone(),
            carets.clone(),
        )
        .apply(&mut buffer, &mut carets)
        .unwrap();
        state.apply(&edit);
        let edited = state.snapshot();
        assert!(!Arc::ptr_eq(&edited.1, &first.1));
        assert!(edited.1.get().is_none());
        assert!(first.1.get().is_some());

        state.reparse(&buffer);
        let reparsed = state.snapshot();
        assert!(!Arc::ptr_eq(&reparsed.1, &edited.1));
        assert_eq!(
            fold_candidates_all(&reparsed, &buffer, language.id),
            [group(above.len(), buffer.len_bytes())]
        );
        assert_eq!(super::SCANS.get(), 2);
    }

    #[test]
    fn plain_json_has_no_regions() {
        let source = "{\n//#region\n\"key\": 1\n//#endregion\n}";
        assert!(groups("a.json", source).is_empty());
    }

    #[test]
    fn marker_keywords_can_span_rope_chunks() {
        const LEN: usize = 4096;
        let probe = Buffer::new(&" ".repeat(LEN));
        let split = probe.chunks(0..LEN).unwrap().next().unwrap().len();
        for (begin, end, keyword) in [
            ("//#region", "//#endregion", "region"),
            ("// <editor-fold>", "// </editor-fold>", "editor-fold"),
        ] {
            let start = split - begin.find(keyword).unwrap() - keyword.len() / 2;
            let mut source = format!("{}\n{begin}\nbody();\n{end}\n", " ".repeat(start - 1));
            let end = source.len() - 1;
            source.push_str(&" ".repeat(LEN - source.len()));
            let buffer = Buffer::new(&source);
            assert_eq!(buffer.chunks(0..LEN).unwrap().next().unwrap().len(), split);
            assert_eq!(groups("a.ts", &source), [group(start, end)]);
        }
    }
}
