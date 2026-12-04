//! Arrange and inspect the live editor and pickers for edit-assist measurements.
use crate::{
    assist_scenes::move_to_file_action,
    clipboard_history,
    foundation::Foundation,
    measurement,
    state::{
        clipboard_history::{FILTER_PREFIX_BYTES, Model},
        file_policy::FileMode,
        intention_bulb::Target,
        measurement::EditAssistReadings as Readings,
        word_expansion::Direction,
    },
};
use gpui::{Context, EntityInputHandler, Pixels, ScrollStrategy, Window};
use std::path::Path;
use tempest_text::{EditCommand, EditKind};

const WORD_PREFIX: &str = "tempestPerfCandidate";
const MISSING_PREFIX: &str = "tempestPerfExhaustedPrefix";
const HISTORY_MATCH: &str = "historyneedle";

fn word_candidate(index: usize) -> String {
    format!("{WORD_PREFIX}{index:03}")
}

fn history_fixture() -> Model {
    let mut model = Model::new(Readings::HISTORY_ENTRIES);
    let lines = "Synthetic history sample\n".repeat(8);
    let prefix_padding = "a".repeat(FILTER_PREFIX_BYTES - 5 - lines.len() - HISTORY_MATCH.len());
    let tail = "b".repeat(Readings::HISTORY_ENTRY_BYTES - FILTER_PREFIX_BYTES);
    for index in 0..Readings::HISTORY_ENTRIES {
        let marker = if index == 0 {
            HISTORY_MATCH
        } else {
            "aaaaaaaaaaaaa"
        };
        let text = format!("{index:04}\n{lines}{prefix_padding}{marker}{tail}");
        model.push(&text, None);
    }
    model
}

impl Foundation {
    pub fn perf_edit_assist_editor_ready(&self, path: &Path) -> bool {
        self.perf_editor_document(path)
            .is_some_and(|document| self.input.bounds.is_some_and(|(id, _)| id == document))
    }

    pub fn prepare_perf_word_expansion(&mut self, cx: &mut Context<Self>) {
        let doc = self.documents.active().expect("word expansion fixture");
        assert!(matches!(doc.mode, FileMode::Large { .. }));
        assert!(
            doc.buffer.as_ref().unwrap().len_bytes()
                > crate::state::word_expansion::SCAN_BUDGET_BYTES
        );
        self.select_at(0, false, false, cx);
        let candidates = (0..Readings::KEY_SAMPLES)
            .map(word_candidate)
            .collect::<Vec<_>>();
        let text = format!(
            "{WORD_PREFIX}\n{}\n{MISSING_PREFIX}\n",
            candidates.join(" ")
        );
        self.edit(EditCommand::Insert(&text), EditKind::Isolated, cx);
        self.select_at(WORD_PREFIX.len(), false, false, cx);
    }

    pub fn perf_word_expanded(&self, index: usize) -> bool {
        self.documents
            .active()
            .and_then(|doc| doc.buffer.as_ref()?.line(0))
            .is_some_and(|line| line.to_string().trim_end() == word_candidate(index))
    }

    pub fn measure_perf_word_exhaustion(&mut self, cx: &mut Context<Self>) -> f64 {
        let doc = self.documents.active().unwrap();
        let buffer = doc.buffer.as_ref().unwrap();
        let caret = buffer.line_to_byte(2) + MISSING_PREFIX.len();
        let before = doc.version;
        self.select_at(caret, false, false, cx);
        self.end_word_expansion();
        let start = measurement::now();
        self.expand_word(Direction::Forward, cx);
        let elapsed = measurement::now() - start;
        assert!(self.word_expansion.is_some());
        assert_eq!(self.documents.active().unwrap().version, before);
        elapsed
    }

