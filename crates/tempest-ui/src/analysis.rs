use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        analysis::{self, AnalysisPolicy, Level, Passive},
        analysis_store::{self, Stored, Writer},
        documents::Document,
    },
};
use gpui::{prelude::*, *};
use std::{borrow::Cow, path::Path, sync::Arc, time::Duration};

const SAVE_DEBOUNCE: Duration = Duration::from_millis(200);

#[derive(Default)]
pub(crate) struct Host {
    policy: AnalysisPolicy,
    persistence: Option<Persistence>,
    problems_policy_revision: u64,
}

struct Persistence {
    writer: Arc<Writer>,
    generation: Option<u64>,
    timer: Option<Task<()>>,
}

struct MenuPowerSave(bool);
impl Global for MenuPowerSave {}

#[derive(Clone, Default)]
struct MenuChecks(Vec<ActionId>);
impl Global for MenuChecks {}

pub fn checked_actions(cx: &App) -> Vec<ActionId> {
    let mut checked = cx.try_global::<MenuChecks>().cloned().unwrap_or_default().0;
    if cx
        .try_global::<MenuPowerSave>()
        .is_some_and(|state| state.0)
    {
        checked.push(ActionId::TogglePowerSave);
    }
    checked
}

pub fn observe_menu_checkmarks(cx: &mut App, refresh: fn(&mut App)) {
    cx.observe_global::<MenuPowerSave>(refresh).detach();
    cx.observe_global::<MenuChecks>(refresh).detach();
}

pub(crate) fn set_menu_check(action: ActionId, on: bool, cx: &mut App) {
    let mut checks = cx.try_global::<MenuChecks>().cloned().unwrap_or_default();
    if checks.0.contains(&action) == on {
        return;
    }
    if on {
        checks.0.push(action);
    } else {
        checks.0.retain(|&checked| checked != action);
    }
    cx.set_global(checks);
}

pub(crate) fn set_menu_power_save(on: bool, cx: &mut App) {
    if cx
        .try_global::<MenuPowerSave>()
        .is_none_or(|state| state.0 != on)
    {
        cx.set_global(MenuPowerSave(on));
    }
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element
        .when(
            ActionId::TogglePowerSave.spec().enabled(context, true),
            |element| {
                element.on_action(cx.listener(|this, _: &actions::TogglePowerSave, _, cx| {
                    this.set_power_save(!this.power_save(), cx);
                }))
            },
        )
        .when(
            ActionId::HighlightAllProblems.spec().enabled(context, true),
            |element| {
                element
                    .on_action(
                        cx.listener(|this, _: &actions::HighlightAllProblems, _, cx| {
                            this.set_highlighting_level(Level::All, cx);
                        }),
                    )
                    .on_action(
                        cx.listener(|this, _: &actions::HighlightSyntaxOnly, _, cx| {
                            this.set_highlighting_level(Level::Syntax, cx);
                        }),
                    )
                    .on_action(cx.listener(|this, _: &actions::HighlightNone, _, cx| {
                        this.set_highlighting_level(Level::None, cx);
                    }))
            },
        )
}

fn document_path(doc: &Document) -> &Path {
    doc.key().map_or(&doc.path, |key| key.path())
}

fn policy_key<'a>(root: Option<&Path>, path: &'a Path) -> Cow<'a, str> {
    // Absolute paths keep a session level for files outside the project.
    // The writer only stores relative keys.
    root.and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or(path)
        .to_string_lossy()
}

impl Host {
    fn snapshot(&self) -> Stored {
        Stored {
            power_save: self.policy.power_save(),
            levels: self.policy.levels(),
        }
    }

    pub(crate) fn visible_project_problems(
        &self,
        rows: &crate::state::project_problems::DiagnosticGroups,
        root: Option<&Path>,
    ) -> crate::state::project_problems::DiagnosticGroups {
        rows.iter()
            .filter(|(path, _)| {
                path.as_ref()
                    .is_none_or(|path| self.policy.level(&policy_key(root, path)) == Level::All)
            })
            .map(|(path, rows)| (path.clone(), rows.clone()))
            .collect()
    }
}

impl Foundation {
    pub(crate) fn sync_analysis(&mut self, _cx: &mut Context<Self>) {
        let policy = &self.analysis.policy;
        let root = self.canonical_file_operation_root.as_deref();
        let revision = policy.revision();
        let generation = self
            .lsp_status
            .connection
            .as_ref()
            .map(|connection| connection.generation);
        for doc in &mut self.documents.tabs {
            let path = document_path(doc);
            let published = generation.is_some() && doc.typescript_published == generation;
            if doc.analysis.revision == revision
                && doc.analysis.path.as_deref() == Some(path)
                && doc.analysis.published == published
            {
                continue;
            }
            let effective = policy.effective(&policy_key(root, path));
            let path = path.to_owned();
            doc.analysis.effective = effective;
            doc.analysis.power_save = policy.power_save();
            doc.analysis.revision = revision;
            doc.analysis.path = Some(path);
            doc.analysis.published = published;
            self.code_quality.eslint.gate_document(doc);
            doc.redistribute_diagnostics();
        }
        if self.analysis.problems_policy_revision != revision {
            self.analysis.problems_policy_revision = revision;
            let project = &mut self.code_quality.project;
            if !project.raw_problems.is_empty() {
                project.problems.replace_grouped(
                    self.analysis
                        .visible_project_problems(&project.raw_problems, root),
                );
            }
        }
    }

    pub(crate) fn analysis_allows(&self, passive: Passive, doc: &Document) -> bool {
        document_allows(passive, doc)
    }

