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

pub fn finish_sfc_perf(workload: SfcWorkload, script: Vec<f64>, template: Vec<f64>) {
    let scroll = measurement::record(|record| record.scroll_samples.clone()).unwrap();
    assert!(scroll.len() >= 300 && script.len() >= 100 && template.len() >= 100);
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
        })
    );
}
