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
    offset: usize,
}
impl Folded {
    fn position(&self, index: usize) -> Range<usize> {
        if self.positions.is_empty() {
            self.offset + index..self.offset + index + 1
        } else {
            self.positions[index].clone()
        }
    }
}
fn fold(text: &str, offset: usize) -> Folded {
    if text.is_ascii() {
        return Folded {
            text: text.to_owned(),
            positions: Vec::new(),
            offset,
        };
    }
    let mut folded = Folded {
        text: String::new(),
        positions: Vec::new(),
        offset,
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
    score_prepared(matcher, query, &PreparedCandidate::new(candidate))
}
fn score_prepared(
    matcher: &SkimMatcherV2,
    query: &str,
    candidate: &PreparedCandidate,
) -> Option<Match> {
    if query.is_empty() {
        return Some(Match {
            score: 0,
            positions: Vec::new(),
        });
    }
    let (score, indices, folded) =
        if let Some((score, indices)) = matcher.fuzzy_indices(&candidate.base.text, query) {
            (score, indices, &candidate.base)
        } else {
            let (score, indices) = matcher.fuzzy_indices(&candidate.full.text, query)?;
            (score, indices, &candidate.full)
        };
    let mut positions: Vec<_> = indices.iter().map(|i| folded.position(*i)).collect();
    let basename_bonus = positions
        .iter()
        .filter(|range| range.start >= candidate.basename)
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

pub fn fold_text(text: &str) -> String {
    fold(text, 0).text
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

/// Normalize each indexed path once, retaining original grapheme coordinates.
pub struct PreparedCandidate {
    basename: usize,
    full: Folded,
    base: Folded,
}
impl PreparedCandidate {
    pub fn new(text: &str) -> Self {
        let basename = text.rfind(['/', '\\']).map_or(0, |i| i + 1);
        Self {
            basename,
            full: fold(text, 0),
            base: fold(&text[basename..], basename),
        }
    }
}

pub fn rank_cancellable(
    query: &str,
    candidates: &[PreparedCandidate],
    cancelled: impl Fn() -> bool,
) -> Option<Vec<RankedMatch>> {
    let matcher = SkimMatcherV2::default().ignore_case();
    let query = fold(query, 0).text;
    let mut results = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        // Running synchronous work must cooperate too; dropping its future alone
        // cannot interrupt a scorer that is already executing on another thread.
        if cancelled() {
            return None;
        }
        if let Some(matched) = score_prepared(&matcher, &query, candidate) {
            results.push(RankedMatch { index, matched });
        }
    }
    if cancelled() {
        return None;
    }
    results.sort_by_key(|matched| std::cmp::Reverse(matched.matched.score));
    if cancelled() {
        return None;
    }
    Some(results)
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn superseded_matching_stops_before_visiting_the_remaining_candidates() {
        let candidates: Vec<_> = (0..1000)
            .map(|n| PreparedCandidate::new(&format!("src/file-{n}.ts")))
            .collect();
        let visits = Cell::new(0);
        let result = rank_cancellable("file", &candidates, || {
            visits.set(visits.get() + 1);
            visits.get() >= 5
        });
        assert!(result.is_none(), "cancelled work finished the full index");
        assert_eq!(visits.get(), 5);
    }
}
