//! The five supported EditorConfig properties, bounded by the project directory.
use ec4rs::{ConfigFile, Properties, PropertiesSource};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentSize {
    Columns(u32),
    TabWidth,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorConfig {
    pub insert_spaces: Option<bool>,
    pub indent_size: Option<IndentSize>,
    pub tab_width: Option<u32>,
    pub trim_trailing_whitespace: Option<bool>,
    pub insert_final_newline: Option<bool>,
}

/// Resolve at open time, regardless of folder trust. Unknown/invalid properties
/// are left unset, so the caller can fall back to user settings and defaults.
pub fn resolve(file: &Path, project_root: &Path) -> EditorConfig {
    let Ok(root) = project_root.canonicalize() else {
        return EditorConfig::default();
    };
    let Ok(file) = file.canonicalize() else {
        return EditorConfig::default();
    };
    if !file.starts_with(&root) {
        return EditorConfig::default();
    }
    let mut configs = Vec::new();
    let mut directory = file.parent();
    while let Some(dir) = directory {
        if let Ok(config) = ConfigFile::open(dir.join(".editorconfig")) {
            let is_root = config.reader.is_root;
            configs.push(config);
            if is_root {
                break;
            }
        }
        if dir == root {
            break;
        }
        directory = dir.parent();
    }
    let mut properties = Properties::new();
    for mut config in configs.into_iter().rev() {
        let mut candidate = properties.clone();
        if config.apply_to(&mut candidate, &file).is_ok() {
            properties = candidate;
        }
    }
    // Invalid values must not become fallbacks for another property.
    for (key, value) in properties.iter_mut() {
        let valid = match key {
            "indent_size" => {
                value.into_str().eq_ignore_ascii_case("tab") || positive(value.into_str()).is_some()
            }
            "tab_width" => positive(value.into_str()).is_some(),
            _ => true,
        };
        if !valid {
            *value = ec4rs::rawvalue::UNSET.clone();
        }
    }
    properties.use_fallbacks();
    let value = |key| properties.get_raw_for_key(key).filter_unset().into_str();
    EditorConfig {
        insert_spaces: match value("indent_style").to_ascii_lowercase().as_str() {
            "space" => Some(true),
            "tab" => Some(false),
            _ => None,
        },
        indent_size: if value("indent_size").eq_ignore_ascii_case("tab") {
            Some(IndentSize::TabWidth)
        } else {
            positive(value("indent_size")).map(IndentSize::Columns)
        },
        tab_width: positive(value("tab_width")),
        trim_trailing_whitespace: value("trim_trailing_whitespace")
            .to_ascii_lowercase()
            .parse()
            .ok(),
        insert_final_newline: value("insert_final_newline")
            .to_ascii_lowercase()
            .parse()
            .ok(),
    }
}

fn positive(value: &str) -> Option<u32> {
    value.parse().ok().filter(|value| (1..=16).contains(value))
}
