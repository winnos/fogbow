//! Dependencies copied with an inherited method signature.
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use tempest_lsp::{lifecycle::Encoding, sync::Position};
use tempest_syntax::{
    class_shape::signature_type_references,
    react::{ModuleBinding, module_bindings},
    scope::{Binding, free_identifiers},
    top_level::{local_export, static_imports},
};

use super::{Query, Source, Substitutions};

#[derive(Clone, Default)]
pub(super) struct Imports {
    pub bindings: BTreeMap<String, String>,
    pub unresolved: Vec<Unresolved>,
}

#[derive(Clone)]
pub(crate) struct Unresolved {
    pub path: PathBuf,
    pub position: Position,
    pub name: String,
    copied: (Position, Position),
    module: bool,
}

impl Unresolved {
    pub fn query(&self) -> Query {
        Query::OverrideDefinitions {
            path: self.path.clone(),
            position: self.position,
        }
    }

    pub fn visible(&self, definition: &super::Definition) -> bool {
        let target = &definition.target;
        let point = |position: Position| (position.line, position.character);
        target.key.path() != self.path
            || !self.module
            || (point(self.copied.0) <= point(target.position)
                && point(target.position) < point(self.copied.1))
    }
}

#[derive(Clone)]
pub(super) struct TypeArgument {
    pub text: String,
    pub imports: Result<Imports, String>,
}

pub(super) struct Module {
    external: bool,
    bindings: OnceLock<HashMap<String, ModuleBinding>>,
    imports: OnceLock<Vec<String>>,
}

impl Module {
    pub fn new(external: bool) -> Self {
        Self {
            external,
            bindings: OnceLock::new(),
            imports: OnceLock::new(),
        }
    }
}

impl Source {
    fn bindings(&self) -> &HashMap<String, ModuleBinding> {
        self.module
            .bindings
            .get_or_init(|| module_bindings(&self.tree, &self.buffer))
    }

    fn specifiers(&self) -> &[String] {
        self.module
            .imports
            .get_or_init(|| static_imports(&self.tree, &self.buffer))
    }
}

pub(super) struct Context<'a> {
    pub derived: &'a Source,
    pub type_parameters: Vec<&'a str>,
    pub nonrelative_bases: HashMap<PathBuf, Option<String>>,
}

impl Context<'_> {
    pub fn record_base_import(
        &mut self,
        parent: &Source,
        heritage: &tempest_syntax::class_shape::Heritage,
        base: &Source,
    ) {
        let expression = parent.text(heritage.expression.clone());
        let local = expression.split('.').next().unwrap_or_default().trim();
        if let Some(ModuleBinding::Import(import)) = parent.bindings().get(local)
            && !matches!(
                Path::new(&import.specifier).components().next(),
                Some(std::path::Component::CurDir | std::path::Component::ParentDir)
            )
        {
            let existing = self.nonrelative_bases.entry(base.path.clone()).or_default();
            if parent.path == self.derived.path {
                *existing = Some(import.specifier.clone());
            }
        }
    }

    pub fn type_imports(
        &self,
        source: &Source,
        range: Range<usize>,
        substitutions: &Substitutions,
        local_types: &[&str],
        imports: &mut Imports,
    ) -> Result<(), String> {
        for reference in signature_type_references(&source.tree, range.clone()) {
            let name = source.text(reference.clone());
            if local_types.contains(&name.as_str()) {
                continue;
            }
            if let Some(argument) = substitutions.get(&name) {
                merge(imports, argument.imports.as_ref().map_err(Clone::clone)?)?;
            } else {
                self.require(
                    source,
                    &name,
                    (reference.start, &range),
                    false,
                    false,
                    imports,
                )?;
            }
        }
        Ok(())
    }

    pub fn value_imports(
        &self,
        source: &Source,
        member: &tempest_syntax::class_shape::Member,
        replaced_bindings: bool,
        imports: &mut Imports,
    ) -> Result<(), String> {
        if !member
            .parameters
            .iter()
            .any(|parameter| parameter.initializer.is_some())
            && !member
                .name
                .as_ref()
                .is_some_and(|name| name.text.starts_with('['))
        {
            return Ok(());
        }
        for reference in free_identifiers(&source.tree, &source.buffer, member.signature.clone()) {
            if replaced_bindings
                && member.parameters.iter().any(|parameter| {
                    parameter.name.is_none()
                        && parameter.binding.start <= reference.range.start
                        && reference.range.end <= parameter.binding.end
                })
            {
                continue;
            }
            let local = matches!(reference.binding, Binding::Local | Binding::Parameter);
            self.require(
                source,
                &reference.name,
                (reference.range.start, &member.signature),
                true,
                local,
                imports,
            )?;
        }
        Ok(())
    }

    fn require(
        &self,
        source: &Source,
        name: &str,
        (byte, copied): (usize, &Range<usize>),
        value: bool,
        scoped_local: bool,
        imports: &mut Imports,
    ) -> Result<(), String> {
        if source.path == self.derived.path || (!value && self.type_parameters.contains(&name)) {
            return Ok(());
        }
        if let Some(binding) = self.derived.bindings().get(name) {
            if !value
                || matches!(binding, ModuleBinding::Import(import)
                    if !is_type_import(&import.prefix)
                        && self.imports_base_value(source, name, import))
            {
                return Ok(());
            }
            return Err(format!(
                "Cannot reuse the derived file's binding for {name} in the override"
            ));
        }
        let unavailable = || format!("{name} is not exported by the base module");
        let (export, type_only) = match source.bindings().get(name) {
            Some(ModuleBinding::Export { name, type_only }) => (name.clone(), *type_only),
            Some(ModuleBinding::Import(import)) => {
                let (exported, type_only) =
                    local_export(&source.tree, &source.buffer, name).ok_or_else(unavailable)?;
                (exported, type_only || is_type_import(&import.prefix))
            }
            Some(ModuleBinding::Private) if !source.module.external && !scoped_local => {
                return Ok(());
            }
            Some(ModuleBinding::Private) => return Err(unavailable()),
            None if scoped_local => return Err(unavailable()),
            None => {
                // The definition query distinguishes ambient names and copied local types
                // from unresolved or non-exported bindings.
                let position = |byte| Encoding::Utf16.position(&source.buffer, byte);
                imports.unresolved.push(Unresolved {
                    path: source.path.clone(),
                    position: position(byte),
                    name: name.to_owned(),
                    copied: (position(copied.start), position(copied.end)),
                    module: source.module.external,
                });
                return Ok(());
            }
        };
        if value && type_only {
            return Err(unavailable());
        }
        let specifier = self
            .module_specifier(source)
            .ok_or_else(|| format!("Cannot import {name} from the base module"))?;
        let list = if export == "default" {
            name.to_owned()
        } else if export == name {
            format!("{{ {name} }}")
        } else {
            format!("{{ {export} as {name} }}")
        };
        let qualifier = if type_only { " type" } else { "" };
        let specifier = serde_json::to_string(&specifier).expect("a module specifier is a string");
        insert(
            &mut imports.bindings,
            name,
            &format!("import{qualifier} {list} from {specifier};\n"),
        )
    }

    fn imports_base_value(
        &self,
        source: &Source,
        name: &str,
        derived_import: &tempest_syntax::react::Import,
    ) -> bool {
        let Some(derived_module) =
            tempest_resolve::probe_relative(&self.derived.path, &derived_import.specifier)
        else {
            return false;
        };
        match source.bindings().get(name) {
            Some(ModuleBinding::Export {
                name,
                type_only: false,
            }) => derived_module == source.path && derived_import.exported_name() == Some(name),
            Some(ModuleBinding::Import(base_import)) => {
                tempest_resolve::probe_relative(&source.path, &base_import.specifier).as_ref()
                    == Some(&derived_module)
                    && derived_import.exported_name().is_some()
                    && derived_import.exported_name() == base_import.exported_name()
            }
            _ => false,
        }
    }

    fn module_specifier(&self, source: &Source) -> Option<String> {
        if let Some(specifier) = self.nonrelative_bases.get(&source.path) {
            return specifier.clone();
        }
        module_specifier(self.derived, source)
    }
}

