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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub file: std::path::PathBuf,
    pub line: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    pub indent_style: Option<Source>,
    pub indent_size: Option<Source>,
    pub tab_width: Option<Source>,
}

/// Resolve the same values as [`resolve`], with origins for the indentation properties.
pub fn resolve_with_sources(file: &Path, project_root: &Path) -> (EditorConfig, Sources) {
    let (Ok(file), Ok(root)) = (file.canonicalize(), project_root.canonicalize()) else {
        return (EditorConfig::default(), Sources::default());
    };
    if !file.starts_with(&root) {
        return (EditorConfig::default(), Sources::default());
    }

    let mut configs = Vec::new();
    for directory in file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(&root))
    {
        if let Ok(config) = ConfigFile::open(directory.join(".editorconfig")) {
            let is_root = config.reader.is_root;
            configs.push(config);
            if is_root {
                break;
            }
        }
    }
    let mut properties = Properties::new();
    for mut config in configs.into_iter().rev() {
        let mut candidate = properties.clone();
        if config.apply_to(&mut candidate, &file).is_ok() {
            properties = candidate;
        }
    }
    for (key, value) in &mut properties {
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

    let before_fallback = ["indent_style", "indent_size", "tab_width"]
        .map(|key| properties.get_raw_for_key(key).filter_unset().clone());
    properties.use_fallbacks();
    let value = |key| properties.get_raw_for_key(key).filter_unset().into_str();
    let config = EditorConfig {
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
    };

    let [style, size, width] = &before_fallback;
    let sources = Sources {
        indent_style: config.insert_spaces.and_then(|_| source(style, true)),
        indent_size: match config.indent_size {
            Some(IndentSize::TabWidth) if !size.is_unset() => source(size, true),
            Some(IndentSize::TabWidth) => source(style, false),
            Some(IndentSize::Columns(_)) if positive(size.into_str()).is_some() => {
                source(size, true)
            }
            Some(IndentSize::Columns(_)) => source(width, false),
            None => None,
        },
        tab_width: match config.tab_width {
            Some(_) if !width.is_unset() => source(width, true),
            Some(_) => source(size, false),
            None => None,
        },
    };
    (config, sources)
}

fn source(value: &ec4rs::rawvalue::RawValue, explicit: bool) -> Option<Source> {
    let (file, line) = value.source()?;
    Some(Source {
        file: file.to_owned(),
        line: if explicit {
            u32::try_from(line).ok()
        } else {
            None
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, name: &str, text: &str) -> std::path::PathBuf {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn each_indent_property_names_its_file_and_line() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let config = write(
            &root,
            ".editorconfig",
            "root = true\n[*]\nindent_style = space\nindent_size = 2\ntab_width = 6\n",
        );
        let file = write(&root, "src/main.ts", "");
        let (values, sources) = resolve_with_sources(&file, &root);
        assert_eq!(values.insert_spaces, Some(true));
        assert_eq!(values.indent_size, Some(IndentSize::Columns(2)));
        assert_eq!(values.tab_width, Some(6));
        for (source, line) in [
            (sources.indent_style, 3),
            (sources.indent_size, 4),
            (sources.tab_width, 5),
        ] {
            let source = source.unwrap();
            assert_eq!(source.file, config);
            assert_eq!(source.line, Some(line));
        }
    }

    #[test]
    fn a_nearer_file_wins_and_is_named() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let parent = write(
            &root,
            ".editorconfig",
            "[*]\nindent_style = space\nindent_size = 2\n",
        );
        let nearer = write(
            &root,
            "src/.editorconfig",
            "[*]\nindent_size = 4\n[*.ts]\nindent_size = 6\n",
        );
        let file = write(&root, "src/main.ts", "");
        let (values, sources) = resolve_with_sources(&file, &root);
        assert_eq!(values.indent_size, Some(IndentSize::Columns(6)));
        assert_eq!(
            sources.indent_size,
            Some(Source {
                file: nearer.clone(),
                line: Some(4)
            })
        );
        assert_eq!(values.tab_width, Some(6));
        assert_eq!(
            sources.tab_width,
            Some(Source {
                file: nearer,
                line: None
            })
        );
        assert_eq!(
            sources.indent_style,
            Some(Source {
                file: parent,
                line: Some(2)
            })
        );
    }

    #[test]
    fn the_plain_resolver_is_unchanged_by_source_tracking() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let file = write(&root, "src/main.ts", "");
        let config = write(&root, ".editorconfig", "[*]\nindent_style = tab\n");
        let (values, sources) = resolve_with_sources(&file, &root);
        assert_eq!(values, resolve(&file, &root));
        assert_eq!(values.indent_size, Some(IndentSize::TabWidth));
        assert_eq!(
            sources.indent_size,
            Some(Source {
                file: config.clone(),
                line: None
            })
        );
        assert_eq!(sources.tab_width, None);

        write(&root, ".editorconfig", "[*]\nindent_size = tab\n");
        let (_, sources) = resolve_with_sources(&file, &root);
        assert_eq!(
            sources.indent_size,
            Some(Source {
                file: config.clone(),
                line: Some(2)
            })
        );

        write(
            &root,
            ".editorconfig",
            "[*]\nindent_size = tab\ntab_width = 8\n",
        );
        let (values, sources) = resolve_with_sources(&file, &root);
        assert_eq!(values, resolve(&file, &root));
        assert_eq!(values.indent_size, Some(IndentSize::Columns(8)));
        assert_eq!(
            sources.indent_size,
            Some(Source {
                file: config.clone(),
                line: None
            })
        );
        assert_eq!(
            sources.tab_width,
            Some(Source {
                file: config,
                line: Some(3)
            })
        );

        write(
            &root,
            ".editorconfig",
            "[*]\nindent_style = unset\nindent_size = -1\ntab_width = 17\n",
        );
        let (values, sources) = resolve_with_sources(&file, &root);
        assert_eq!(values, resolve(&file, &root));
        assert_eq!(sources, Sources::default());
    }
}
