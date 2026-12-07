use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use fogbow_project::{
    ProjectChange,
    legacy::{config_file, is_config_path},
};
use fogbow_scopes::{BuiltIn, CONFIG_PATH, Membership, ScopeFile, ScopeRef, ScopesError};
use gpui::{AppContext, Context, Task};

use crate::{
    foundation::Foundation,
    settings_scopes::ScopePreview,
    state::{
        git::{Repo, changed_files},
        scopes::{Dynamic, Registry, Unavailable, resolve},
    },
};

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) file: Option<Arc<ScopeFile>>,
    pub(crate) generation: u64,
    pub(crate) preview: ScopePreview,
    load: Option<Task<()>>,
}

impl Foundation {
    pub(crate) fn load_scopes(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(project)) = (self.project_root.clone(), self.project.as_ref()) else {
            return;
        };
        let project = project.entity_id();
        let read = cx.background_spawn(async move { ScopeFile::load(&root) });
        self.scope_host.load = Some(cx.spawn(async move |this, cx| {
            let file = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref().map(gpui::Entity::entity_id) == Some(project) {
                    this.install_scopes(file, &[], cx);
                }
            });
        }));
    }

    pub(crate) fn scopes_file_changed(
        &mut self,
        changes: &[ProjectChange],
        cx: &mut Context<Self>,
    ) {
        if changes.iter().any(|change| {
            change.path.as_os_str().is_empty()
                || is_config_path(&change.path, CONFIG_PATH)
                || is_config_path(&change.path.join("scopes.json"), CONFIG_PATH)
        }) {
            self.load_scopes(cx);
        }
    }

    pub(crate) fn scopes_document_saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self
            .canonical_file_operation_root
            .as_ref()
            .is_some_and(|root| {
                path.strip_prefix(root)
                    .is_ok_and(|relative| is_config_path(relative, CONFIG_PATH))
                    || config_file(root, CONFIG_PATH)
                        .canonicalize()
                        .is_ok_and(|canonical| path == canonical)
            })
        {
            self.load_scopes(cx);
        }
    }

    pub(crate) fn install_scopes(
        &mut self,
        file: Result<ScopeFile, ScopesError>,
        renames: &[(String, String)],
        cx: &mut Context<Self>,
    ) {
        self.scope_host.load = None;
        let registry = match file {
            Ok(file) => {
                let registry = Registry::from(&file);
                self.scope_host.file = Some(Arc::new(file));
                registry
            }
            Err(error) => {
                self.scope_host.file = None;
                Registry::from(Err(error))
            }
        };
        let affected = changed_scope_names(&self.scopes, &registry, renames);
        self.scopes = registry;
        self.scopes_changed(renames, &affected, cx);
    }

    pub(crate) fn scopes_changed(
        &mut self,
        renames: &[(String, String)],
        affected: &HashSet<String>,
        cx: &mut Context<Self>,
    ) {
        self.scope_host.generation += 1;
        self.todo_scopes_changed(renames, cx);
        self.find_scopes_changed(renames, affected);
        self.find_usage_scopes_changed(renames, affected, cx);
        self.popup_usage_scopes_changed(renames, affected, cx);
        self.problems_scopes_changed(renames);
        self.refresh_scope_picker(renames);
        cx.notify();
    }

    pub(crate) fn scope_membership(&self, selection: &ScopeRef) -> Result<Membership, Unavailable> {
        let mut dynamic = Dynamic::default();
        let relative = |path: &Path| {
            let root = self.canonical_file_operation_root.as_deref()?;
            let path = path.strip_prefix(root).ok()?;
            (!path.as_os_str().is_empty()).then(|| path.to_owned())
        };
        match selection {
            ScopeRef::BuiltIn(BuiltIn::OpenFiles) => {
                dynamic.open = Arc::new(
                    self.documents
                        .tabs
                        .iter()
                        .filter_map(|tab| relative(tab.key()?.path()))
                        .collect(),
                );
            }
            ScopeRef::BuiltIn(BuiltIn::CurrentFile) => {
                dynamic.current = self
                    .documents
                    .active()
                    .and_then(|tab| relative(tab.key()?.path()));
            }
            ScopeRef::BuiltIn(BuiltIn::ChangedFiles) => {
                dynamic.changed = self.changed_files_membership();
            }
            _ => {}
        }
        resolve(&self.scopes, selection, &dynamic)
    }

    fn changed_files_membership(&self) -> Option<Arc<HashSet<PathBuf>>> {
        let Repo::Ready(repo) = &self.git.state.repo else {
            return None;
        };
        let root = self.canonical_file_operation_root.as_deref()?;
        let generation = self.git.status_generation;
        let mut cached = self.git.scope_paths.borrow_mut();
        if let Some((cached_generation, paths)) = &*cached
            && *cached_generation == generation
        {
            return Some(Arc::clone(paths));
        }
        let paths = Arc::new(changed_files(repo, root));
        *cached = Some((generation, Arc::clone(&paths)));
        Some(paths)
    }
}

pub(crate) fn changed_scope_names(
    before: &Registry,
    after: &Registry,
    renames: &[(String, String)],
) -> HashSet<String> {
    let new_patterns: HashMap<_, _> = after
        .users
        .iter()
        .map(|entry| (&entry.scope.name, &entry.scope.pattern))
        .collect();
    let old_patterns: HashMap<_, _> = before
        .users
        .iter()
        .map(|entry| (&entry.scope.name, &entry.scope.pattern))
        .collect();
    let mut affected: HashSet<_> = old_patterns
        .iter()
        .filter(|(name, pattern)| new_patterns.get(*name) != Some(*pattern))
        .map(|(name, _)| (*name).clone())
        .collect();
    affected.extend(
        new_patterns
            .keys()
            .filter(|&&name| {
                !old_patterns.contains_key(name)
                    && !renames.iter().any(|(_, target)| target == name)
            })
            .map(|&name| name.clone()),
    );
    for (old, new) in renames {
        if old_patterns.get(old) != new_patterns.get(new) {
            affected.insert(new.clone());
        }
    }
    affected
}
