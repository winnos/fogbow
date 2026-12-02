use std::path::{Path, PathBuf};

const EXTENSIONS: &[&str] = &[
    "ts", "tsx", "d.ts", "js", "jsx", "mts", "cts", "mjs", "cjs", "json",
];

pub(crate) fn append_extension(path: &Path, extension: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    name.into()
}

fn existing_file(path: &Path) -> Option<PathBuf> {
    path.is_file().then(|| path.canonicalize().ok()).flatten()
}

pub(crate) fn probe(candidate: &Path) -> Option<PathBuf> {
    if let Some(file) = existing_file(candidate).or_else(|| {
        EXTENSIONS
            .iter()
            .find_map(|ext| existing_file(&append_extension(candidate, ext)))
    }) {
        return Some(file);
    }
    if matches!(
        candidate.extension().and_then(|ext| ext.to_str()),
        Some("js" | "jsx" | "mjs" | "cjs")
    ) && !candidate.exists()
        && let Some(file) = ["ts", "tsx", "mts", "cts"]
            .iter()
            .find_map(|ext| existing_file(&candidate.with_extension(ext)))
    {
        return Some(file);
    }
    if candidate.is_dir() {
        let index = candidate.join("index");
        return EXTENSIONS
            .iter()
            .find_map(|ext| existing_file(&append_extension(&index, ext)));
    }
    None
}

pub(crate) fn probe_typescript(candidate: &Path) -> Option<PathBuf> {
    let substitutions: &[&str] = match candidate.extension().and_then(|ext| ext.to_str()) {
        Some("js" | "jsx") => &["ts", "tsx", "d.ts"],
        Some("mjs") => &["mts", "d.mts"],
        Some("cjs") => &["cts", "d.cts"],
        _ => return probe(candidate),
    };
    substitutions
        .iter()
        .find_map(|extension| existing_file(&candidate.with_extension(extension)))
        .or_else(|| probe(candidate))
}
