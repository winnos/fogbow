use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use fogbow_npm::{
    Hint, HintRequest, NpmHints, Options, Request, Response, Transport, TransportError,
    UreqTransport,
};
use fogbow_project::TrustStore;
use fogbow_text::Buffer;
use gpui::{Context, Task};

use crate::{
    foundation::Foundation,
    state::{
        actions::ActionContext,
        analysis::Passive,
        documents::{Document, DocumentId},
        hover::WordKey,
        npm_hints::{self, Fix},
        requests::Current,
    },
};

type Env = dyn Fn(&str) -> Option<String> + Send + Sync;

#[derive(Clone)]
pub(crate) struct Sources {
    pub cache_dir: PathBuf,
    user_npmrc: Option<PathBuf>,
    env: Arc<Env>,
    transport: Arc<dyn Transport>,
}

impl Sources {
    fn user() -> Option<Self> {
        if std::env::var_os("FOGBOW_SCENE").is_some() {
            return None;
        }
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(Self {
            cache_dir: fogbow_project::migration::caches(&home).join("npm-registry/v1"),
            user_npmrc: Some(home.join(".npmrc")),
            env: Arc::new(|key| std::env::var(key).ok()),
            transport: Arc::new(Registry::default()),
        })
    }

    pub(crate) fn isolated(cache_dir: PathBuf, npm_cache: PathBuf) -> Self {
        Self {
            cache_dir,
            user_npmrc: None,
            env: Arc::new(move |key| {
                (key == "npm_config_cache").then(|| npm_cache.to_string_lossy().into_owned())
            }),
            transport: Arc::new(Offline),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_transport(mut self, transport: Arc<dyn Transport>) -> Self {
        self.transport = transport;
        self
    }
}

struct Offline;

impl Transport for Offline {
    fn get(&self, _: &Request) -> Result<Response, TransportError> {
        panic!("Offline npm hint sources attempted registry access")
    }
}

#[derive(Default)]
struct Registry(OnceLock<Option<UreqTransport>>);

impl Transport for Registry {
    fn get(&self, request: &Request) -> Result<Response, TransportError> {
        self.0
            .get_or_init(|| UreqTransport::new().ok())
            .as_ref()
            .ok_or_else(|| TransportError::Tls("Could not load native root certificates".into()))?
            .get(request)
    }
}

struct EnabledTransport {
    enabled: Arc<AtomicBool>,
    inner: Arc<dyn Transport>,
}

impl Transport for EnabledTransport {
    fn get(&self, request: &Request) -> Result<Response, TransportError> {
        self.check_enabled()?;
        self.inner.get(request)
    }

    fn check_enabled(&self) -> Result<(), TransportError> {
        if !self.enabled.load(Ordering::Acquire) {
            return Err(TransportError::Io("Registry checks are paused".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(crate) struct Lookup(Arc<Mutex<Option<NpmHints>>>);

impl Lookup {
    pub(crate) fn read(
        &self,
        sources: &Sources,
        enabled: Option<Arc<AtomicBool>>,
        request: HintRequest<'_>,
        trust: &TrustStore,
        text: &str,
    ) -> Vec<Hint> {
        let mut service = self.0.lock().expect("npm hint service");
        if service.is_none() {
            let network = enabled
                .as_ref()
                .is_some_and(|gate| gate.load(Ordering::Acquire));
            let transport: Arc<dyn Transport> = if let Some(enabled) = enabled {
                Arc::new(EnabledTransport {
                    enabled,
                    inner: Arc::clone(&sources.transport),
                })
            } else {
                Arc::new(Offline)
            };
            *service = NpmHints::new(
                Options {
                    cache_dir: sources.cache_dir.clone(),
                    network,
                    user_npmrc: sources.user_npmrc.clone(),
                    env: Arc::clone(&sources.env),
                    clock: Arc::new(SystemTime::now),
                },
                transport,
            )
            .ok();
        }
        service
            .as_ref()
            .and_then(|service| service.hints_for_source(text, &request, trust).ok())
            .unwrap_or_default()
    }

    fn received_update(&self) -> bool {
        self.0
            .lock()
            .expect("npm hint service")
            .as_ref()
            .is_some_and(|service| service.updates().try_iter().count() != 0)
    }
}

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) audit_manifest: crate::dependency_audit::ManifestAvailability,
    sources: Option<Sources>,
    offline: Lookup,
    online: Option<Online>,
    documents: HashMap<DocumentId, Pending>,
    paused: bool,
    root: Option<PathBuf>,
    seeded: bool,
}

struct Online {
    lookup: Lookup,
    enabled: Arc<AtomicBool>,
    _updates: Task<()>,
}

impl Drop for Online {
    fn drop(&mut self) {
        self.enabled.store(false, Ordering::Release);
    }
}

struct Pending {
    path: PathBuf,
    version: u64,
    task: Option<Task<()>>,
}

struct Input {
    root: PathBuf,
    path: PathBuf,
    trust: PathBuf,
    buffer: Buffer,
    sources: Sources,
}

impl Input {
    fn read(&self, lookup: Lookup, enabled: Option<Arc<AtomicBool>>) -> Vec<Hint> {
        lookup.read(
            &self.sources,
            enabled,
            HintRequest {
                project_root: &self.root,
                manifest: &self.path,
            },
            &TrustStore::load(self.trust.clone()),
            &self.buffer.to_string(),
        )
    }
}

impl Foundation {
    pub(crate) fn npm_document_path<'a>(&self, doc: &'a Document) -> Option<&'a Path> {
        let path = doc.key()?.path();
        let root = self.canonical_file_operation_root.as_deref()?;
        (path.ends_with("package.json")
            && path.starts_with(root)
            && !doc.is_diff()
            && doc.mode.language_features_enabled()
            && doc.valid_utf8)
            .then_some(path)
    }

    pub(crate) fn npm_sources(&self) -> Option<Sources> {
        self.npm_hints.sources.clone().or_else(Sources::user)
    }

    fn npm_input(&self, id: DocumentId) -> Option<Input> {
        let doc = self.documents.get(id)?;
        let sources = self.npm_sources()?;
        Some(Input {
            root: self.canonical_file_operation_root.clone()?,
            path: self.npm_document_path(doc)?.to_owned(),
            trust: self.folder_trust.as_ref().map_or_else(
                || sources.cache_dir.join("trust"),
                |trust| trust.store().directory().to_owned(),
            ),
            buffer: doc.server_snapshot()?,
            sources,
        })
    }

    pub(crate) fn set_npm_sources(&mut self, sources: Sources) {
        self.npm_hints = Host {
            sources: Some(sources),
            seeded: self.npm_hints.seeded,
            ..Host::default()
        };
    }

    pub(crate) fn pause_npm_autoload_for_driver(&mut self) {
        self.npm_hints.seeded = true;
        self.npm_hints.online = None;
    }

    pub(crate) fn sync_npm_policy(&mut self) -> bool {
        let paused = !self.analysis_allows_project(Passive::NpmHints);
        let online = self.settings.npm_check_registry
            && !paused
            && !self.npm_hints.seeded
            && !self.project_switch_waiting
            && !self.quit_started
            && self
                .documents
                .tabs
                .iter()
                .any(|doc| self.npm_document_path(doc).is_some());
        if paused != self.npm_hints.paused || (!online && self.npm_hints.online.is_some()) {
            self.npm_hints.documents.clear();
        }
        self.npm_hints.paused = paused;
        if !online {
            self.npm_hints.online = None;
        }
        online
    }

    pub(crate) fn sync_npm_hints(&mut self, cx: &mut Context<Self>) {
        self.sync_dependency_audit_availability(cx);
        if self.npm_hints.root != self.canonical_file_operation_root {
            self.npm_hints.root = self.canonical_file_operation_root.clone();
            self.npm_hints.online = None;
            self.npm_hints.documents.clear();
        }
        let online = self.sync_npm_policy();
        if self.npm_hints.paused
            || self.project_switch_waiting
            || self.quit_started
            || (self.npm_hints.seeded && self.npm_hints.sources.is_none())
        {
            return;
        }
        if online && self.npm_hints.online.is_none() {
            let lookup = Lookup::default();
            let read = lookup.clone();
            let updates = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let read = read.clone();
                    if cx
                        .background_executor()
                        .spawn(async move { read.received_update() })
                        .await
                    {
                        if this
                            .update(cx, |this, cx| {
                                this.npm_hints.documents.clear();
                                this.sync_npm_hints(cx);
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            });
            self.npm_hints.documents.clear();
            self.npm_hints.online = Some(Online {
                lookup,
                enabled: Arc::new(AtomicBool::new(true)),
                _updates: updates,
            });
        }
        self.npm_hints
            .documents
            .retain(|id, _| self.documents.get(*id).is_some());
        let jobs: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let path = self.npm_document_path(doc)?;
                (!self
                    .npm_hints
                    .documents
                    .get(&doc.id)
                    .is_some_and(|pending| pending.version == doc.version && pending.path == path))
                .then_some((doc.id, doc.version, path.to_owned()))
            })
            .collect();
        for (id, version, path) in jobs {
            let lookup = self.npm_hints.online.as_ref().map_or_else(
                || (self.npm_hints.offline.clone(), None),
                |online| (online.lookup.clone(), Some(Arc::clone(&online.enabled))),
            );
            let scheduled_path = path.clone();
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(crate::json::QUIET).await;
                let Ok(Some(input)) = this.update(cx, |this, _| this.npm_input(id)) else {
                    return;
                };
                if input.path != scheduled_path {
                    return;
                }
                let hints = cx
                    .background_executor()
                    .spawn(async move { input.read(lookup.0, lookup.1) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.npm_hints.paused
                        || !this.documents.get(id).is_some_and(|doc| {
                            doc.version == version
                                && this.npm_document_path(doc) == Some(scheduled_path.as_path())
                        })
                    {
                        return;
                    }
                    this.install_npm_inlays(id, &hints);
                    if let Some(task) = this
                        .npm_hints
                        .documents
                        .get_mut(&id)
                        .and_then(|pending| pending.task.take())
                    {
                        task.detach();
                    }
                    cx.notify();
                });
            });
            self.npm_hints.documents.insert(
                id,
                Pending {
                    path,
                    version,
                    task: Some(task),
                },
            );
        }
    }

