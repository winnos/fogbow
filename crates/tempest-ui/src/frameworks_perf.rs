//! Inputs and measurements for the opt-in single-file component workload.
use std::{fmt::Write, time::Instant};

use crate::{foundation::Foundation, measurement};
use gpui::{Context, Window};
use tempest_syntax::{
    SyntaxState, language_for_path,
    sfc::{Flavour, split},
};
use tempest_text::Buffer;

const LINES: usize = 20_000;
const FILE: &str = "Large.vue";
const TEMPLATE: &str = "<template>\n  <h1>Sample</h1>\n</template>\n";
const SCRIPT: &str = "<script setup lang=\"ts\">\n// sample\n";
const SUFFIX: &str =
    "</script>\n<style lang=\"scss\">\n$accent: #369;\nh1 { color: $accent; }\n</style>";

pub struct SfcWorkload {
    pub cold_ms: f64,
    pub script_position: usize,
    pub template_position: usize,
    pub structure_ms: f64,
    aliases: AliasReadings,
}

impl Foundation {
    pub fn prepare_frameworks_perf(&mut self) {
        self.prepare_frameworks_scene_driver();
    }

    pub fn open_perf_sfc(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<SfcWorkload, String> {
        let path = self
            .web_document_path(FILE)
            .ok_or("missing frameworks perf root")?;
        let aliases = measure_aliases(path.parent().unwrap()).map_err(|error| error.to_string())?;
        let mut source = format!("{TEMPLATE}{SCRIPT}");
        let fixed_lines =
            TEMPLATE.lines().count() + SCRIPT.lines().count() + SUFFIX.lines().count();
        for index in 0..LINES - fixed_lines {
            writeln!(source, "const value{index}: number = {index};").unwrap();
        }
        source.push_str(SUFFIX);
        std::fs::write(&path, &source).map_err(|error| error.to_string())?;

        let buffer = Buffer::new(&source);
        let language = language_for_path(FILE).unwrap();
        let started = Instant::now();
        let html = SyntaxState::new(language, &buffer).map_err(|error| error.to_string())?;
        let blocks = split(html.tree(), &buffer, Flavour::Vue);
        let cold_ms = started.elapsed().as_secs_f64() * 1_000.;
        assert_eq!(blocks.map().len(), 3);
        let started = Instant::now();
        let outline = crate::sfc_outline::build(std::path::Path::new(FILE), &source);
        let structure_ms = started.elapsed().as_secs_f64() * 1_000.;
        assert_eq!(
            outline.nodes.iter().filter(|node| node.depth == 0).count(),
            3
        );
        self.open_document(path, cx);
        self.focus_editor(window, cx);
        Ok(SfcWorkload {
            cold_ms,
            script_position: TEMPLATE.len() + SCRIPT.len() - 1,
            template_position: TEMPLATE.find("Sample").unwrap(),
            structure_ms,
            aliases,
        })
    }

    pub fn perf_sfc_version(&self) -> Option<u64> {
        self.documents
            .active()
            .filter(|doc| doc.path.ends_with(FILE))
            .filter(|doc| doc.buffer.is_some())
            .map(|doc| doc.version)
    }

    pub fn perf_sfc_ready(&self) -> bool {
        self.perf_sfc_version().is_some() && self.web_document_ready(FILE)
    }
}

pub struct TypingSamples {
    pub ready: Vec<f64>,
    pub submitted: Vec<f64>,
}

pub fn finish_sfc_perf(
    workload: SfcWorkload,
    script: Vec<f64>,
    template: Vec<f64>,
    watchers_save_ms: f64,
    watchers_frames: Vec<f64>,
    npm: NpmWorkload,
    npm_typing: TypingSamples,
) {
    let scroll = measurement::record(|record| record.scroll_samples.clone()).unwrap();
    assert!(scroll.len() >= 300 && script.len() >= 100 && template.len() >= 100);
    assert!(watchers_frames.len() >= 300);
    assert!(npm_typing.submitted.len() >= 100 && npm_typing.ready.len() >= 100);
    eprintln!(
        "tempest-perf-frameworks-json {}",
        serde_json::json!({
            "complete": true,
            "line_count": LINES,
            "cold_ms": workload.cold_ms,
            "scroll": scroll,
            "script_keys": script,
            "template_keys": template,
            "structure_ms": workload.structure_ms,
            "watchers_save_ms": watchers_save_ms,
            "watchers_frames": watchers_frames,
            "alias_table_ms": workload.aliases.table,
            "alias_enumerate_ms": workload.aliases.enumerate,
            "alias_reverse_ms": workload.aliases.reverse,
            "npm_cold_ms": npm.cold_ms,
            "npm_warm_ms": npm.warm_ms,
            "npm_keys": npm_typing.submitted,
            "npm_ready": npm_typing.ready,
        })
    );
}

pub struct NpmWorkload {
    pub position: usize,
    cold_ms: f64,
    warm_ms: f64,
}

impl Foundation {
    pub fn open_perf_npm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<NpmWorkload, String> {
        let root = self
            .canonical_file_operation_root
            .clone()
            .ok_or("missing frameworks perf root")?;
        let cache = root.join("npm-workload");
        let manifest = cache.join("package.json");
        let text = std::fs::read_to_string(&manifest).map_err(|error| error.to_string())?;
        let sources = crate::npm_hints::Sources::isolated(cache.join(".tempest-cache"), cache);
        let lookup = crate::npm_hints::Lookup::default();
        let trust = tempest_project::TrustStore::load(root.join(".perf-npm-trust"));
        let read = |source| {
            lookup.read(
                &sources,
                None,
                tempest_npm::HintRequest {
                    project_root: &root,
                    manifest: &manifest,
                },
                &trust,
                source,
            )
        };
        let started = Instant::now();
        let cold = read(&text);
        let cold_ms = started.elapsed().as_secs_f64() * 1_000.;
        assert_eq!(
            cold.iter()
                .filter(|hint| hint.source == Some(tempest_npm::Source::NpmCache))
                .count(),
            100
        );
        let edited = text.replace("Keystroke sample", "Edited sample");
        let started = Instant::now();
        let warm = read(&edited);
        let warm_ms = started.elapsed().as_secs_f64() * 1_000.;
        assert_eq!(warm.len(), 100);
        let position = text
            .find("Keystroke sample")
            .ok_or("missing npm typing anchor")?
            + 3;
        self.set_npm_sources(sources);
        self.open_document(manifest, cx);
        self.focus_editor(window, cx);
        Ok(NpmWorkload {
            position,
            cold_ms,
            warm_ms,
        })
    }

