//! Native measurements for typing and Structure on the generated Rust fixture.
use crate::{
    foundation::Foundation,
    measurement,
    state::{dock::ToolWindowId, measurement::RustReadings},
};
use gpui::{Context, Window};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const FILE: &str = "perf/large.rs";
const INPUT: &str = "// rust-perf-input";
pub const KEYS: usize = 100;

pub struct Workload {
    line_count: usize,
    typing_start: usize,
}

impl Workload {
    pub fn typed(&self, count: usize) -> bool {
        measurement::record(|m| m.keystroke_samples.len() >= self.typing_start + count)
            .unwrap_or(false)
    }

    fn readings(&self) -> Result<Value, &'static str> {
        measurement::record(|m| {
            let rust = m.rust.as_ref().ok_or("Rust performance measurements")?;
            let outline = rust.outline_build_ms.ok_or("a local Rust outline build")?;
            let adoption = rust.structure_adopt_ms.ok_or("Rust Structure adoption")?;
            let typing = m
                .keystroke_samples
                .get(self.typing_start..self.typing_start + KEYS)
                .ok_or("100 submitted Rust editor keystrokes")?;
            if rust.filter_ms.len() < KEYS {
                return Err("100 adopted Rust Structure filters");
            }
            Ok(json!({
                "complete": true,
                "line_count": self.line_count,
                "typing": { "submitted_ms": typing },
                "structure": {
                    "outline_build_ms": outline,
                    "adopt_ms": adoption,
                    "filter_ms": rust.filter_ms,
                },
            }))
        })
        .ok_or("measurement enabled")?
    }

    pub fn finish(self) -> Result<(), &'static str> {
        eprintln!("tempest-perf-rust-json {}", self.readings()?);
        Ok(())
    }
}

pub(crate) fn measuring(path: &Path) -> bool {
    path.ends_with(FILE) && measurement::record(|m| m.rust.is_some()).unwrap_or(false)
}

pub(crate) fn outline_built(elapsed: Duration) {
    measurement::record(|m| {
        if let Some(rust) = &mut m.rust {
            rust.outline_build_ms
                .get_or_insert(elapsed.as_secs_f64() * 1_000.);
        }
    });
}

pub fn request_structure(query: &str) {
    let started = measurement::now();
    measurement::record(|m| {
        if let Some(rust) = &mut m.rust {
            rust.structure_request = Some((query.to_owned(), started));
        }
    });
}

pub(crate) fn structure_adopted(query: &str, rows: usize) {
    let at = measurement::now();
    measurement::record(|m| {
        if let Some(rust) = &mut m.rust
            && let Some((expected, started)) = &rust.structure_request
            && expected == query
            && rows > 0
        {
            let elapsed = at - started;
            rust.structure_request = None;
            if rust.structure_adopt_ms.is_none() {
                rust.structure_adopt_ms = Some(elapsed);
            } else {
                rust.filter_ms.push(elapsed);
            }
        }
    });
}

pub fn filters_completed(count: usize) -> bool {
    measurement::record(|m| {
        m.rust
            .as_ref()
            .is_some_and(|rust| rust.filter_ms.len() >= count)
    })
    .unwrap_or(false)
}