    pub(crate) fn refresh_npm_hints(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if self
            .documents
            .get(id)
            .is_some_and(|doc| self.npm_document_path(doc).is_some())
        {
            self.npm_hints.documents.remove(&id);
            self.sync_npm_hints(cx);
        }
    }

    fn install_npm_inlays(&mut self, id: DocumentId, hints: &[Hint]) {
        if let Some(doc) = self.documents.get_mut(id)
            && let Some(buffer) = &doc.buffer
        {
            doc.npm_inlays.clear();
            doc.npm_inlays
                .replace(0..buffer.len_bytes(), npm_hints::inlays(hints, buffer));
        }
    }

    pub(crate) fn npm_action_context(&self, context: &mut ActionContext) {
        if self
            .documents
            .active()
            .is_some_and(|doc| self.npm_document_path(doc).is_some())
        {
            context.can_web_hover = true;
            context.npm_manifest = true;
        }
    }

    pub(crate) fn request_npm_hover(
        &mut self,
        key: &WordKey,
        current: &Current,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(input) = self.npm_input(key.document) else {
            return false;
        };
        let lookup = self.npm_hints.offline.clone();
        let byte = key.range.start;
        let schema = self.json_schema_query(key.document);
        let work = cx.background_executor().spawn(async move {
            let hints = input.read(lookup, None);
            npm_hints::dependency_at(&hints, byte)
                .map(|hint| npm_hints::hover(hint, SystemTime::now()))
                .or_else(|| schema.and_then(|schema| schema.hover(byte)))
        });
        let ticket = self.hover_documentation.slot.begin(current);
        self.await_hover_answer(key.clone(), ticket, work, cx);
        true
    }

