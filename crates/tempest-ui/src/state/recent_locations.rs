//! Case-insensitive filtering that preserves the history order.

/// Snippet text is already lowercase.
pub fn shown(rows: &[(&str, &str, &str, bool)], query: &str, changed_only: bool) -> Vec<usize> {
    let query = query.to_lowercase();
    rows.iter()
        .enumerate()
        .filter(|(_, (_, _, _, changed))| !changed_only || *changed)
        .filter(|(_, (file, crumb, snippet, _))| {
            query.is_empty()
                || file.to_lowercase().contains(&query)
                || crumb.to_lowercase().contains(&query)
                || snippet.contains(&query)
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::shown;

    const ROWS: &[(&str, &str, &str, bool)] = &[
        ("ledger.ts", "Ledger › credit", "total += receipt", false),
        ("store.ts", "Session › expire", "xoá khỏi bộ nhớ", true),
    ];

    #[test]
    fn matches_code_file_name_and_breadcrumb() {
        assert_eq!(shown(ROWS, "receipt", false), [0]);
        assert_eq!(shown(ROWS, "store.ts", false), [1]);
        assert_eq!(shown(ROWS, "› expire", false), [1]);
    }

    #[test]
    fn ignores_case_in_ascii_and_vietnamese() {
        assert_eq!(shown(ROWS, "LEDGER.TS", false), [0]);
        assert_eq!(shown(ROWS, "XOÁ", false), [1]);
    }

    #[test]
    fn an_empty_query_keeps_the_input_order() {
        assert_eq!(shown(ROWS, "", false), [0, 1]);
    }

    #[test]
    fn changed_only_hides_visited_rows_even_when_they_match() {
        assert_eq!(shown(ROWS, "", true), [1]);
        assert!(shown(ROWS, "ledger", true).is_empty());
    }

    #[test]
    fn no_match_returns_no_rows() {
        assert!(shown(ROWS, "missing", false).is_empty());
    }
}