fn is_type_import(prefix: &str) -> bool {
    prefix.starts_with("import type ") || prefix.starts_with("import { type ")
}

fn module_specifier(derived: &Source, source: &Source) -> Option<String> {
    let specifiers = derived.specifiers();
    if let Some(existing) = specifiers.iter().find(|specifier| {
        tempest_resolve::probe_relative(&derived.path, specifier).as_ref() == Some(&source.path)
    }) {
        return Some(existing.clone());
    }
    let package_root = |path: &Path| {
        path.ancestors()
            .skip(1)
            .find(|directory| directory.join("package.json").is_file())
            .map(Path::to_owned)
    };
    if source
        .path
        .components()
        .any(|part| part.as_os_str() == "node_modules")
        || package_root(&derived.path) != package_root(&source.path)
    {
        return None;
    }
    let from = derived.path.parent()?;
    let common = from
        .components()
        .zip(source.path.components())
        .take_while(|(left, right)| left == right)
        .count();
    let mut relative = PathBuf::new();
    for _ in from.components().skip(common) {
        relative.push("..");
    }
    relative.extend(source.path.components().skip(common));
    let file = relative.file_name()?.to_str()?;
    let use_runtime_extension = specifiers.iter().any(|specifier| {
        specifier.starts_with('.')
            && matches!(
                Path::new(specifier)
                    .extension()
                    .and_then(|ext| ext.to_str()),
                Some("js" | "mjs" | "cjs")
            )
    });
    let filename = [
        (".d.mts", ".mjs"),
        (".d.cts", ".cjs"),
        (".d.ts", ".js"),
        (".mts", ".mjs"),
        (".cts", ".cjs"),
        (".tsx", ".js"),
        (".ts", ".js"),
        (".mjs", ".mjs"),
        (".cjs", ".cjs"),
        (".jsx", ".jsx"),
        (".js", ".js"),
    ]
    .into_iter()
    .find_map(|(suffix, runtime)| {
        let stem = file.strip_suffix(suffix)?;
        let suffix = if use_runtime_extension { runtime } else { "" };
        Some(format!("{stem}{suffix}"))
    })
    .unwrap_or_else(|| file.to_owned());
    relative.set_file_name(filename);
    let relative = relative.to_str()?;
    Some(if relative.starts_with("../") {
        relative.to_owned()
    } else {
        format!("./{relative}")
    })
}

pub(super) fn merge(imports: &mut Imports, other: &Imports) -> Result<(), String> {
    for (name, text) in &other.bindings {
        insert(&mut imports.bindings, name, text)?;
    }
    imports.unresolved.extend(other.unresolved.iter().cloned());
    Ok(())
}

fn insert(imports: &mut BTreeMap<String, String>, name: &str, text: &str) -> Result<(), String> {
    if let Some(other) = imports.get(name) {
        if other != text {
            return Err(format!(
                "{name} is imported from two different base modules"
            ));
        }
    } else {
        imports.insert(name.to_owned(), text.to_owned());
    }
    Ok(())
}
