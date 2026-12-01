use crate::{foundation::Foundation, measurement};
use gpui::Context;
use std::path::Path;

const CSS_FILE: &str = "perf/large.css";
const SCROLL_SAMPLES: usize = 300;

impl Foundation {
    pub fn open_perf_web_css(&mut self, cx: &mut Context<Self>) -> Option<()> {
        let path = self.web_document_path(CSS_FILE)?;
        self.open_document(path, cx);
        Some(())
    }

    pub fn perf_web_css_ready(&self) -> bool {
        self.web_document_ready(CSS_FILE)
            && measurement::record(|m| {
                m.files.iter().any(|file| {
                    Path::new(&file.path).ends_with(CSS_FILE) && file.coloured.is_some()
                })
            })
            .unwrap_or(false)
    }
}

pub fn css_scroll_complete() -> bool {
    measurement::record(|m| m.scroll_samples.len() >= SCROLL_SAMPLES).unwrap_or(false)
}
