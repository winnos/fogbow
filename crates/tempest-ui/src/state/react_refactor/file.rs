use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use tempest_syntax::{
    TreeSnapshot,
    react::{self, ModuleBinding},
    scope::{Binding, free_type_identifiers},
    top_level::static_imports,
};
use tempest_text::Buffer;

use crate::state::move_symbol::{Excludes, validate_new_path};

use super::{Extraction, annotation_names};

#[derive(Debug)]
pub(super) struct Dependencies {
    bindings: HashMap<String, ModuleBinding>,
    used: Vec<String>,
    local_type: Option<String>,
    relative_extension: Option<String>,
    selection_imports: Vec<(std::ops::Range<usize>, String)>,
}

impl Dependencies {
    pub(super) fn read(tree: &TreeSnapshot, before: &Buffer, syntax: &react::Extraction) -> Self {
        let bindings = react::module_bindings(tree, before);
        let explicit_types = free_type_identifiers(tree, before, syntax.selection.range.clone())
            .into_iter()
            .filter(|reference| {
                syntax.selection.key.as_ref().is_none_or(|key| {
                    reference.range.start < key.start || reference.range.end > key.end
                })
            })
            .collect::<Vec<_>>();
        let local_type = explicit_types
            .iter()
            .find(|reference| matches!(reference.binding, Binding::Local | Binding::Parameter))
            .map(|reference| reference.name.clone());
        let used = syntax
            .dependencies
            .iter()
            .filter(|reference| reference.binding != Binding::Global)
            .map(|reference| reference.name.clone())
            .chain(explicit_types.into_iter().filter_map(|reference| {
                matches!(reference.binding, Binding::Module | Binding::Import)
                    .then_some(reference.name)
            }))
            .collect();
        let relative_extension = static_imports(tree, before)
            .iter()
            .filter(|name| relative(name))
            .find_map(|name| {
                match Path::new(name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                {
                    Some(
                        extension @ ("ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs"),
                    ) => Some(extension.to_owned()),
                    None => Some(String::new()),
                    _ => None,
                }
            });
        let selection_imports = tempest_syntax::module_refs::specifiers(tree, before)
            .into_iter()
            .filter(|(range, name)| {
                relative(name)
                    && range.start >= syntax.selection.range.start
                    && range.end <= syntax.selection.range.end
                    && syntax
                        .selection
                        .key
                        .as_ref()
                        .is_none_or(|key| range.start < key.start || range.end > key.end)
            })
            .collect();
        Self {
            bindings,
            used,
            local_type,
            relative_extension,
            selection_imports,
        }
    }

    fn required<'a>(
        &'a self,
        types: &'a HashMap<usize, String>,
    ) -> impl Iterator<Item = (String, Option<&'a ModuleBinding>)> + 'a {
        let mut seen = HashSet::new();
        self.used
            .iter()
            .cloned()
            .chain(
                types
                    .values()
                    .flat_map(|annotation| annotation_names(annotation))
                    .filter(|name| self.bindings.contains_key(name)),
            )
            .filter_map(move |name| {
                seen.insert(name.clone()).then(|| {
                    let binding = self.bindings.get(&name);
                    (name, binding)
                })
            })
    }

    pub(super) fn type_in_scope(&self, name: &str, separate: bool) -> bool {
        match self.bindings.get(name) {
            Some(ModuleBinding::Private) => !separate,
            Some(_) => true,
            None => false,
        }
    }

    pub(super) fn reason(&self, types: &HashMap<usize, String>) -> Option<String> {
        if let Some(name) = &self.local_type {
            return Some(format!("The selection uses the local type {name}."));
        }
        self.required(types)
            .find_map(|(name, binding)| match binding {
                Some(ModuleBinding::Private) => {
                    Some(format!("{name} is a non-exported module binding."))
                }
                None => Some(format!("{name} cannot be imported into a separate file.")),
                _ => None,
            })
    }

    pub(super) fn imports(
        &self,
        source: &Path,
        destination: &Path,
        types: &HashMap<usize, String>,
    ) -> Result<String, String> {
        let source_directory = parent(source)?;
        let destination_directory = parent(destination)?;
        let mut imports = String::new();
        let mut required = self.required(types).collect::<Vec<_>>();
        required.sort_by(|left, right| left.0.cmp(&right.0));
        for (local, binding) in required {
            match binding {
                Some(ModuleBinding::Import(import)) => {
                    let specifier = if relative(&import.specifier) {
                        module_path(
                            destination_directory,
                            &source_directory.join(&import.specifier),
                        )?
                    } else {
                        import.specifier.clone()
                    };
                    imports.push_str(&format!(
                        "{}{}{}\n",
                        import.prefix,
                        quoted(&specifier),
                        import.suffix
                    ));
                }
                Some(ModuleBinding::Export { name, type_only }) => {
                    let specifier = self.import_path(destination, source)?;
                    imports.push_str(&import_binding(name, &local, &specifier, *type_only));
                }
                _ => return Err(format!("{local} cannot be imported into a separate file.")),
            }
        }
        Ok(imports)
    }

    pub(super) fn selection_imports(
        &self,
        source: &Path,
        destination: &Path,
    ) -> Result<Vec<(std::ops::Range<usize>, String)>, String> {
        let source_directory = parent(source)?;
        let destination_directory = parent(destination)?;
        self.selection_imports
            .iter()
            .map(|(range, specifier)| {
                module_path(destination_directory, &source_directory.join(specifier))
                    .map(|specifier| (range.clone(), quoted(&specifier)))
            })
            .collect()
    }

    pub(super) fn import_path(&self, from: &Path, to: &Path) -> Result<String, String> {
        let mut module = to.to_path_buf();
        let extension = self.relative_extension.as_deref().unwrap_or("");
        let ending = match extension {
            "ts" | "tsx" | "mts" | "cts" => {
                to.extension().and_then(|ext| ext.to_str()).unwrap_or("")
            }
            // Both input families use the ordinary JavaScript ending in NodeNext.
            "mjs" | "cjs" => "js",
            other => other,
        };
        module.set_extension(ending);
        module_path(parent(from)?, &module)
    }
}

impl Extraction {
    pub fn default_path(root: &Path, source: &Path, name: &str) -> Result<String, String> {
        let (root, source) = canonical_project_source(root, source)?;
        let relative = source.strip_prefix(&root).unwrap();
        let extension = relative
            .extension()
            .and_then(|extension| extension.to_str())
            .ok_or("Unknown JSX extension.")?;
        Ok(relative
            .with_file_name(format!("{name}.{extension}"))
            .to_string_lossy()
            .into_owned())
    }