    pub fn perf_npm_version(&self) -> Option<u64> {
        self.documents
            .active()
            .filter(|doc| doc.path.ends_with("npm-workload/package.json"))
            .filter(|doc| doc.buffer.is_some())
            .map(|doc| doc.version)
    }

    pub fn perf_npm_ready(&self) -> bool {
        self.perf_npm_version().is_some() && self.npm_inlays_ready()
    }
}

struct AliasReadings {
    table: f64,
    enumerate: f64,
    reverse: f64,
}

fn measure_aliases(project: &std::path::Path) -> Result<AliasReadings, Box<dyn std::error::Error>> {
    use std::fs;
    use tempest_project::{DocumentKey, TrustStore};
    use tempest_resolve::{enumerate, load_table};

    let root = project.join("alias-workload");
    let source = root.join("src");
    fs::create_dir_all(&source)?;
    let declaration = source.join("selected.ts");
    fs::write(&declaration, "export const selected = 1;\n")?;
    for index in 0..5_000 {
        let contents = if index < 100 {
            "import { selected } from '@/selected';\n"
        } else {
            "export {};\n"
        };
        fs::write(source.join(format!("source{index:04}.ts")), contents)?;
    }
    fs::write(
        root.join("vite.config.ts"),
        "export default {resolve:{alias:{'@':'./src'}}};",
    )?;
    let mut trust = TrustStore::load(root.join("trust"));
    trust.trust(&root)?;
    let started = Instant::now();
    let table = load_table(&root, &source, &trust)?;
    let build_ms = started.elapsed().as_secs_f64() * 1_000.;
    let started = Instant::now();
    let rows = enumerate(&table, &source, "@/source49");
    let enumerate = started.elapsed().as_secs_f64() * 1_000.;
    assert_eq!(rows.len(), 100);
    let project = crate::aliases::AliasProject {
        root: root.canonicalize()?,
        trust_directory: trust.directory().to_owned(),
        cache: Default::default(),
    };
    let origin = DocumentKey::new(declaration)?;
    let query = crate::state::find_usages::UsageQuery {
        origin,
        symbol: "selected".into(),
        byte: "export const sel".len(),
        scope: crate::state::find_usages::Scope::PROJECT_FILES,
    };
    let started = Instant::now();
    let (targets, capped) = project.usage_targets(
        &query,
        &Default::default(),
        tempest_lsp::lifecycle::Encoding::Utf16,
        &std::sync::atomic::AtomicBool::new(false),
    );
    let reverse = started.elapsed().as_secs_f64() * 1_000.;
    assert_eq!(targets.len(), 100);
    assert!(!capped);
    Ok(AliasReadings {
        table: build_ms,
        enumerate,
        reverse,
    })
}

const WATCHER_FILE: &str = "Watcher.scss";
const WATCHER_RULE: &str = "Perf SCSS";

impl Foundation {
    pub fn prepare_perf_watcher(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let root = self
            .canonical_file_operation_root
            .as_ref()
            .ok_or("missing frameworks perf root")?;
        let support = self
            .folder_trust
            .as_ref()
            .ok_or("missing isolated perf trust store")?
            .store()
            .directory()
            .to_owned();
        let config = root.join(crate::file_watchers::CONFIG_PATH);
        let input = root.join(WATCHER_FILE);
        std::fs::create_dir_all(config.parent().unwrap()).map_err(|error| error.to_string())?;
        std::fs::write(
            config,
            r#"{"watchers":[{
            "name":"Perf SCSS", "files":["Watcher.scss"], "program":"/bin/echo",
            "args":["Watcher.scss"], "debounce_ms":0
        }]}"#,
        )
        .map_err(|error| error.to_string())?;
        std::fs::write(&input, ".title { color: red; }\n").map_err(|error| error.to_string())?;
        self.file_watchers.allow_seeded_perf = true;
        self.begin_folder_trust(support, cx);
        self.open_document(input, cx);
        self.focus_editor(window, cx);
        Ok(())
    }

    pub fn perf_watcher_ready(&self) -> bool {
        self.server_trust() == Some(true)
            && self.web_document_ready(WATCHER_FILE)
            && self
                .file_watchers
                .state
                .rules
                .iter()
                .any(|rule| rule.name == WATCHER_RULE)
    }

    pub fn save_perf_watcher_document(&mut self, cx: &mut Context<Self>) -> Instant {
        let document = self.documents.active.expect("watcher perf document");
        let start = Instant::now();
        self.save_document(document, cx);
        start
    }

    pub fn perf_watcher_started(&self) -> Option<Instant> {
        let run = self.runs.model.current()?;
        (run.console_only && run.label == WATCHER_RULE).then_some(run.started)
    }

    pub fn show_perf_watcher_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tool_window(crate::state::dock::ToolWindowId::Run, window, cx);
    }

    pub fn stream_perf_watcher_console(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let id = self.runs.model.current().expect("watcher perf console").id;
        self.write_watcher_console(id, crate::state::terminal::Stream::Stdout, bytes);
        cx.notify();
    }
}