    pub fn prepare_perf_history(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (usize, usize) {
        let model = history_fixture();
        let count = model.len();
        assert!(
            model
                .entries()
                .all(|entry| entry.text.len() == Readings::HISTORY_ENTRY_BYTES)
        );
        clipboard_history::seed_perf_history(model, cx);
        self.open_paste_history(window, cx);
        (count, Readings::HISTORY_ENTRY_BYTES)
    }

    pub fn prepare_perf_history_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, HISTORY_MATCH, window, cx);
    }

    fn perf_history_has_results(&self, rows: usize) -> bool {
        self.paste_history()
            .is_some_and(|session| session.shown.len() == rows)
    }

    pub fn perf_history_filter_ready(&self, has_match: bool) -> bool {
        let query = if has_match {
            HISTORY_MATCH
        } else {
            "historyneedlez"
        };
        self.perf_history_has_results(usize::from(has_match))
            && self
                .line_input
                .as_ref()
                .is_some_and(|input| input.buffer.serialize() == query)
    }

    pub fn perf_history_scroll_offset(&self) -> Option<Pixels> {
        if !self.perf_history_has_results(Readings::HISTORY_ENTRIES) {
            return None;
        }
        let scroll = &self.popup.as_ref()?.scroll;
        let state = scroll.0.borrow();
        (state.deferred_scroll_to_item.is_none() && state.base_handle.max_offset().y > Pixels::ZERO)
            .then(|| state.base_handle.offset().y)
    }

    pub fn scroll_perf_paste_history(&self, row: usize, cx: &mut Context<Self>) {
        self.popup
            .as_ref()
            .unwrap()
            .scroll
            .scroll_to_item_strict(row, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn open_perf_move_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_popup(window, cx);
        // The fixture files all declare `export const value` on their first line.
        self.select_at("export const ".len(), false, false, cx);
        let doc = self.documents.active().expect("move chooser source");
        let target = Target {
            epoch: self.lsp_epoch,
            generation: 0,
            document: doc.id,
            version: doc.version,
            key: doc.key().unwrap().clone(),
            selection: doc.selections.selections[0],
        };
        self.open_move_symbol(target, move_to_file_action(), window, cx);
    }

    pub fn perf_move_chooser_files(&self, query: &str) -> Option<usize> {
        self.move_symbol()?;
        self.input.line_bounds?;
        let popup = &self.popup.as_ref()?.state;
        // The synthetic New File menu row is additional to the indexed destinations.
        (popup.query() == query && !popup.filtered.is_empty()).then(|| popup.items.len() - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        input::tests::setup, measurement::tests::SessionGuard, refactor_test_support::Workbench,
    };
    use gpui::{ClipboardItem, TestAppContext};

    #[gpui::test]
    fn the_large_buffer_cycles_and_runs_the_exhausted_scan(cx: &mut TestAppContext) {
        let text = "const fixtureWord = 56;\n".repeat(1_000_000);
        let (_directory, owner, mut visual) = setup(cx, text.as_bytes());
        owner.update(&mut visual, |view, cx| view.prepare_perf_word_expansion(cx));
        for index in 0..2 {
            visual.simulate_keystrokes("alt-/");
            assert!(owner.read_with(&visual, |view, _| view.perf_word_expanded(index)));
        }
        owner.update(&mut visual, |view, cx| {
            view.measure_perf_word_exhaustion(cx)
        });
    }

    #[gpui::test]
    fn full_history_scrolls_and_only_adopted_results_finish_a_filter_key(cx: &mut TestAppContext) {
        let (directory, owner, mut visual) = setup(cx, b"export const value = 0;\n");
        let _measurement = SessionGuard::new();
        measurement::record(|m| m.edit_assist = Some(Default::default()));
        visual.update(|window, cx| {
            let sentinel = ClipboardItem::new_string("clipboard sentinel".into());
            cx.write_to_clipboard(sentinel);
            clipboard_history::install(
                Box::new(clipboard_history::FixedProbe),
                directory.path().into(),
                None,
                cx,
            );
            let fixture = owner.update(cx, |view, cx| view.prepare_perf_history(window, cx));
            assert_eq!(fixture, (2_000, 64 * 1024));
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("clipboard sentinel")
            );
        });
        visual.run_until_parked();
        let offset = |visual: &gpui::VisualTestContext| {
            owner.read_with(visual, |view, _| view.perf_history_scroll_offset().unwrap())
        };
        let before = offset(&visual);
        assert!(visual.debug_bounds("paste-history-row-1800").is_none());
        owner.update(&mut visual, |view, cx| {
            view.scroll_perf_paste_history(1_800, cx)
        });
        visual.run_until_parked();
        assert!(offset(&visual) < before);
        assert!(visual.debug_bounds("paste-history-row-1800").is_some());

        visual.update(|window, cx| {
            owner.update(cx, |view, cx| view.prepare_perf_history_filter(window, cx));
        });
        visual.run_until_parked();
        assert!(owner.read_with(&visual, |view, _| view.perf_history_filter_ready(true)));
        let sample = crate::state::measurement::EditAssistSample::HistoryFilter;
        for (index, (key, has_match)) in [("z", false), ("backspace", true)].into_iter().enumerate()
        {
            visual.update(|window, cx| {
                let requested = measurement::now();
                measurement::record(|m| {
                    m.edit_assist
                        .as_mut()
                        .unwrap()
                        .expect_history_filter(has_match, requested);
                });
                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                assert!(!owner.read(cx).perf_history_filter_ready(has_match));
                window.refresh();
                let draw_start = measurement::now();
                window.draw(cx).clear(cx);
                assert!(owner.read(cx).perf_history_filter_ready(has_match));
                measurement::record(|m| {
                    m.submitted(draw_start, measurement::now(), None, None);
                    assert_eq!(
                        m.edit_assist.as_ref().unwrap().sample_count(sample),
                        index + 1
                    );
                });
            });
        }
        assert!(!directory.path().join("clipboard-history.json").exists());
    }

    #[gpui::test]
    fn chooser_workload_uses_the_index_and_waits_for_matching_results(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("entry-00000.ts"),
            "export const value = 0;\n",
        )
        .unwrap();
        std::fs::write(
            directory.path().join("entry-00001.ts"),
            "export const value = 1;\n",
        )
        .unwrap();
        let mut work = Workbench::new(directory.path(), cx);
        work.update(|view, _, cx| {
            if view.trust_dialog_visible() {
                view.answer_folder_trust(false, cx);
            }
        });
        work.open(&work.root.join("entry-00000.ts"));
        work.update(Foundation::open_perf_move_chooser);
        work.until("indexed chooser results", |work| {
            work.read(|view, _| view.perf_move_chooser_files("") == Some(1))
        });
        work.keys("e");
        work.until("filtered chooser results", |work| {
            work.read(|view, _| view.perf_move_chooser_files("e") == Some(1))
        });
        assert!(work.read(|view, _| view.perf_move_chooser_files("").is_none()));
    }
}
