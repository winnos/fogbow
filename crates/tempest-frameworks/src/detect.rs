use std::path::Path;

use serde_json::Value;
use tempest_project::read_bounded;

use crate::{Framework, Resolved, Source};

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const PRECEDENCE: &[(Framework, &[&str])] = &[
    (Framework::Astro, &["astro"]),
    (Framework::Angular, &["@angular/core"]),
    (Framework::Svelte, &["svelte", "@sveltejs/kit"]),
    (Framework::Vue, &["vue", "nuxt"]),
    (Framework::React, &["react", "next"]),
];

pub(crate) fn framework(root: &Path, path: &Path) -> Option<Resolved> {
    let extension = match path.extension().and_then(|value| value.to_str()) {
        Some("vue") => Some(Framework::Vue),
        Some("svelte") => Some(Framework::Svelte),
        Some("astro") => Some(Framework::Astro),
        _ => None,
    };
    if let Some(framework) = extension {
        return Some(Resolved {
            framework,
            source: Source::Extension,
        });
    }

    path.parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| {
            let manifest = dir.join("package.json");
            let canonical = manifest.canonicalize().ok()?;
            if !canonical.starts_with(root) {
                return None;
            }
            let bytes = read_bounded(&canonical, MAX_MANIFEST_BYTES).ok()?;
            let value = serde_json::from_slice(&bytes).ok()?;
            declared_framework(&value).map(|framework| Resolved {
                framework,
                source: Source::Manifest(manifest),
            })
        })
}

fn declared_framework(manifest: &Value) -> Option<Framework> {
    PRECEDENCE.iter().find_map(|(framework, packages)| {
        ["dependencies", "devDependencies", "peerDependencies"]
            .into_iter()
            .filter_map(|name| manifest.get(name))
            .any(|section| {
                packages
                    .iter()
                    .any(|name| section.get(name).is_some_and(Value::is_string))
            })
            .then_some(*framework)
    })
}
