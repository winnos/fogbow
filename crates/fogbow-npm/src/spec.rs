use std::collections::BTreeMap;

use nodejs_semver::{Range, Version};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SpecKind {
    Range,
    Tag,
    Alias { target: String },
    NotRegistry,
}

pub(crate) enum Spec<'a> {
    Registry(Selector<'a>),
    Alias {
        target: &'a str,
        selector: Selector<'a>,
    },
    NotRegistry,
}

pub(crate) enum Selector<'a> {
    Range(Range),
    Tag(&'a str),
}

impl<'a> Spec<'a> {
    pub(crate) fn parse(declared: &'a str) -> Self {
        let declared = declared.trim();
        if let Some(alias) = declared.strip_prefix("npm:") {
            let (target, selector) = alias
                .rsplit_once('@')
                .filter(|(target, _)| !target.is_empty())
                .unwrap_or((alias, "*"));
            return Self::Alias {
                target,
                selector: Selector::parse(selector),
            };
        }
        if [
            "workspace:",
            "file:",
            "link:",
            "portal:",
            "git+",
            "git://",
            "http://",
            "https://",
            "github:",
        ]
        .iter()
        .any(|prefix| declared.starts_with(prefix))
            || github_shorthand(declared)
        {
            return Self::NotRegistry;
        }
        Self::Registry(Selector::parse(declared))
    }

    pub(crate) fn kind(&self) -> SpecKind {
        match self {
            Self::Registry(Selector::Range(_)) => SpecKind::Range,
            Self::Registry(Selector::Tag(_)) => SpecKind::Tag,
            Self::Alias { target, .. } => SpecKind::Alias {
                target: (*target).to_owned(),
            },
            Self::NotRegistry => SpecKind::NotRegistry,
        }
    }

    pub(crate) fn package_name(&self, name: &'a str) -> &'a str {
        match self {
            Self::Alias { target, .. } => target,
            _ => name,
        }
    }

    pub(crate) fn selector(&self) -> Option<&Selector<'a>> {
        match self {
            Self::Registry(selector) | Self::Alias { selector, .. } => Some(selector),
            Self::NotRegistry => None,
        }
    }
}

impl<'a> Selector<'a> {
    fn parse(value: &'a str) -> Self {
        match Range::parse(value) {
            Ok(range) => Self::Range(range),
            Err(_) => Self::Tag(value),
        }
    }

    pub(crate) fn compatible(
        &self,
        versions: &[String],
        dist_tags: &BTreeMap<String, String>,
    ) -> Option<String> {
        match self {
            Self::Range(range) => {
                let versions = versions
                    .iter()
                    .filter_map(|version| Version::parse(version).ok())
                    .collect::<Vec<_>>();
                range.max_satisfying(&versions).map(ToString::to_string)
            }
            Self::Tag(tag) => dist_tags.get(*tag).cloned(),
        }
    }

    pub(crate) fn satisfies(&self, version: &str, compatible: Option<&str>) -> Option<bool> {
        match self {
            Self::Range(range) => {
                Some(Version::parse(version).is_ok_and(|version| range.satisfies(&version)))
            }
            Self::Tag(_) => compatible.map(|tag_version| version == tag_version),
        }
    }
}

pub(crate) fn valid_package_name(name: &str) -> bool {
    name.len() <= 214
        && match name.strip_prefix('@') {
            Some(scoped) => scoped
                .split_once('/')
                .is_some_and(|(scope, name)| valid_name_part(scope) && valid_name_part(name)),
            None => valid_name_part(name),
        }
}

fn valid_name_part(part: &str) -> bool {
    let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let mut bytes = part.bytes();
    bytes.next().is_some_and(alphanumeric)
        && bytes.all(|byte| alphanumeric(byte) || b"._~-".contains(&byte))
}

fn github_shorthand(declared: &str) -> bool {
    let repo = declared.split_once('#').map_or(declared, |(repo, _)| repo);
    repo.split_once('/').is_some_and(|(user, repo)| {
        [user, repo].into_iter().all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    })
}
