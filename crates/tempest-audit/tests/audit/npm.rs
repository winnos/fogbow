use std::{collections::BTreeMap, path::PathBuf};

use crate::{
    AuditReport, AuditWarning, DeclaredDependency, DependencySection, PackageManager, Relation,
    Severity, npm,
    parser::{OutputError, ReportBuilder},
};

const CLEAN: &[u8] = include_bytes!("../../../../fixtures/audit/npm/clean.json");
const FINDINGS: &[u8] = include_bytes!("../../../../fixtures/audit/npm/findings.json");
const CYCLE: &[u8] = include_bytes!("../../../../fixtures/audit/npm/cycle.json");
const ERROR: &[u8] = include_bytes!("../../../../fixtures/audit/npm/error.json");
const MALFORMED: &[u8] = include_bytes!("../../../../fixtures/audit/npm/malformed.json");

fn report(stdout: &[u8], declared: &[&str]) -> Result<AuditReport, OutputError> {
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
    npm::parse(stdout, &mut out)?;
    Ok(out.finish(PackageManager::Npm, None, PathBuf::new()))
}

#[test]
fn reports_no_findings_for_a_clean_tree() {
    let report = report(CLEAN, &["direct"]).unwrap();
    assert!(report.findings.is_empty());
    assert!(report.unmapped.is_empty());
    assert!(report.warnings.is_empty());
}

#[test]
fn maps_a_direct_vulnerability() {
    let report = report(FINDINGS, &["direct"]).unwrap();
    assert_eq!(report.findings.len(), 1);
    let finding = &report.findings[0];
    assert_eq!(finding.dependency.name, "direct");
    assert_eq!(finding.hits.len(), 1);
    let hit = &finding.hits[0];
    assert_eq!(hit.package, "direct");
    assert_eq!(hit.relation, Some(Relation::Direct));
    assert_eq!(hit.advisory.id, "101");
    assert_eq!(hit.advisory.severity, Severity::High);
}

#[test]
fn maps_a_transitive_vulnerability_to_every_declaring_dependency() {
    let report = report(FINDINGS, &["direct", "left", "right", "orphan"]).unwrap();
    assert_eq!(report.findings.len(), 4);
    for path in [vec!["left", "nested"], vec!["right", "middle", "nested"]] {
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.dependency.name == path[0])
            .unwrap();
        assert_eq!(finding.hits.len(), 1);
        assert_eq!(finding.hits[0].advisory.id, "102");
        assert_eq!(finding.hits[0].package, "nested");
        assert_eq!(
            finding.hits[0].relation,
            Some(Relation::Transitive {
                path: path.into_iter().map(str::to_owned).collect()
            })
        );
    }
    assert!(report.unmapped.is_empty());
}

#[test]
fn maps_a_direct_advisory_to_its_other_declaring_parents_once() {
    let mut data: serde_json::Value = serde_json::from_slice(FINDINGS).unwrap();
    data["vulnerabilities"]["nested"]["isDirect"] = true.into();
    let report = report(
        &serde_json::to_vec(&data).unwrap(),
        &["nested", "left", "right"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 3);
    for (name, relation) in [
        (
            "left",
            Relation::Transitive {
                path: vec!["left".into(), "nested".into()],
            },
        ),
        ("nested", Relation::Direct),
        (
            "right",
            Relation::Transitive {
                path: vec!["right".into(), "middle".into(), "nested".into()],
            },
        ),
    ] {
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.dependency.name == name)
            .unwrap();
        assert_eq!(finding.hits.len(), 1);
        assert_eq!(finding.hits[0].advisory.id, "102");
        assert_eq!(finding.hits[0].relation, Some(relation));
    }
}

#[test]
fn survives_a_cycle_in_effects() {
    let report = report(CYCLE, &["root"]).unwrap();
    assert_eq!(report.findings.len(), 1);
    let hits = &report.findings[0].hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].advisory.id, "104");
    assert_eq!(
        hits[0].relation,
        Some(Relation::Transitive {
            path: vec!["root".into(), "a".into(), "b".into()],
        })
    );
    assert!(report.unmapped.is_empty());
}

#[test]
fn keeps_an_undeclared_root_as_unmapped() {
    let report = report(FINDINGS, &["direct", "left", "right"]).unwrap();
    assert_eq!(report.unmapped.len(), 1);
    assert_eq!(report.unmapped[0].advisory.id, "103");
    assert_eq!(report.unmapped[0].relation, Some(Relation::Direct));
    assert_eq!(
        report.warnings,
        [AuditWarning::UnmappedAdvisory {
            package: "orphan".into(),
            id: "103".into(),
        }]
    );
}

#[test]
fn reads_the_missing_lockfile_error() {
    assert!(matches!(
        report(ERROR, &[]),
        Err(OutputError::NoLockfile(summary)) if summary.contains("existing lockfile")
    ));
}

#[test]
fn rejects_malformed_output() {
    assert!(matches!(
        report(MALFORMED, &[]),
        Err(OutputError::Invalid(summary)) if summary.contains("EOF")
    ));
    assert!(matches!(
        report(br#"{"error":{"code":"ERR_BAD","summary":"Registry returned an error"}}"#, &[]),
        Err(OutputError::Manager(summary)) if summary == "Registry returned an error"
    ));
}