    pub(crate) fn analysis_allows_project(&self, passive: Passive) -> bool {
        analysis::allows(passive, Level::All, self.power_save())
    }

    pub fn power_save(&self) -> bool {
        self.analysis.policy.power_save()
    }

    pub fn set_power_save(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.analysis.policy.set_power_save(on) {
            self.mark_analysis_dirty(cx);
            set_menu_power_save(on, cx);
            self.set_file_watchers_paused(on);
            self.set_web_validation_power_save(on);
            self.sync_analysis(cx);
            self.sync_tailwind_unknown_classes(cx);
            self.sync_stylelint(cx);
            if on {
                self.cancel_code_vision_outline_requests();
            } else {
                self.sync_language_server(cx);
                self.refresh_pending_cargo_run(false, cx);
            }
            self.sync_npm_policy();
            self.sync_python_interpreters(false, cx);
            cx.notify();
        }
    }

    pub(crate) fn highlighting_document(&self) -> Option<&Document> {
        self.documents
            .active()
            .filter(|doc| !doc.is_diff() && analysis::covers(document_path(doc)))
    }

    pub fn highlighting_level(&self) -> Option<Level> {
        let path = document_path(self.highlighting_document()?);
        let key = policy_key(self.canonical_file_operation_root.as_deref(), path);
        Some(self.analysis.policy.level(&key))
    }

    pub fn set_highlighting_level(&mut self, level: Level, cx: &mut Context<Self>) {
        let Some(doc) = self.highlighting_document() else {
            return;
        };
        let key = policy_key(
            self.canonical_file_operation_root.as_deref(),
            document_path(doc),
        )
        .into_owned();
        if self.analysis.policy.set_level(&key, level) {
            self.mark_analysis_dirty(cx);
            self.sync_analysis(cx);
            self.sync_tailwind_unknown_classes(cx);
            cx.notify();
        }
    }

    pub(crate) fn load_analysis(&mut self, cx: &mut Context<Self>) {
        self.flush_analysis();
        self.analysis = Host::default();
        for doc in &mut self.documents.tabs {
            doc.analysis = Default::default();
        }
        if let (Some(directory), Some(root)) = (
            self.config_directory.as_deref(),
            self.canonical_file_operation_root.as_deref(),
        ) {
            let (writer, stored) = Writer::load(directory, root);
            let writer = Arc::new(writer);
            self.analysis.persistence = Some(Persistence {
                writer: writer.clone(),
                generation: None,
                timer: None,
            });
            if let Some(stored) = stored {
                self.analysis.policy.set_power_save(stored.power_save);
                for (key, level) in &stored.levels {
                    self.analysis.policy.set_level(key, *level);
                }
                self.prune_analysis(root.to_owned(), writer, stored.levels, cx);
            }
        }
        set_menu_power_save(self.power_save(), cx);
        cx.notify();
    }

    fn prune_analysis(
        &self,
        root: std::path::PathBuf,
        writer: Arc<Writer>,
        loaded: Vec<(String, Level)>,
        cx: &mut Context<Self>,
    ) {
        if loaded.is_empty() {
            return;
        }
        let scan = cx.background_executor().spawn(async move {
            let keys: Vec<_> = loaded.iter().map(|(key, _)| key.clone()).collect();
            let missing: std::collections::HashSet<_> =
                analysis_store::missing(&root, &keys).into_iter().collect();
            loaded
                .into_iter()
                .filter(|(key, _)| missing.contains(key))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |view, cx| {
            let missing = scan.await;
            let _ = view.update(cx, |view, cx| {
                if !view
                    .analysis
                    .persistence
                    .as_ref()
                    .is_some_and(|state| Arc::ptr_eq(&state.writer, &writer))
                {
                    return;
                }
                let policy = &mut view.analysis.policy;
                let revision = policy.revision();
                for (key, loaded_level) in missing {
                    if policy.level(&key) == loaded_level {
                        policy.set_level(&key, Level::All);
                    }
                }
                if policy.revision() != revision {
                    view.mark_analysis_dirty(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn mark_analysis_dirty(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.analysis.persistence else {
            return;
        };
        let generation = self.analysis.policy.revision();
        state.generation = Some(generation);
        let writer = state.writer.clone();
        state.timer = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            let Ok(Some(stored)) = view.update(cx, |view, _| {
                let state = view.analysis.persistence.as_ref()?;
                (state.generation == Some(generation) && Arc::ptr_eq(&state.writer, &writer))
                    .then(|| view.analysis.snapshot())
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move { write(&writer, generation, &stored) })
                .detach();
        }));
    }

    pub(crate) fn flush_analysis(&mut self) {
        let Some(state) = &mut self.analysis.persistence else {
            return;
        };
        state.timer = None;
        if let Some(generation) = state.generation {
            let writer = state.writer.clone();
            write(&writer, generation, &self.analysis.snapshot());
        }
    }

    pub(crate) fn analysis_path_renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let root = self.canonical_file_operation_root.as_deref();
        let policy = &mut self.analysis.policy;
        let revision = policy.revision();
        policy.renamed(&policy_key(root, from), &policy_key(root, to));
        if policy.revision() != revision {
            self.mark_analysis_dirty(cx);
            cx.notify();
        }
    }

    fn set_file_watchers_paused(&self, paused: bool) {
        self.file_watchers.set_paused(paused);
    }
}

fn write(writer: &Writer, generation: u64, stored: &Stored) {
    if let Err(error) = writer.write(generation, stored) {
        eprintln!("Could not save analysis settings: {error}");
    }
}

pub(crate) fn document_allows(passive: Passive, doc: &Document) -> bool {
    analysis::allows(passive, doc.analysis.effective, doc.analysis.power_save)
}
