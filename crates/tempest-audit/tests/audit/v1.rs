use std::{collections::BTreeMap, path::PathBuf};

use crate::{
    AuditReport, AuditWarning, DeclaredDependency, DependencySection, PackageManager, Relation,
    npm,
    parser::{OutputError, ReportBuilder},
    v1,
};

const LEGACY: &[u8] = include_bytes!("../../../../fixtures/audit/npm/legacy.json");
const PNPM_CLEAN: &[u8] = include_bytes!("../../../../fixtures/audit/pnpm/clean.json");
const PNPM_FINDINGS: &[u8] = include_bytes!("../../../../fixtures/audit/pnpm/findings.json");
const PNPM_WORKSPACE: &[u8] = include_bytes!("../../../../fixtures/audit/pnpm/workspace.json");
const PNPM_ERROR: &[u8] = include_bytes!("../../../../fixtures/audit/pnpm/error.json");
const PNPM_MALFORMED: &[u8] = include_bytes!("../../../../fixtures/audit/pnpm/malformed.json");
const CLASSIC_CLEAN: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-classic/clean.jsonl");
const CLASSIC_FINDINGS: &[u8] =
    include_bytes!("../../../../fixtures/audit/yarn-classic/findings.jsonl");
const CLASSIC_ERROR: &[u8] = include_bytes!("../../../../fixtures/audit/yarn-classic/error.jsonl");
const CLASSIC_MALFORMED: &[u8] =
    include_bytes!("../../../../fixtures/audit/yarn-classic/malformed.jsonl");

fn report(
    manager: PackageManager,
    stdout: &[u8],
    importer: &str,
    declared: &[&str],
) -> Result<AuditReport, OutputError> {
    let declared = BTreeMap::from_iter(declared.iter().map(|&name| {
        (
            name.to_owned(),
            DeclaredDependency {
                name: name.to_owned(),
                section: DependencySection::Dependencies,
                declared: "*".into(),
            },
        )
    }));
    let mut out = ReportBuilder::new(&declared);
    match manager {
        PackageManager::Npm => npm::parse(stdout, &mut out)?,
        PackageManager::Pnpm => v1::parse_pnpm(stdout, importer, &mut out)?,
        PackageManager::Yarn => v1::parse_classic(stdout, &mut out)?,
        PackageManager::Bun => unreachable!(),
    }
    Ok(out.finish(manager, None, PathBuf::new()))
}