    pub(crate) fn npm_fixes(
        &self,
        id: DocumentId,
        byte: usize,
        cx: &Context<Self>,
    ) -> Option<Task<Vec<Fix>>> {
        let input = self.npm_input(id)?;
        let lookup = self.npm_hints.offline.clone();
        Some(
            cx.background_executor()
                .spawn(async move { npm_hints::fixes(&input.read(lookup, None), byte) }),
        )
    }

    pub(crate) fn configure_scene_npm_sources(&mut self, with_advisories: bool) {
        if self.npm_hints.sources.is_none()
            && let Some(root) = self.canonical_file_operation_root.clone()
        {
            let sources = Sources::isolated(root.join(".fogbow-npm-cache"), root.clone());
            if with_advisories {
                use fogbow_npm::{
                    Lockfile,
                    advisories::{Report, Store},
                };
                let Some(lockfile) = Lockfile::for_audit(&root, &root) else {
                    return;
                };
                let advisories = serde_json::from_str(include_str!(
                    "../../../fixtures/npm-hints-sample/cached-advisories.json"
                ))
                .expect("parsed audit fixture");
                let manifest = root.join("package.json");
                let Ok(report) = Report::from_manifest(&manifest, SystemTime::now(), advisories)
                else {
                    return;
                };
                if Store::new(&sources.cache_dir)
                    .save(&manifest, &lockfile, &report)
                    .is_err()
                {
                    return;
                }
            }
            self.set_npm_sources(sources);
        }
    }