    pub fn separate_file_reason(&self, types: &HashMap<usize, String>) -> Option<String> {
        let (types, _) = self.types_at_destination(types, true);
        self.dependencies.reason(&types)
    }

    pub fn separate_path(root: &Path, source: &Path, value: &str) -> Result<PathBuf, String> {
        let (root, source) = canonical_project_source(root, source)?;
        let path = validate_new_path(&root, &source, value, true, &Excludes::read(&root, &source))
            .map_err(|error| error.to_string())?;
        if path
            .strip_prefix(&root)
            .unwrap()
            .components()
            .any(|part| part.as_os_str() == "node_modules")
        {
            return Err("Choose a path in project source.".into());
        }
        Ok(path)
    }
}

fn canonical_project_source(root: &Path, source: &Path) -> Result<(PathBuf, PathBuf), String> {
    let root = root
        .canonicalize()
        .map_err(|_| "The project folder is unavailable.")?;
    let source = source
        .canonicalize()
        .map_err(|_| "The source file is unavailable.")?;
    if !source.starts_with(&root) {
        return Err("Choose a source file in the project.".into());
    }
    Ok((root, source))
}

pub(super) fn import_binding(
    exported: &str,
    local: &str,
    specifier: &str,
    type_only: bool,
) -> String {
    let list = if exported == "default" {
        local.to_owned()
    } else if exported == local {
        format!("{{ {local} }}")
    } else {
        format!("{{ {exported} as {local} }}")
    };
    let qualifier = if type_only { " type" } else { "" };
    format!("import{qualifier} {list} from {};\n", quoted(specifier))
}

fn parent(path: &Path) -> Result<&Path, String> {
    path.parent()
        .ok_or_else(|| "The file has no parent folder.".into())
}

fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("module specifiers are strings")
}

fn relative(specifier: &str) -> bool {
    specifier.starts_with("./") || specifier.starts_with("../")
}

fn lexical(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            part => result.push(part),
        }
    }
    result
}