#[test]
fn maps_pnpm_paths_to_declared_dependencies() {
    let report = report(
        PackageManager::Pnpm,
        PNPM_FINDINGS,
        ".",
        &["@scope/direct", "parent"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.findings[0].dependency.name, "@scope/direct");
    assert_eq!(report.findings[0].hits[0].relation, Some(Relation::Direct));
    assert_eq!(report.findings[1].dependency.name, "parent");
    assert_eq!(
        report.findings[1].hits[0].relation,
        Some(Relation::Transitive {
            path: vec!["parent".into(), "nested".into()],
        })
    );
}

#[test]
fn strips_a_workspace_importer_prefix() {
    let report = report(
        PackageManager::Pnpm,
        PNPM_WORKSPACE,
        "packages/app",
        &["parent"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 1);
    assert_eq!(report.findings[0].dependency.name, "parent");
    assert_eq!(report.findings[0].hits.len(), 1);
    assert_eq!(
        report.findings[0].hits[0].relation,
        Some(Relation::Transitive {
            path: vec!["parent".into(), "nested".into()],
        })
    );
    assert_eq!(report.unmapped.len(), 2);
    assert_eq!(
        report.unmapped[0].relation,
        Some(Relation::Transitive {
            path: vec!["packages/other".into(), "parent".into(), "nested".into()],
        })
    );
}

#[test]
fn accepts_string_and_numeric_advisory_ids() {
    let report = report(
        PackageManager::Pnpm,
        PNPM_FINDINGS,
        ".",
        &["@scope/direct", "parent"],
    )
    .unwrap();
    assert_eq!(report.findings[0].hits[0].advisory.id, "301");
    assert_eq!(report.findings[1].hits[0].advisory.id, "advisory-beta");
    assert_eq!(report.findings[0].hits[0].fix.as_deref(), Some(">=2.0.0"));
    assert_eq!(report.findings[1].hits[0].fix, None);
}

#[test]
fn reads_yarn_classic_lines_and_ignores_the_summary() {
    let clean = report(PackageManager::Yarn, CLASSIC_CLEAN, ".", &["parent"]).unwrap();
    assert!(clean.findings.is_empty());
    assert!(clean.unmapped.is_empty());
    let report = report(
        PackageManager::Yarn,
        CLASSIC_FINDINGS,
        ".",
        &["parent", "other"],
    )
    .unwrap();
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.findings[1].dependency.name, "parent");
    assert_eq!(report.findings[1].hits[0].advisory.id, "401");
    assert_eq!(report.findings[1].hits[0].installed, ["1.0.0"]);
    assert_eq!(report.findings[0].dependency.name, "other");
    assert_eq!(report.findings[0].hits[0].installed, ["1.0.0", "1.1.0"]);
    assert!(report.unmapped.is_empty());
}

#[test]
fn merges_repeated_advisories_for_one_dependency() {
    let report = report(PackageManager::Pnpm, PNPM_FINDINGS, ".", &["parent"]).unwrap();
    assert_eq!(report.findings.len(), 1);
    let hits = &report.findings[0].hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].installed, ["1.0.0", "1.1.0"]);
}

#[test]
fn routes_the_old_npm_shape_to_this_parser() {
    let report = report(PackageManager::Npm, LEGACY, ".", &["parent"]).unwrap();
    assert_eq!(report.findings.len(), 1);
    let hit = &report.findings[0].hits[0];
    assert_eq!(hit.advisory.id, "201");
    assert_eq!(hit.advisory.cves, ["CVE-2099-0001"]);
    assert_eq!(hit.package, "legacy");
    assert_eq!(
        hit.relation,
        Some(Relation::Transitive {
            path: vec!["parent".into(), "legacy".into()],
        })
    );
}

#[test]
fn keeps_an_undeclared_root_as_unmapped() {
    let report = report(
        PackageManager::Pnpm,
        PNPM_FINDINGS,
        ".",
        &["@scope/direct", "parent"],
    )
    .unwrap();
    assert_eq!(report.unmapped.len(), 1);
    let hit = &report.unmapped[0];
    assert_eq!(hit.advisory.id, "advisory-beta");
    assert_eq!(
        hit.relation,
        Some(Relation::Transitive {
            path: vec!["unknown".into(), "nested".into()],
        })
    );
    assert_eq!(
        report.warnings,
        [AuditWarning::UnmappedAdvisory {
            package: "nested".into(),
            id: "advisory-beta".into(),
        }]
    );
}

#[test]
fn distinguishes_clean_reports_from_manager_errors_and_malformed_output() {
    let clean = report(PackageManager::Pnpm, PNPM_CLEAN, ".", &[]).unwrap();
    assert!(clean.findings.is_empty() && clean.unmapped.is_empty());
    assert!(matches!(
        report(PackageManager::Pnpm, PNPM_ERROR, ".", &[]),
        Err(OutputError::NoLockfile(_))
    ));
    assert!(matches!(
        report(PackageManager::Pnpm, PNPM_MALFORMED, ".", &[]),
        Err(OutputError::Invalid(_))
    ));
    assert!(matches!(
        report(PackageManager::Yarn, CLASSIC_ERROR, ".", &[]),
        Err(OutputError::Manager(_))
    ));
    assert!(matches!(
        report(PackageManager::Yarn, CLASSIC_MALFORMED, ".", &[]),
        Err(OutputError::Invalid(_))
    ));
}
