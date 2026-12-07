use std::{io, path::Path};

use fogbow_project::{
    jsonc::{self, ConfigError, Ranged, Value},
    legacy::config_file,
    read_bounded, resolve_path,
};
use globset::{Candidate, GlobBuilder, GlobSet};

use crate::{CONFIG_PATH, Framework, FrameworksError, Resolved, Source};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Debug)]
pub(crate) struct Rule {
    files: GlobSet,
    framework: Framework,
}

pub(crate) fn read(root: &Path) -> Result<Vec<Rule>, FrameworksError> {
    let path = config_file(root, CONFIG_PATH);
    let canonical = resolve_path(&path).map_err(FrameworksError::Io)?;
    if !canonical.starts_with(root) {
        return Err(FrameworksError::OutsideProject);
    }
    let bytes = match read_bounded(&canonical, MAX_CONFIG_BYTES) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(FrameworksError::Io(error)),
    };
    let file = path.to_string_lossy();
    let source = String::from_utf8(bytes).map_err(|error| {
        let offset = error.utf8_error().valid_up_to();
        let prefix = String::from_utf8_lossy(&error.as_bytes()[..offset]);
        FrameworksError::Config(ConfigError::at(&file, &prefix, offset, "Expected UTF-8"))
    })?;
    Config {
        file: &file,
        source: &source,
    }
    .parse()
    .map_err(FrameworksError::Config)
}

pub(crate) fn resolve(rules: &[Rule], relative_path: &Path) -> Option<Resolved> {
    if rules.is_empty() {
        return None;
    }
    let candidate = Candidate::new(relative_path);
    rules.iter().enumerate().find_map(|(index, rule)| {
        rule.files
            .is_match_candidate(&candidate)
            .then_some(Resolved {
                framework: rule.framework,
                source: Source::Rule(index),
            })
    })
}

struct Config<'a> {
    file: &'a str,
    source: &'a str,
}

impl Config<'_> {
    fn parse(&self) -> Result<Vec<Rule>, ConfigError> {
        let value = jsonc::parse(self.file, self.source)?;
        let object = value
            .as_object()
            .ok_or_else(|| self.error(&value, "Expected a framework configuration object"))?;
        let mut rules = None;
        for property in &object.properties {
            let key = property.name.as_str();
            if key != "frameworks" {
                return Err(
                    self.error(&property.name, format!("Unknown configuration key '{key}'"))
                );
            }
            rules = Some(&property.value);
        }
        let rules = rules.ok_or_else(|| self.error(&value, "Missing key 'frameworks'"))?;
        let array = rules
            .as_array()
            .ok_or_else(|| self.error(rules, "Expected an array of framework rules"))?;
        array.elements.iter().map(|rule| self.rule(rule)).collect()
    }

    fn rule(&self, value: &Value<'_>) -> Result<Rule, ConfigError> {
        let object = value
            .as_object()
            .ok_or_else(|| self.error(value, "Expected a framework rule object"))?;
        let mut files = None;
        let mut framework = None;
        for property in &object.properties {
            let field = &property.value;
            match property.name.as_str() {
                "files" => files = Some(self.globs(field)?),
                "framework" => {
                    let name = field
                        .as_string_lit()
                        .ok_or_else(|| self.error(field, "Expected a framework name"))?;
                    let framework_value = Framework::from_name(&name.value).ok_or_else(|| {
                        self.error(field, format!("Unknown framework '{}'", name.value))
                    })?;
                    framework = Some(framework_value);
                }
                key => return Err(self.error(&property.name, format!("Unknown rule key '{key}'"))),
            }
        }
        Ok(Rule {
            files: files.ok_or_else(|| self.error(value, "Missing key 'files'"))?,
            framework: framework.ok_or_else(|| self.error(value, "Missing key 'framework'"))?,
        })
    }

    fn globs(&self, value: &Value<'_>) -> Result<GlobSet, ConfigError> {
        let array = value
            .as_array()
            .ok_or_else(|| self.error(value, "Expected an array of file globs"))?;
        if array.elements.is_empty() {
            return Err(self.error(value, "Expected at least one file glob"));
        }
        let mut builder = GlobSet::builder();
        for element in &array.elements {
            let pattern = element
                .as_string_lit()
                .ok_or_else(|| self.error(element, "Expected a string glob"))?;
            let glob = GlobBuilder::new(&pattern.value)
                .literal_separator(true)
                .build()
                .map_err(|error| self.error(element, error.to_string()))?;
            builder.add(glob);
        }
        builder
            .build()
            .map_err(|error| self.error(value, error.to_string()))
    }

    fn error(&self, at: &impl Ranged, message: impl Into<String>) -> ConfigError {
        ConfigError::at(self.file, self.source, at.range().start, message)
    }
}