fn module_path(from: &Path, to: &Path) -> Result<String, String> {
    let from = lexical(from);
    let to = lexical(to);
    let mut output = PathBuf::new();
    let common = from
        .components()
        .zip(to.components())
        .take_while(|(left, right)| left == right)
        .count();
    for _ in from.components().skip(common) {
        output.push("..");
    }
    output.extend(to.components().skip(common));
    let output = output
        .to_str()
        .ok_or("An import path is not valid UTF-8.")?;
    Ok(if output.starts_with("../") || output == ".." {
        output.to_owned()
    } else {
        format!("./{output}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{
        documents::Documents,
        react_refactor::{Kind, Options},
        refactor::{Application, Sources},
    };
    use tempest_project::open_file;
    use tempest_syntax::{SyntaxState, language_for_path};

    #[test]
    fn separate_extraction_keeps_factories_used_implicitly_by_source_jsx() {
        let selected = "<React.Fragment><b /></React.Fragment>";
        let text = format!(
            "import * as React from 'react';\nexport function View() {{ return <div>{selected}</div>; }}"
        );
        for (config, keep_react) in [
            (Some(r#"{"compilerOptions":{"jsx":"react"}}"#), true),
            (None, true),
            (Some("{"), true),
            (Some(r#"{"compilerOptions":{"jsx":"react-jsx"}}"#), false),
            (Some(r#"{"compilerOptions":{"jsx":"react-jsxdev"}}"#), false),
        ] {
            let actual = extract_separately(&text, selected, config);
            assert!(actual.contains("<Part"), "{actual}");
            assert_eq!(
                actual.contains("import * as React from 'react';"),
                keep_react,
                "{config:?}: {actual}"
            );
        }
    }

    #[test]
    fn separate_extraction_keeps_configured_factory_and_fragment_bindings() {
        let selected = "<Group><Fragments.Widget />{h}</Group>";
        let text = format!(
            "import {{ h, Group }} from './ui';\nimport * as Fragments from './fragment';\n\
             export function View() {{ return <>{selected}</>; }}"
        );
        let actual = extract_separately(
            &text,
            selected,
            Some(
                r#"{"compilerOptions":{"jsx":"react","jsxFactory":"h","jsxFragmentFactory":"Fragments.make"}}"#,
            ),
        );
        assert!(actual.contains("import { h"), "{actual}");
        assert!(actual.contains("import * as Fragments"), "{actual}");
        assert!(!actual.contains("Group"), "{actual}");
    }

    fn extract_separately(text: &str, selected: &str, config: Option<&str>) -> String {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let source = root.join("view.tsx");
        std::fs::write(&source, text).unwrap();
        if let Some(config) = config {
            std::fs::write(root.join("tsconfig.json"), config).unwrap();
        }
        let mut documents = Documents::default();
        let id = documents.request_open(source.clone(), None).unwrap().id;
        documents.complete_open(id, Ok(open_file(&source).unwrap()));
        let doc = documents.get(id).unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let tree = SyntaxState::new(language_for_path(&source).unwrap(), buffer)
            .unwrap()
            .snapshot();
        let start = text.find(selected).unwrap();
        let extraction =
            Extraction::prepare(&source, &tree, buffer, start..start + selected.len()).unwrap();
        let plan = extraction
            .plan(
                &source,
                doc.version,
                Options {
                    name: "Part",
                    kind: Kind::Functional,
                    destination: Some("Part.tsx"),
                    types: &HashMap::new(),
                    trusted: true,
                },
                &Sources::capture(&documents, |_| None),
                &root,
            )
            .unwrap();
        let _history = Application::apply(plan, &mut documents, std::time::Duration::ZERO).unwrap();
        documents
            .get(id)
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()
    }

    #[test]
    fn moved_bindings_keep_aliases_and_module_endings() {
        let source = "\
import Default, { other as Label, unused } from './labels.js';
import * as Ui from './ui.js';
import type { Option } from './types.js';
export function formatter(number: number) { return number.toString(); }
const shared = 'message';
export { shared as text };
function View({ option }: { option: Option }) {
    return <Default><Label /><Ui.Button>{formatter(option.id)}{shared}</Ui.Button></Default>;
}";
        let path = Path::new("/project/src/view.tsx");
        let destination = Path::new("/project/src/components/Part.tsx");
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language_for_path(path).unwrap(), &buffer).unwrap();
        let selected =
            "<Default><Label /><Ui.Button>{formatter(option.id)}{shared}</Ui.Button></Default>";
        let start = source.find(selected).unwrap();
        let moved =
            react::extraction(&syntax.snapshot(), &buffer, start..start + selected.len()).unwrap();
        let dependencies = Dependencies::read(&syntax.snapshot(), &buffer, &moved);
        let types = HashMap::from([(0, "Option".into())]);
        assert_eq!(dependencies.reason(&types), None);
        assert_eq!(
            dependencies.import_path(path, destination).unwrap(),
            "./components/Part.js"
        );
        let imports = dependencies.imports(path, destination, &types).unwrap();
        for expected in [
            "import Default from \"../labels.js\";",
            "import { other as Label } from \"../labels.js\";",
            "import * as Ui from \"../ui.js\";",
            "import { formatter } from \"../view.js\";",
            "import { text as shared } from \"../view.js\";",
            "import type { Option } from \"../types.js\";",
        ] {
            assert!(imports.contains(expected), "{imports}");
        }
        assert!(!imports.contains("unused"));
    }
}
