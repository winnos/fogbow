//! Editor presentation for dependency metadata.
use std::time::{Duration, SystemTime};

use nodejs_semver::Version;
use tempest_lsp::{
    hover::{Markup, MarkupKind},
    inlay_hints::Kind,
};
use tempest_npm::{Hint, Installed, Source, SpecKind};
use tempest_text::{Buffer, Change};

use super::lsp::{HoverAnswer, InlayHint};

pub(crate) fn inlays(hints: &[Hint], buffer: &Buffer) -> Vec<InlayHint> {
    hints
        .iter()
        .filter_map(|hint| {
            let upgrade = outdated(hint).or_else(|| advisory_upgrade(hint))?;
            let byte = (hint.declared_range.end + 1).min(buffer.len_bytes());
            Some(InlayHint {
                byte,
                label: format!("→ {upgrade}"),
                kind: Kind::Other,
                padding_left: true,
                padding_right: false,
            })
        })
        .collect()
}

fn outdated(hint: &Hint) -> Option<&str> {
    let latest = hint.latest.as_deref()?;
    let compatible = hint
        .compatible
        .as_deref()
        .or_else(|| matches!(hint.spec, SpecKind::Range).then_some(hint.declared.as_str()))?;
    (Version::parse(latest).ok()? > Version::parse(compatible).ok()?).then_some(latest)
}

fn advisory_upgrade(hint: &Hint) -> Option<&str> {
    hint.safe.as_deref().filter(|_| hint.installed_vulnerable)
}

pub(crate) fn dependency_at(hints: &[Hint], byte: usize) -> Option<&Hint> {
    hints
        .iter()
        .find(|hint| hint.name_range.contains(&byte) || hint.declared_range.contains(&byte))
}

pub(crate) fn hover(hint: &Hint, now: SystemTime) -> HoverAnswer {
    let installed = match &hint.installed {
        Installed::Version { version, .. } => version,
        Installed::NotInstalled => "not installed",
    };
    let mut lines = vec![
        hint.name.clone(),
        format!("Declared: {}", hint.declared),
        format!("Installed: {installed}"),
    ];
    if let Some(latest) = &hint.latest {
        lines.push(format!("Latest: {latest}"));
    }
    if let Some(compatible) = &hint.compatible {
        lines.push(format!("Highest in range: {compatible}"));
    }
    if let Some((source, fetched_at)) = hint.source.zip(hint.fetched_at) {
        let source = match source {
            Source::TempestCache => "Tempest cache",
            Source::NpmCache => "npm cache",
        };
        let age = now.duration_since(fetched_at).unwrap_or_default();
        lines.push(format!("Source: {source}, {}", age_text(age)));
    } else {
        lines.push("No cached version data. Populate the local npm cache or enable registry checks in Frameworks settings.".into());
    }
    if hint.private_registry {
        lines.push("Private registry. Automatic version fixes are unavailable.".into());
    }
    if let Some((candidate, date)) = advisory_candidate(hint) {
        lines.push(format!("Candidate {candidate} · {LAST_CHECK} ({date})"));
    }
    HoverAnswer {
        contents: lines
            .into_iter()
            .map(|text| Markup {
                kind: MarkupKind::PlainText,
                text,
            })
            .collect(),
        range: None,
    }
}

pub(crate) const LAST_CHECK: &str = "no advisories in the last check";

fn advisory_candidate(hint: &Hint) -> Option<(&str, String)> {
    let version = hint.safe.as_deref()?;
    let checked_at = hint.advisory_checked_at?;
    let seconds = i64::try_from(
        checked_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_secs(),
    )
    .ok()?;
    Some((version, super::git_log::date_label(seconds)))
}

fn age_text(age: Duration) -> String {
    let (value, unit) = match age.as_secs() {
        0..60 => return "just now".into(),
        seconds @ 60..3600 => (seconds / 60, "minute"),
        seconds @ 3600..86400 => (seconds / 3600, "hour"),
        seconds => (seconds / 86400, "day"),
    };
    let plural = if value == 1 { "" } else { "s" };
    format!("{value} {unit}{plural} ago")
}

#[derive(Clone)]
pub(crate) struct Fix {
    pub label: String,
    pub change: Change,
}

pub(crate) fn fixes(hints: &[Hint], byte: usize) -> Vec<Fix> {
    let Some(hint) = hints
        .iter()
        .find(|hint| hint.declared_range.start <= byte && byte <= hint.declared_range.end)
    else {
        return Vec::new();
    };
    let latest = outdated(hint);
    let mut fixes: Vec<_> = latest
        .and_then(|latest| upgrade(hint, latest, format!("Update to {latest} (latest)")))
        .into_iter()
        .collect();
    if let Some((candidate, date)) = advisory_candidate(hint)
        && (latest.is_some() || advisory_upgrade(hint).is_some())
        && Some(candidate) != latest
        && let Some(fix) = upgrade(
            hint,
            candidate,
            format!("Update to {candidate} · {LAST_CHECK} ({date})"),
        )
    {
        fixes.push(fix);
    }
    fixes
}

fn upgrade(hint: &Hint, version: &str, label: String) -> Option<Fix> {
    if !hint.upgrade_fix_allowed || hint.private_registry {
        return None;
    }
    let version = Version::parse(version).ok()?;
    let (alias, range) = match &hint.spec {
        SpecKind::Range => ("", hint.declared.as_str()),
        SpecKind::Alias { target } => {
            let tail = hint
                .declared
                .strip_prefix("npm:")?
                .strip_prefix(target)?
                .strip_prefix('@')?;
            (&hint.declared[..hint.declared.len() - tail.len()], tail)
        }
        _ => return None,
    };
    let (operator, value) = match range.as_bytes().first() {
        Some(b'^' | b'~') => range.split_at(1),
        _ => ("", range),
    };
    let short = !operator.is_empty()
        && !value.is_empty()
        && value.split('.').count() <= 3
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
    // The npm version parser also accepts a version prefix of a compound range.
    let exact = value.strip_prefix(['v', 'V']).unwrap_or(value);
    if !short && !Version::parse(exact).is_ok_and(|parsed| parsed.to_string() == exact) {
        return None;
    }
    // The replacement stays within the quoted JSON value, preserving the operator
    // and the package name of a registry alias.
    Some(Fix {
        label,
        change: Change::new(
            hint.declared_range.clone(),
            format!("{alias}{operator}{version}"),
        ),
    })
}
