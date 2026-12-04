use std::{path::PathBuf, time::Instant};

use tempest_scopes::Matcher;

use crate::state::measurement::{ScopeMatchReading, ScopePatternReading};

const PATH_COUNT: usize = 100_000;
const PATTERNS: [(&str, usize); 3] = [
    ("*.ts", 16_667),
    ("src/**/*.ts && !**/*.test.ts", 5_000),
    (
        "(src/** || lib/**) && !(*.test.* || *.spec.* || **/__tests__/**) && !**/generated/**",
        42_666,
    ),
];

fn workload() -> Vec<PathBuf> {
    let roots = ["src", "src", "lib", "docs", "assets"];
    let extensions = ["ts", "tsx", "js", "json", "md", "css"];
    (0..PATH_COUNT)
        .map(|index| {
            let depth = index % 8 + 1;
            let mut path = PathBuf::new();
            if depth > 1 {
                path.push(roots[index / 8 % roots.len()]);
            }
            if depth > 2 {
                let folder = if index.is_multiple_of(37) {
                    "__tests__"
                } else if index.is_multiple_of(31) {
                    "generated"
                } else if index.is_multiple_of(73) {
                    "tài-liệu"
                } else {
                    "nested"
                };
                path.push(folder);
            }
            for _ in 3..depth {
                path.push("nested");
            }
            let suffix = match index % 20 {
                0 => ".test",
                1 => ".spec",
                _ => "",
            };
            let extension = extensions[index % extensions.len()];
            path.push(format!("file-{index}{suffix}.{extension}"));
            path
        })
        .collect()
}

pub fn measure() -> ScopeMatchReading {
    let paths = workload();
    let started = Instant::now();
    let matchers = PATTERNS.map(|(pattern, expected)| (Matcher::new(pattern).unwrap(), expected));
    let compile_ms = started.elapsed().as_secs_f64() * 1_000.;
    let mut complete = true;
    let patterns = matchers.map(|(matcher, expected)| {
        let count = || paths.iter().filter(|path| matcher.is_match(path)).count();
        let matches = count();
        complete &= matches == expected;
        let samples_ms = std::array::from_fn(|_| {
            let started = Instant::now();
            let matches = count();
            let elapsed = started.elapsed().as_secs_f64() * 1_000.;
            complete &= matches == expected;
            elapsed
        });
        ScopePatternReading {
            matches,
            expected,
            samples_ms,
        }
    });
    ScopeMatchReading {
        complete,
        paths: paths.len(),
        compile_ms,
        patterns,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn the_workload_has_exactly_100000_unique_relative_paths() {
        let paths = workload();
        assert_eq!(paths.len(), 100_000);
        assert_eq!(paths.iter().collect::<HashSet<_>>().len(), 100_000);
        assert!(paths.iter().all(|path| path.is_relative()));
        let depths: HashSet<_> = paths.iter().map(|path| path.components().count()).collect();
        assert_eq!(depths, (1..=8).collect());
    }

    #[test]
    fn the_workload_times_vietnamese_paths_that_the_widest_pattern_includes() {
        let matcher = Matcher::new(PATTERNS[2].0).unwrap();
        let vietnamese: Vec<_> = workload()
            .into_iter()
            .filter(|path| !path.to_str().unwrap().is_ascii())
            .collect();
        assert!(
            vietnamese.len() >= 100,
            "{} non-ASCII paths",
            vietnamese.len()
        );
        assert!(
            vietnamese
                .iter()
                .any(|path| path.starts_with("src") && matcher.is_match(path))
        );
    }

    #[test]
    fn the_workload_is_deterministic() {
        assert_eq!(workload(), workload());
    }

    #[test]
    fn pinned_match_counts_equal_a_naive_reference() {
        let mut counts = [0; 3];
        for path in workload() {
            let name = path.file_name().unwrap().to_str().unwrap();
            let ts = name.ends_with(".ts");
            let src = path.starts_with("src");
            let excluded_folder = path
                .parent()
                .unwrap()
                .iter()
                .any(|part| part == "__tests__" || part == "generated");
            counts[0] += usize::from(ts);
            counts[1] += usize::from(src && ts && !name.ends_with(".test.ts"));
            counts[2] += usize::from(
                (src || path.starts_with("lib"))
                    && !name.contains(".test.")
                    && !name.contains(".spec.")
                    && !excluded_folder,
            );
        }
        assert_eq!(counts, PATTERNS.map(|(_, expected)| expected));
        let reading = measure();
        assert_eq!(reading.patterns.map(|pattern| pattern.matches), counts);
        assert!(reading.complete);
    }
}
