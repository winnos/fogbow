//! Generated Python typing fixture and readiness checks for the perf driver.
use crate::foundation::Foundation;
use gpui::{Context, Window};
use std::fmt::Write;
use tempest_text::{EditCommand, EditKind, edit_selections};

const FILE: &str = "training.py";
const LINES: usize = 10_000;
const CLASS_LINES: usize = 10;
const ELSE_ROW: usize = LINES / 2 + 7;
const PREPARED_LINE: &str = "            else\n";
const ELSE_LINE: &str = "        else:\n";
const BODY_INDENT: &str = "            \n";

impl Foundation {
    pub fn prepare_python_typing_driver(&mut self) {
        self.prepare_python_scene_driver();
        self.settings.breadcrumbs_enabled = true;
        self.settings.auto_indent = true;
        self.settings.tab_size = 4;
        self.settings.insert_spaces = true;
    }

    pub fn open_python_typing(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let path = self
            .web_document_path(FILE)
            .ok_or("missing Python perf root")?;
        std::fs::write(&path, source()).map_err(|error| error.to_string())?;
        self.open_document(path, cx);
        self.focus_editor(window, cx);
        Ok(())
    }

    pub fn python_typing_ready(&self) -> bool {
        self.web_document_ready(FILE) && self.breadcrumbs_visible()
    }

    pub fn reset_python_typing_clause(&mut self, cx: &mut Context<Self>) {
        let buffer = self.documents.active().unwrap().buffer.as_ref().unwrap();
        let start = buffer.line_to_byte(ELSE_ROW);
        let inserted_row = buffer
            .line(ELSE_ROW + 1)
            .is_some_and(|line| line.to_string() == BODY_INDENT);
        let end = buffer.line_to_byte(ELSE_ROW + 1 + usize::from(inserted_row));
        self.select_at(start, false, false, cx);
        self.select_at(end, true, false, cx);

        // Restore the typing position without recording a synthetic keystroke.
        let now = self.input_now();
        let doc = self
            .documents
            .get_mut(self.documents.active.unwrap())
            .unwrap();
        let tx = edit_selections(
            doc.buffer.as_ref().unwrap(),
            &doc.selections,
            EditCommand::Insert(PREPARED_LINE),
        )
        .unwrap();
        doc.apply_tag_edit(&tx, EditKind::Isolated, now).unwrap();
        self.select_at(start + PREPARED_LINE.len() - 1, false, false, cx);
    }

    pub fn python_typing_input_ready(&self, entered: bool) -> bool {
        if !self.python_typing_ready() {
            return false;
        }
        let doc = self.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let (row, expected) = if entered {
            (ELSE_ROW + 1, BODY_INDENT)
        } else {
            (ELSE_ROW, ELSE_LINE)
        };
        buffer
            .line(row)
            .is_some_and(|line| line.to_string() == expected)
            && doc.selections.selections[0].head == buffer.line_to_byte(row) + expected.len() - 1
    }

    pub fn python_typing_outline_ready(&self) -> bool {
        self.breadcrumb_path_ready("train")
    }
}

fn source() -> String {
    let mut source = String::new();
    for index in 0..LINES / CLASS_LINES {
        writeln!(
            source,
            "class Model{index}:\n    \"\"\"Training example {index}.\"\"\"\n\n    @staticmethod\n    def train(active):\n        if active:\n            return 1\n{ELSE_LINE}            return 0\n"
        )
        .unwrap();
    }
    source
}

pub fn finish_python_typing(samples: &[f64]) {
    assert!(samples.len() >= 100);
    assert!(
        samples
            .iter()
            .all(|sample| sample.is_finite() && *sample >= 0.)
    );
    eprintln!(
        "tempest-perf-python-typing-json {}",
        serde_json::json!({
            "complete": true,
            "line_count": LINES,
            "discovery": "scene-seeded",
            "keystrokes": samples,
        })
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_file_is_deterministic_and_10_000_lines() {
        let generated = source();
        assert_eq!(generated.lines().count(), 10_000);
        assert_eq!(generated.lines().nth(ELSE_ROW), Some(ELSE_LINE.trim_end()));
        assert_eq!(generated, source());
        let buffer = tempest_text::Buffer::new(&generated);
        let language = tempest_syntax::language_for_path(FILE).unwrap();
        let syntax = tempest_syntax::SyntaxState::new(language, &buffer).unwrap();
        assert!(!syntax.tree().root_node().has_error());
    }

    #[gpui::test]
    fn the_measured_keys_align_the_clause_and_indent_its_suite(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let mut work = crate::refactor_test_support::Workbench::new(root.path(), cx);
        work.update(|view, window, cx| {
            view.prepare_python_typing_driver();
            view.open_python_typing(window, cx).unwrap();
        });
        work.until("the highlighted perf fixture", |work| {
            work.read(|view, _| view.python_typing_ready())
        });
        for _ in 0..2 {
            work.update(|view, _, cx| view.reset_python_typing_clause(cx));
            work.until("the prepared Python clause", |work| {
                work.read(|view, _| view.python_typing_ready())
            });
            work.visual.simulate_keystrokes(":");
            work.until("the typed colon aligns the clause", |work| {
                work.read(|view, _| view.python_typing_input_ready(false))
            });
            work.visual.simulate_keystrokes("enter");
            work.until("Enter indents the clause body", |work| {
                work.read(|view, _| view.python_typing_input_ready(true))
            });
        }
        work.read(|view, _| {
            assert!(view.web_lsp.seeded_features);
            assert!(view.lsp_session.is_none());
        });
    }
}
