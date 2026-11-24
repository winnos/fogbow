use std::{fs, path::PathBuf};

use serde_json::json;
use tempest_test::{
    BranchHits, Coverage, FileCoverage, LineHits, LineState, parse_istanbul, parse_lcov,
};

#[test]
fn coverage_states_support_lines_and_branches_independently() {
    let file = FileCoverage {
        path: PathBuf::from("shape.js"),
        lines: vec![
            LineHits { line: 1, hits: 2 },
            LineHits { line: 2, hits: 3 },
            LineHits { line: 3, hits: 0 },
        ],
        branches: [
            (2, 0, Some(3)),
            (2, 1, Some(0)),
            (4, 0, Some(2)),
            (4, 1, None),
            (5, 0, None),
            (6, 0, Some(10)),
        ]
        .into_iter()
        .map(|(line, branch, hits)| BranchHits {
            line,
            block: 0,
            branch,
            hits,
        })
        .collect(),
    };
    assert_eq!(
        (1..=7)
            .map(|line| file.line_state(line))
            .collect::<Vec<_>>(),
        [
            Some(LineState::Covered),
            Some(LineState::Partial),
            Some(LineState::Uncovered),
            Some(LineState::Partial),
            Some(LineState::Uncovered),
            Some(LineState::Covered),
            None,
        ]
    );
}

#[test]
fn istanbul_coverage_uses_the_max_statement_count_and_decision_line() {
    let dir = tempfile::tempdir().unwrap();
    let raw = json!({"shape.js": {
        "statementMap": {
            "1": {"start":{"line":2}}, "2":{"start":{"line":2}}, "3":{"start":{"line":5}}
        },
        "s":{"1":4,"2":7,"3":0},
        "fnMap":{"ignored":"extra data"},
        "branchMap":{
            "1":{"loc":{"start":{"line":2}}, "locations":[{"start":{"line":3}},{"start":{"line":4}}]},
            "2":{"locations":[{"start":{"line":8}}]}
        },
        "b":{"1":[7,0],"2":[3]}
    }});
    let parsed = parse_istanbul(raw.to_string().as_bytes(), dir.path(), dir.path()).unwrap();
    assert!(parsed.complete);
    let file = &parsed.files[0];
    assert_eq!(
        file.path,
        dir.path().canonicalize().unwrap().join("shape.js")
    );
    assert_eq!(
        file.lines,
        [LineHits { line: 2, hits: 7 }, LineHits { line: 5, hits: 0 }]
    );
    assert_eq!(
        file.branches
            .iter()
            .map(|b| (b.line, b.block, b.branch, b.hits))
            .collect::<Vec<_>>(),
        [(2, 1, 0, Some(7)), (2, 1, 1, Some(0)), (8, 2, 0, Some(3))]
    );
    assert_eq!(file.line_state(2), Some(LineState::Partial));
    assert_eq!(file.line_state(4), None);
    assert!(parse_istanbul(b"{broken", dir.path(), dir.path()).is_err());
}

#[test]
fn istanbul_coverage_deduplicates_paths_and_filters_outside_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("project");
    fs::create_dir(&root).unwrap();
    let outside = dir.path().join("other");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("portal")).unwrap();
    let entry = |path: &str, count| {
        json!({
            "path": path,
            "statementMap": {"0":{"start":{"line":2}}},
            "s":{"0":count},
            "branchMap":{"5":{"loc":{"start":{"line":2}}}},
            "b":{"5":[count, null]}
        })
    };
    let raw = json!({
        "first": entry("shape.js", 2),
        "second": entry(&format!("file://{}/shape.js", root.display()), 3),
        "out": entry("../other/old.js", 100),
        "symlink": entry("portal/deleted.js", 100)
    });
    let parsed = parse_istanbul(raw.to_string().as_bytes(), &root, &root).unwrap();
    assert_eq!(parsed.files.len(), 1);
    let file = &parsed.files[0];
    assert_eq!(file.path, root.join("shape.js"));
    assert_eq!(file.lines, [LineHits { line: 2, hits: 5 }]);
    assert_eq!(
        file.branches
            .iter()
            .map(|branch| branch.hits)
            .collect::<Vec<_>>(),
        [Some(5), None]
    );

    let mut merged = Coverage {
        files: Vec::new(),
        complete: false,
    };
    merged.merge(parsed.clone());
    merged.merge(parsed);
    assert!(!merged.complete);
    assert_eq!(merged.files[0].lines[0].hits, 10);
    assert_eq!(merged.files[0].branches[0].hits, Some(10));
    assert_eq!(merged.files[0].branches[1].hits, None);
}

#[test]
fn lcov_coverage_reads_crlf_optional_checksums_and_unknown_branches() {
    let dir = tempfile::tempdir().unwrap();
    let trace = b"TN:sample\r\nSF:src/shape.js\r\nFN:1,name\r\nDA:3,0\r\nDA:2,7,checksum\r\nBRDA:2,1,0,7\r\nBRDA:2,1,1,-\r\nend_of_record\r\n";
    let result = parse_lcov(trace, dir.path(), dir.path());
    assert!(result.complete);
    assert_eq!(result.files.len(), 1);
    let file = &result.files[0];
    assert_eq!(
        file.path,
        dir.path().canonicalize().unwrap().join("src/shape.js")
    );
    assert_eq!(
        file.lines,
        [LineHits { line: 2, hits: 7 }, LineHits { line: 3, hits: 0 }]
    );
    assert_eq!(
        file.branches,
        [
            BranchHits {
                line: 2,
                block: 1,
                branch: 0,
                hits: Some(7)
            },
            BranchHits {
                line: 2,
                block: 1,
                branch: 1,
                hits: None
            },
        ]
    );
    assert_eq!(file.line_state(2), Some(LineState::Partial));
}

#[test]
fn lcov_coverage_keeps_good_records_and_drops_the_malformed_record() {
    let dir = tempfile::tempdir().unwrap();
    let trace = b"SF:a.js\nDA:1,2\nend_of_record\nSF:broken.js\nDA:1,3\nBRDA:2,0,0,bad\nend_of_record\nSF:z.js\nDA:1,4\nend_of_record\nSF:unterminated.js\nDA:1,2\n";
    let result = parse_lcov(trace, dir.path(), dir.path());
    assert!(!result.complete);
    assert_eq!(
        result
            .files
            .iter()
            .map(|file| file.path.file_name().unwrap().to_str().unwrap())
            .collect::<Vec<_>>(),
        ["a.js", "z.js"]
    );
    assert_eq!(result.files[0].lines[0].hits, 2);
    assert_eq!(result.files[1].lines[0].hits, 4);
}
