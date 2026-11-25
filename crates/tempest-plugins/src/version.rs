#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    text: String,
    parsed: nodejs_semver::Version,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > nodejs_semver::MAX_LENGTH {
            return None;
        }
        let (core, build) = match text.split_once('+') {
            Some((core, build)) => (core, Some(build)),
            None => (text, None),
        };
        let parsed = nodejs_semver::Version::parse(core).ok()?;
        if parsed.to_string() != core {
            return None;
        }
        // The parser preserves out-of-range numeric identifiers as text.
        if let Some((_, prerelease)) = core.split_once('-')
            && prerelease.split('.').any(|part| {
                part.len() > 1 && part.starts_with('0') && part.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return None;
        }
        // Build metadata allows leading zeroes and has no effect on precedence.
        if let Some(build) = build
            && !build.split('.').all(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
        Some(Self {
            text: text.to_owned(),
            parsed,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub(crate) fn satisfies(&self, range: &nodejs_semver::Range) -> bool {
        self.parsed.satisfies(range)
    }
}
