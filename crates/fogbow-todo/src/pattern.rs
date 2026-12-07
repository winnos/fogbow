use regex::{Regex, RegexBuilder};
use std::{error::Error, fmt};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pattern {
    pub name: String,
    pub regex: String,
    pub case_sensitive: bool,
}

pub struct Patterns {
    compiled: Vec<(String, Regex)>,
}

impl Patterns {
    pub fn new(user: &[Pattern]) -> Result<Self, PatternError> {
        let built_in = [("TODO", r"\bTODO\b", false), ("FIXME", r"\bFIXME\b", false)];
        let custom = user.iter().map(|pattern| {
            (
                pattern.name.as_str(),
                pattern.regex.as_str(),
                pattern.case_sensitive,
            )
        });
        let compiled = built_in
            .into_iter()
            .chain(custom)
            .map(|(name, regex, case_sensitive)| {
                RegexBuilder::new(regex)
                    .case_insensitive(!case_sensitive)
                    .build()
                    .map(|regex| (name.to_owned(), regex))
                    .map_err(|error| PatternError {
                        name: name.to_owned(),
                        message: error.to_string(),
                    })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { compiled })
    }

    pub fn names(&self) -> Vec<&str> {
        self.compiled
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    pub(crate) fn first_match(&self, line: &str) -> Option<(usize, &str)> {
        self.compiled
            .iter()
            .filter_map(|(name, regex)| {
                regex.find(line).map(|found| (found.start(), name.as_str()))
            })
            .min_by_key(|&(start, _)| start)
    }
}

#[derive(Debug)]
pub struct PatternError {
    pub name: String,
    pub message: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid TODO pattern {:?}: {}", self.name, self.message)
    }
}

impl Error for PatternError {}