    pub(crate) fn npm_inlays_ready(&self) -> bool {
        self.documents
            .active()
            .is_some_and(|doc| !doc.npm_inlays.snapshot().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver, Sender};

    use fogbow_npm::Freshness;
    use gpui::TestAppContext;

    use crate::npm_hints_tests::Fixture;

    #[gpui::test]
    fn closing_the_last_manifest_stops_the_registry_poller(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let fixture = Fixture::new();
        let mut work = fixture.workbench(cx);
        work.update(|view, _, cx| {
            view.settings.npm_check_registry = true;
            view.sync_npm_hints(cx);
            let id = view.documents.active.unwrap();
            let online = view.npm_hints.online.as_ref().unwrap();
            let enabled = Arc::clone(&online.enabled);
            view.close_document(id, cx);
            view.sync_npm_hints(cx);
            assert!(view.documents.get(id).is_none());
            assert!(view.npm_hints.online.is_none());
            assert!(!enabled.load(Ordering::Acquire));
        });
    }

    struct HeldResponse {
        entered: Sender<()>,
        resume: Mutex<Receiver<()>>,
    }

    impl Transport for HeldResponse {
        fn get(&self, _: &Request) -> Result<Response, TransportError> {
            self.entered.send(()).unwrap();
            self.resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| TransportError::Timeout)?;
            Ok(Response {
                status: 200,
                headers: Vec::new(),
                body: include_bytes!("../../../fixtures/npm-hints-sample/packuments/react.json")
                    .to_vec(),
            })
        }
    }

    #[gpui::test]
    fn dropping_online_while_a_request_is_in_flight_keeps_the_cache_unchanged(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        for power_save in [true, false] {
            let fixture = Fixture::new();
            let mut work = fixture.workbench(cx);
            let (entered, wait_for_entry) = mpsc::channel();
            let (resume, wait_for_resume) = mpsc::channel();
            let sources = fixture
                .sources
                .clone()
                .with_transport(Arc::new(HeldResponse {
                    entered,
                    resume: Mutex::new(wait_for_resume),
                }));
            let (lookup, enabled) = work.update(|view, _, cx| {
                view.set_npm_sources(sources.clone());
                view.settings.npm_check_registry = true;
                view.sync_npm_hints(cx);
                let online = view.npm_hints.online.as_ref().unwrap();
                (online.lookup.clone(), Arc::clone(&online.enabled))
            });
            let read = |lookup: &Lookup, enabled| {
                lookup.read(
                    &sources,
                    enabled,
                    HintRequest {
                        project_root: &fixture.root,
                        manifest: &fixture.root.join("package.json"),
                    },
                    &TrustStore::load(fixture.temp.path().join("trust")),
                    r#"{"dependencies":{"react":"^18.2.0"}}"#,
                )
            };
            read(&lookup, Some(enabled.clone()));
            wait_for_entry.recv_timeout(Duration::from_secs(5)).unwrap();
            work.update(|view, _, cx| {
                if power_save {
                    view.set_power_save(true, cx);
                } else {
                    view.settings.npm_check_registry = false;
                    view.sync_npm_policy();
                }
                assert!(view.npm_hints.online.is_none());
            });
            assert!(!enabled.load(Ordering::Acquire));
            resume.send(()).unwrap();
            work.until("the held request did not finish", |_| {
                lookup.received_update()
            });

            let offline = read(&Lookup::default(), None);
            assert_ne!(
                offline[0].source,
                Some(fogbow_npm::Source::FogbowCache),
                "a request published after online stopped (Power Save: {power_save})"
            );
            assert!(matches!(offline[0].freshness, Freshness::Offline { .. }));
        }
    }
}
