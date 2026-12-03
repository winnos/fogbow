use crate::{
    foundation::Foundation,
    tree::{PackageManifestChanged, ProjectTree},
};
use gpui::{Context, Entity, EventEmitter};
use std::path::Path;

const MANIFEST_LIMIT: u64 = 1024 * 1024;

pub(crate) struct ManifestListed;
impl EventEmitter<ManifestListed> for ProjectTree {}

fn declares_kit(root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let Ok(manifest) = root.join("package.json").canonicalize() else {
        return false;
    };
    if !manifest.starts_with(&root) {
        return false;
    }
    tempest_project::read_bounded(&manifest, MANIFEST_LIMIT)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|manifest| {
            ["dependencies", "devDependencies", "peerDependencies"]
                .into_iter()
                .any(|section| manifest[section]["@sveltejs/kit"].is_string())
        })
}

impl Foundation {
    pub(crate) fn attach_sveltekit_routes(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(project, |this, project, _: &ManifestListed, cx| {
            if this.project.as_ref() == Some(&project) {
                this.sync_sveltekit_routes(cx);
            }
        })
        .detach();
        cx.subscribe(project, |this, project, _: &PackageManifestChanged, cx| {
            if this.project.as_ref() == Some(&project) {
                project.update(cx, |tree, _| {
                    tree.sveltekit_manifest_dirty = true;
                    tree.sveltekit_manifest_task = None;
                });
                this.sync_sveltekit_routes(cx);
            }
        })
        .detach();
    }

    pub(crate) fn sync_sveltekit_routes(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.as_ref() else {
            return;
        };
        let tree = project.read(cx);
        if self.power_save() {
            if tree.sveltekit_manifest_task.is_some() {
                project.update(cx, |tree, _| {
                    tree.sveltekit_manifest_task = None;
                    tree.sveltekit_manifest_dirty = true;
                });
            }
            return;
        }
        if !tree.sveltekit_manifest_dirty {
            return;
        }
        let Some(root) = self.project_root.clone() else {
            return;
        };
        project.update(cx, |tree, cx| {
            tree.sveltekit_manifest_dirty = false;
            let job = cx
                .background_executor()
                .spawn(async move { declares_kit(&root) });
            tree.sveltekit_manifest_task = Some(cx.spawn(async move |tree, cx| {
                let declared = job.await;
                let _ = tree.update(cx, |tree, cx| {
                    tree.sveltekit_manifest_task = None;
                    tree.set_sveltekit_routes(declared, cx);
                });
            }));
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::framework_lsp::framework_lsp_tests::{Workbench, wait};
    use gpui::TestAppContext;
    use std::fs;
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    const ROUTE: &str = "src/routes/(marketing)/about/+page.svelte";

    fn fixture(kit: bool, cx: &mut TestAppContext) -> Workbench {
        let work = Workbench::new(cx, false, &[]);
        let file = work.fixture.root.join(ROUTE);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "<h1>About</h1>").unwrap();
        let tree = work
            .owner
            .read_with(cx, |view, _| view.project.clone().unwrap());
        tree.update(cx, |tree, cx| {
            tree.handle_watch_event(Ok(ProjectEvent::Rescan), cx)
        });
        manifest(&work, kit, cx);
        work
    }

    fn manifest(work: &Workbench, kit: bool, cx: &mut TestAppContext) {
        let manifest = if kit {
            r#"{"devDependencies":{"@sveltejs/kit":"2"}}"#
        } else {
            "{}"
        };
        fs::write(work.fixture.root.join("package.json"), manifest).unwrap();
        let project = work
            .owner
            .read_with(cx, |view, _| view.project.clone().unwrap());
        project.update(cx, |tree, cx| {
            tree.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: "package.json".into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            )
        });
    }

    fn expect(work: &Workbench, label: Option<&str>, cx: &mut TestAppContext) {
        let project = work
            .owner
            .read_with(cx, |view, _| view.project.clone().unwrap());
        let path = work.fixture.root.canonicalize().unwrap().join(ROUTE);
        wait(cx, |cx| {
            project.update(cx, |tree, cx| {
                for folder in [
                    "src",
                    "src/routes",
                    "src/routes/(marketing)",
                    "src/routes/(marketing)/about",
                ] {
                    if !tree.expand_path(folder, cx) {
                        return false;
                    }
                }
                tree.sveltekit_manifest_task.is_none()
                    && tree
                        .state
                        .key_for_path(&path)
                        .and_then(|key| tree.state.index_for_key(&key))
                        .and_then(|index| tree.state.row(index))
                        .is_some_and(|row| row.route.as_deref() == label)
            })
        });
    }

    #[gpui::test]
    fn labels_appear_only_when_kit_is_declared(cx: &mut TestAppContext) {
        let plain = fixture(false, cx);
        expect(&plain, None, cx);
        let kit = fixture(true, cx);
        expect(&kit, Some("/about"), cx);
        cx.quit();
    }

    #[gpui::test]
    fn labels_follow_a_manifest_change(cx: &mut TestAppContext) {
        let work = fixture(false, cx);
        expect(&work, None, cx);
        manifest(&work, true, cx);
        expect(&work, Some("/about"), cx);
        manifest(&work, false, cx);
        expect(&work, None, cx);
        cx.quit();
    }
}
