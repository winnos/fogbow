use std::{ffi::OsString, path::Path, sync::LazyLock};

use regex::{Matches, Regex};

use crate::Failure;

static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$[A-Za-z_][A-Za-z0-9_]*\$").unwrap());

pub(crate) fn tokens(text: &str) -> Matches<'_, '_> {
    TOKEN.find_iter(text)
}

pub(crate) fn uses_file(text: &str) -> bool {
    tokens(text).any(|token| {
        matches!(
            token.as_str(),
            "$FilePath$" | "$FileDir$" | "$FileName$" | "$FileNameWithoutExtension$"
        )
    })
}

pub(crate) fn expand(text: &str, root: &Path, file: Option<&Path>) -> Result<OsString, Failure> {
    let mut expanded = OsString::new();
    let mut start = 0;
    for token in tokens(text) {
        expanded.push(&text[start..token.start()]);
        let value = match token.as_str() {
            "$ProjectRoot$" => Some(root.as_os_str()),
            "$FilePath$" => file.map(Path::as_os_str),
            "$FileDir$" => file.and_then(Path::parent).map(Path::as_os_str),
            "$FileName$" => file.and_then(Path::file_name),
            "$FileNameWithoutExtension$" => file.and_then(Path::file_stem),
            _ => None,
        }
        .ok_or_else(|| Failure::UnresolvedMacro(token.as_str().to_owned()))?;
        expanded.push(value);
        start = token.end();
    }
    expanded.push(&text[start..]);
    Ok(expanded)
}
