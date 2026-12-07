use std::{collections::BTreeMap, path::PathBuf};

use crate::{
    AuditReport, AuditWarning, DeclaredDependency, DependencySection, PackageManager, Relation,
    berry,
    parser::{OutputError, ReportBuilder},
};

const CLEAN: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-berry/clean.jsonl");
const FINDINGS: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-berry/findings.jsonl");
const ERROR: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-berry/error.jsonl");
const MALFORMED: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-berry/malformed.jsonl");
const GRAPH: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-berry/info.jsonl");
const GRAPH_CYCLE: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-berry/info-cycle.jsonl");
const GRAPH_MALFORMED: &[u8] =
    include_bytes!("../../../../fixtures/audit/yarn-berry/info-malformed.jsonl");

fn report(
    stdout: &[u8],
    graph: Option<&[u8]>,
    workspace: &str,
    declared: &[&str],
) -> Result<AuditReport, OutputError> {
    let declared = BTreeMap::from_iter(declared.iter().map(|&name| {
        (
            name.to_owned(),
            DeclaredDependency {
                name: name.to_owned(),
                section: DependencySection::Dependencies,
                declared: "^1.0.0".into(),
            },
        )
    }));
    let mut out = ReportBuilder::new(&declared);
    berry::parse_audit(stdout)?.map(graph, workspace, &mut out);
    Ok(out.finish(PackageManager::Yarn, Some("4.12.0".into()), PathBuf::new()))
}

#[test]
fn maps_a_direct_finding() {
    let report = report(
        FINDINGS,
        Some(GRAPH),
        "packages/app",
        &["direct", "@scope/alias"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 2);
    for (finding, declaration, package, id) in [
        (&report.findings[0], "@scope/alias", "nested", "502"),
        (&report.findings[1], "direct", "direct", "501"),
    ] {
        assert_eq!(finding.dependency.name, declaration);
        assert_eq!(finding.hits.len(), 1);
        assert_eq!(finding.hits[0].package, package);
        assert_eq!(finding.hits[0].advisory.id, id);
        assert_eq!(finding.hits[0].relation, Some(Relation::Direct));
        assert_eq!(finding.hits[0].installed, ["1.0.0"]);
    }
}

#[test]
fn maps_a_deep_transitive_finding_with_its_full_path() {
    let report = report(
        FINDINGS,
        Some(GRAPH),
        "packages/app",
        &["parent", "healthy-parent"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 1);
    let finding = &report.findings[0];
    assert_eq!(finding.dependency.name, "parent");
    assert_eq!(finding.hits.len(), 1);
    assert_eq!(finding.hits[0].advisory.id, "502");
    assert_eq!(finding.hits[0].installed, ["1.0.0"]);
    assert_eq!(
        finding.hits[0].relation,
        Some(Relation::Transitive {
            path: vec!["parent".into(), "leaf-parent".into(), "nested".into()],
        })
    );
}

#[test]
fn survives_a_cycle_in_the_graph() {
    let report = report(FINDINGS, Some(GRAPH_CYCLE), "packages/app", &["parent"]).unwrap();
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].hits.len(), 1);
    assert_eq!(report.findings[0].hits[0].advisory.id, "502");
    assert_eq!(
        report.findings[0].hits[0].relation,
        Some(Relation::Transitive {
            path: vec!["parent".into(), "leaf-parent".into(), "nested".into()],
        })
    );
}

#[test]
fn sends_every_hit_to_unmapped_when_the_graph_is_missing() {
    for (graph, workspace) in [
        (None, "packages/app"),
        (Some(GRAPH_MALFORMED), "packages/app"),
        (Some(GRAPH), "unknown"),
    ] {
        let report = report(FINDINGS, graph, workspace, &["direct", "parent", "orphan"]).unwrap();
        assert!(report.findings.is_empty());
        let ids: Vec<_> = report
            .unmapped
            .iter()
            .map(|hit| hit.advisory.id.as_str())
            .collect();
        assert_eq!(ids, ["501", "502", "503"]);
        assert!(report.unmapped.iter().all(|hit| hit.relation.is_none()));
        assert!(report.warnings.contains(&AuditWarning::GraphUnavailable));
    }
}

#[test]
fn sends_an_unreachable_package_to_unmapped() {
    let report = report(
        FINDINGS,
        Some(GRAPH),
        "packages/app",
        &["direct", "parent", "orphan"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.unmapped.len(), 1);
    assert_eq!(report.unmapped[0].package, "orphan");
    assert_eq!(report.unmapped[0].advisory.id, "503");
    assert_eq!(report.unmapped[0].relation, None);
    assert_eq!(
        report.warnings,
        [AuditWarning::UnmappedAdvisory {
            package: "orphan".into(),
            id: "503".into(),
        }]
    );
}

#[test]
fn skips_lines_it_cannot_parse_with_a_warning() {
    let report = report(MALFORMED, Some(GRAPH), "packages/app", &["direct"]).unwrap();
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].hits[0].advisory.id, "501");
    assert_eq!(report.warnings, [AuditWarning::MalformedLine { line: 2 }]);
}

#[test]
fn distinguishes_the_clean_message_from_an_error_and_unknown_output() {
    let clean = report(CLEAN, Some(GRAPH), "packages/app", &["direct"]).unwrap();
    assert!(clean.findings.is_empty() && clean.unmapped.is_empty() && clean.warnings.is_empty());
    assert!(
        matches!(report(ERROR, None, ".", &[]), Err(OutputError::Manager(summary)) if summary == "Audit request failed.")
    );
    assert!(matches!(
        report(b"{\"value\":", None, ".", &[]),
        Err(OutputError::Invalid(_))
    ));
}

#[test]
fn retains_versions_that_cannot_be_reached() {
    let stdout = br#"{"value":"direct","children":{"ID":"string-id","Issue":"Example issue","Severity":"high","Vulnerable Versions":"<2.0.0","Tree Versions":["1.0.0","1.1.0"]}}"#;
    let report = report(stdout, Some(GRAPH), "packages/app", &["direct"]).unwrap();
    assert_eq!(report.findings[0].hits[0].installed, ["1.0.0"]);
    assert_eq!(report.unmapped.len(), 1);
    assert_eq!(report.unmapped[0].advisory.id, "string-id");
    assert_eq!(report.unmapped[0].installed, ["1.1.0"]);
}
