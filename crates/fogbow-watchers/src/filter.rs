use std::path::{Path, PathBuf};

use regex::Regex;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
    pub path: PathBuf,
    pub line: u32,
    pub column: Option<u32>,
    pub message: String,
}

#[derive(Clone)]
pub(crate) struct Filter(Regex);

impl Filter {
    pub(crate) fn new(template: &str) -> Result<Self, String> {
        let mut pattern = String::from(r"\A");
        let mut start = 0;
        let mut file = false;
        let mut line = false;
        let mut column = false;
        let mut message = false;
        for placeholder in crate::macros::tokens(template) {
            pattern.push_str(&regex::escape(&template[start..placeholder.start()]));
            let (seen, capture) = match placeholder.as_str() {
                "$FILE_PATH$" => (&mut file, r"(?P<file>[^:\r\n]+)"),
                "$LINE$" => (&mut line, r"(?P<line>[0-9]+)"),
                "$COLUMN$" => (&mut column, r"(?P<column>[0-9]+)"),
                "$MESSAGE$" => (&mut message, r"(?P<message>.*)"),
                token => return Err(format!("Unknown output placeholder {token}")),
            };
            if std::mem::replace(seen, true) {
                return Err(format!(
                    "Repeated output placeholder {}",
                    placeholder.as_str()
                ));
            }
            pattern.push_str(capture);
            start = placeholder.end();
        }
        if !(file && line && message) {
            return Err("Expected $FILE_PATH$, $LINE$ and $MESSAGE$ in output filter".into());
        }
        pattern.push_str(&regex::escape(&template[start..]));
        pattern.push_str(r"\z");
        Regex::new(&pattern)
            .map(Self)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn problem(&self, cwd: &Path, bytes: &[u8]) -> Option<Problem> {
        let line = String::from_utf8_lossy(bytes.strip_suffix(b"\r").unwrap_or(bytes));
        let fields = self.0.captures(&line)?;
        let column = match fields.name("column") {
            Some(column) => Some(column.as_str().parse().ok()?),
            None => None,
        };
        Some(Problem {
            path: cwd.join(&fields["file"]),
            line: fields["line"].parse().ok()?,
            column,
            message: fields["message"].to_owned(),
        })
    }
}
