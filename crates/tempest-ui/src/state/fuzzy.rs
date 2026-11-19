//! Fuzzy scores compare normalized text; highlights span original graphemes.
use fuzzy_matcher::{FuzzyMatcher, skim::SkimMatcherV2};
use std::ops::Range;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i64,
    /// UTF-8 byte ranges in the original candidate, one per matched grapheme.
    pub positions: Vec<Range<usize>>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedMatch {
    pub index: usize,
    pub matched: Match,
}
struct Folded {
    text: String,
    positions: Vec<Range<usize>>,
}
fn fold(text: &str, offset: usize) -> Folded {
    let mut folded = Folded {
        text: String::new(),
        positions: Vec::new(),
    };
    for (start, grapheme) in text.grapheme_indices(true) {
        let nfc: String = grapheme.nfc().collect();
        for ch in nfc.nfd().filter(|ch| !is_combining_mark(*ch)) {
            folded.text.push(match ch {
                'đ' => 'd',
                'Đ' => 'D',
                _ => ch,
            });
            folded
                .positions
                .push(offset + start..offset + start + grapheme.len());
        }
    }
    folded
}
fn score(matcher: &SkimMatcherV2, query: &str, candidate: &str) -> Option<Match> {
    if query.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }
    let basename = candidate.rfind(['/', '\\']).map_or(0, |i| i + 1);
    // Prefer a complete basename match. The scorer supplies word-start,
    // camelCase and consecutive bonuses inside either searchable segment.
    let base = fold(&candidate[basename..], basename);
    let (score, indices, folded) =
        if let Some((score, indices)) = matcher.fuzzy_indices(&base.text, query) {
            (score, indices, base)
        } else {
            let full = fold(candidate, 0);
            let (score, indices) = matcher.fuzzy_indices(&full.text, query)?;
            (score, indices, full)
        };
    let mut positions: Vec<_> = indices
        .iter()
        .map(|i| folded.positions[*i].clone())
        .collect();
    let basename_bonus = positions
        .iter()
        .filter(|range| range.start >= basename)
        .count() as i64
        * 100;
    positions.dedup();
    Some(Match {
        score: score + basename_bonus,
        positions,
    })
}

pub fn match_candidate(query: &str, candidate: &str) -> Option<Match> {
    score(
        &SkimMatcherV2::default().ignore_case(),
        &fold(query, 0).text,
        candidate,
    )
}
/// Ties keep the caller's input order, including the empty-query view.
pub fn rank<'a>(query: &str, candidates: impl IntoIterator<Item = &'a str>) -> Vec<RankedMatch> {
    let matcher = SkimMatcherV2::default().ignore_case();
    let query = fold(query, 0).text;
    let mut results: Vec<_> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            score(&matcher, &query, candidate).map(|matched| RankedMatch { index, matched })
        })
        .collect();
    results.sort_by(|a, b| b.matched.score.cmp(&a.matched.score));
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usrsvc_matches_user_service_ts_with_positions() {
        let result = match_candidate("usrsvc", "src/user.service.ts").unwrap();
        assert_eq!(
            result.positions,
            vec![4..5, 5..6, 7..8, 9..10, 12..13, 14..15]
        );
    }
    #[test]
    fn basename_match_outranks_directory_match() {
        let results = rank("user", ["src/user/entry.ts", "src/user.ts"]);
        assert_eq!(
            results.iter().map(|m| m.index).collect::<Vec<_>>(),
            vec![1, 0]
        );
        assert!(results[0].matched.score > results[1].matched.score);
    }
    #[test]
    fn query_with_vietnamese_letters_matches_by_grapheme() {
        let candidate = "src/ĐườngDẫn.ts";
        let result = match_candidate("đường", candidate).unwrap();
        assert_eq!(
            result
                .positions
                .iter()
                .map(|r| &candidate[r.clone()])
                .collect::<Vec<_>>(),
            vec!["Đ", "ư", "ờ", "n", "g"]
        );
        assert_eq!(
            match_candidate("ĐƯỜNG", candidate).unwrap().positions,
            result.positions
        );
    }
    #[test]
    fn equal_scores_keep_input_order() {
        let candidates = ["a/file.ts", "b/file.ts", "c/file.ts"];
        for query in ["file", ""] {
            let results = rank(query, candidates);
            assert_eq!(
                results.iter().map(|m| m.index).collect::<Vec<_>>(),
                vec![0, 1, 2]
            );
            assert!(
                results
                    .windows(2)
                    .all(|p| p[0].matched.score == p[1].matched.score)
            );
        }
    }
    #[test]
    fn nfd_filename_matches_nfc_query() {
        let candidate = "src/tie\u{302}\u{301}ng.ts";
        let result = match_candidate("tiếng", candidate).unwrap();
        assert_eq!(
            result
                .positions
                .iter()
                .map(|r| &candidate[r.clone()])
                .collect::<String>(),
            "tie\u{302}\u{301}ng"
        );
        assert_eq!(result.positions.len(), 5);
    }
    #[test]
    fn telex_toned_query_usẻ_still_matches_user_service() {
        let result = match_candidate("usẻ", "user.service.ts").unwrap();
        assert_eq!(result.positions, vec![0..1, 1..2, 2..3]);
    }
    #[test]
    fn positions_index_the_original_candidate_after_folding() {
        let candidate = "😀/Đe\u{302}\u{301}m.ts";
        let result = match_candidate("dem", candidate).unwrap();
        assert_eq!(result.positions, vec![5..7, 7..12, 12..13]);
        assert_eq!(
            result
                .positions
                .iter()
                .map(|r| &candidate[r.clone()])
                .collect::<String>(),
            "Đe\u{302}\u{301}m"
        );
    }
}