impl Foundation {
    pub fn open_perf_rust(&mut self, cx: &mut Context<Self>) -> Result<(), &'static str> {
        if self.server_trust() != Some(false) {
            return Err("an untrusted Rust performance fixture");
        }
        let path = self
            .web_document_path(FILE)
            .filter(|path| path.is_file())
            .ok_or("perf/large.rs in a prepared copy of fixtures/rust-sample")?;
        measurement::record(|m| m.rust = Some(RustReadings::default()))
            .ok_or("measurement enabled")?;
        self.prepare_web_scene_driver();
        self.settings.breadcrumbs_enabled = true;
        self.open_document(path, cx);
        Ok(())
    }

    pub fn perf_rust_outline_ready(&self) -> bool {
        self.web_document_ready(FILE)
            && self
                .documents
                .active()
                .zip(self.active_outline().1)
                .is_some_and(|(doc, outline)| {
                    doc.version == outline.version && !outline.data.nodes.is_empty()
                })
            && measurement::record(|m| {
                m.rust
                    .as_ref()
                    .is_some_and(|rust| rust.outline_build_ms.is_some())
            })
            .unwrap_or(false)
    }

    pub fn show_perf_rust_structure(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let buffer = self
            .documents
            .active()
            .and_then(|doc| doc.buffer.as_ref())
            .ok_or("the Rust performance buffer")?;
        let position = (0..8)
            .find_map(|row| {
                let line = buffer.line(row)?.to_string();
                line.find(INPUT)
                    .map(|start| buffer.line_to_byte(row) + start + INPUT.len())
            })
            .ok_or("the Rust typing position")?;
        self.select_at(position, false, false, cx);
        request_structure("");
        self.show_tool_window(ToolWindowId::Structure, window, cx);
        self.focus_editor(window, cx);
        Ok(())
    }

    pub fn perf_rust_structure_ready(&self) -> bool {
        self.dock.showing(ToolWindowId::Structure)
            && self.structure_presentation_ready()
            && self.breadcrumb_path_ready("input")
            && measurement::record(|m| {
                m.rust
                    .as_ref()
                    .is_some_and(|rust| rust.structure_adopt_ms.is_some())
            })
            .unwrap_or(false)
    }

    pub fn begin_perf_rust_typing(&self) -> Option<Workload> {
        let buffer = self.documents.active()?.buffer.as_ref()?;
        let line_count = buffer.line_count()
            - usize::from(
                buffer
                    .line(buffer.line_count() - 1)
                    .is_some_and(|line| line.is_empty()),
            );
        Some(Workload {
            line_count,
            typing_start: measurement::record(|m| m.keystroke_samples.len())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cargo_run_tests::Fixture, measurement::tests::SessionGuard,
        refactor_test_support::Workbench,
    };
    use gpui::TestAppContext;
    use std::fs;

    fn key(work: &mut Workbench, stroke: &str) {
        let start = measurement::now();
        work.keys(stroke);
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        measurement::record(|m| m.submitted(start, measurement::now(), None, None));
    }

    #[gpui::test]
    fn rust_perf_requires_real_typing_and_filter_samples(cx: &mut TestAppContext) {
        let fixture = Fixture::new();
        fs::create_dir(fixture.root.join("perf")).unwrap();
        let mut source =
            String::from("mod typing {\n    fn input() {\n        // rust-perf-input\n    }\n}\n");
        for i in 0..16 {
            source.push_str(&format!("mod sample_{i:04} {{ fn convert() {{}} }}\n"));
        }
        fs::write(fixture.root.join(FILE), &source).unwrap();
        let mut work = fixture.open(&fixture.root, false, false, cx);
        let _session = SessionGuard::new();
        work.update(|view, _, cx| {
            view.answer_folder_trust(false, cx);
            view.open_perf_rust(cx).unwrap();
        });
        crate::web_completion_tests::until_frame(
            &mut work,
            "the Rust outline did not build",
            |work| work.read(|view, _| view.perf_rust_outline_ready()),
        );
        work.update(|view, window, cx| view.show_perf_rust_structure(window, cx).unwrap());
        crate::web_completion_tests::until_frame(
            &mut work,
            "Structure and breadcrumbs did not settle",
            |work| work.read(|view, _| view.perf_rust_structure_ready()),
        );
        let workload = work.read(|view, _| view.begin_perf_rust_typing().unwrap());
        for index in 0..KEYS {
            if index == KEYS - 1 {
                assert_eq!(
                    workload.readings(),
                    Err("100 submitted Rust editor keystrokes")
                );
            }
            key(
                &mut work,
                if index.is_multiple_of(2) {
                    "x"
                } else {
                    "backspace"
                },
            );
            assert!(workload.typed(index + 1), "typing sample {}", index + 1);
        }
        work.settle();
        work.visual
            .executor()
            .advance_clock(Duration::from_millis(350));
        crate::web_completion_tests::until_frame(
            &mut work,
            "Structure did not adopt the latest outline",
            |work| work.read(|view, _| view.perf_rust_structure_ready()),
        );
        let full_rows = work.read(|view, _| view.structure.model.visible().len());
        work.update(|view, window, cx| view.focus_perf_structure_filter(window, cx));
        for index in 0..KEYS {
            if index == KEYS - 1 {
                assert_eq!(
                    workload.readings(),
                    Err("100 adopted Rust Structure filters")
                );
            }
            let (stroke, query) = if index.is_multiple_of(2) {
                ("9", "9")
            } else {
                ("backspace", "")
            };
            request_structure(query);
            key(&mut work, stroke);
            work.until("Structure filter did not adopt", |_| {
                filters_completed(index + 1)
            });
            let rows = work.read(|view, _| view.structure.model.visible().len());
            if query.is_empty() {
                assert_eq!(rows, full_rows);
            } else {
                assert!(rows > 0 && rows < full_rows);
            }
        }
        let record = workload.readings().unwrap();
        assert_eq!(record["complete"], true);
        assert_eq!(record["line_count"], source.lines().count());
        assert_eq!(
            record["typing"]["submitted_ms"].as_array().unwrap().len(),
            KEYS
        );
        let structure = &record["structure"];
        assert!(structure["outline_build_ms"].as_f64().unwrap() > 0.);
        assert!(structure["adopt_ms"].as_f64().unwrap() >= 0.);
        assert_eq!(structure["filter_ms"].as_array().unwrap().len(), KEYS);
        assert_eq!(
            work.text(work.read(|view, _| view.documents.active.unwrap())),
            source
        );
        cx.quit();
    }
}
