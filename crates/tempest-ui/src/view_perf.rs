//! Read and arrange the live editor views for the performance scenario.
use crate::{
    foundation::Foundation,
    state::{actions::ActionId, file_policy::FileMode},
    theme_adapter::ThemeAdapter,
};
use gpui::{App, Context, Window};
use std::path::Path;

#[derive(Clone, Copy)]
pub struct EditorViewProbe {
    pub document: u64,
    pub version: u64,
    pub bytes: usize,
    pub normal: bool,
    pub wrapped_rows: usize,
    pub block_carets: usize,
    pub sibling_scroll: Option<f32>,
}

impl Foundation {
    pub fn perf_editor_document(&self, path: &Path) -> Option<u64> {
        self.documents
            .active()
            .filter(|doc| doc.buffer.is_some() && doc.matches_file_path(path))
            .map(|doc| doc.id)
    }

    pub fn perf_editor_view_probe(&self) -> Option<EditorViewProbe> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let viewport = doc.viewport.borrow();
        let wrapped_rows = viewport
            .wrap
            .as_ref()
            .filter(|wrap| wrap.key().version == doc.version)
            .map_or(0, |wrap| {
                wrap.display_rows()
                    .saturating_sub(doc.folds.map().display_rows(buffer.line_count()))
            });
        let sibling_scroll = self
            .documents
            .groups
            .other(doc.views.live)
            .filter(|&group| {
                self.documents
                    .groups
                    .group(group)
                    .and_then(|group| group.active)
                    == Some(doc.id)
            })
            .and_then(|group| {
                let sibling = doc.view_of(group).viewport.borrow();
                (sibling.height > 0.).then_some(sibling.y)
            });
        Some(EditorViewProbe {
            document: doc.id,
            version: doc.version,
            bytes: buffer.len_bytes(),
            normal: doc.mode == FileMode::Normal,
            wrapped_rows,
            block_carets: doc
                .views
                .extras
                .column
                .block_for(&doc.selections)
                .map_or(0, |block| block.set.selections.len()),
            sibling_scroll,
        })
    }

    pub fn set_perf_editor_wrap(&mut self, on: bool, cx: &mut Context<Self>) {
        let doc = self.documents.active().expect("perf editor document");
        if crate::soft_wrap::enabled(&self.settings, doc, doc.views.live) != on {
            self.toggle_soft_wrap(cx);
        }
    }

    /// Position the caret on the first continuation of a wrapped logical line.
    pub fn prepare_perf_wrapped_typing(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        let doc = self.documents.active()?;
        let buffer = doc.buffer.as_ref()?;
        let (pin, display) = {
            let viewport = doc.viewport.borrow();
            let wrap = viewport.wrap.as_ref()?;
            (1..wrap.display_rows()).find_map(|display| {
                let row = wrap.row_at(buffer, display);
                (!row.first && !row.lens).then_some((row.bytes.start, display))
            })?
        };
        self.select_at(pin, false, false, cx);
        Some(display)
    }

    pub fn perf_editor_line_height(&self, cx: &App) -> f32 {
        cx.global::<ThemeAdapter>().scales.typography.code_md.line
    }

    pub fn prepare_perf_editor_column(
        &mut self,
        lines: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_at(0, false, false, cx);
        let id = self.documents.active.expect("perf editor document");
        self.documents.get_mut(id).unwrap().views.extras.column.mode = true;
        for _ in 1..lines {
            self.editor_command(ActionId::SelectDown, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        input::tests::setup,
        measurement::{now, record, tests::SessionGuard},
        theme_adapter::length,
    };
    use gpui::{Keystroke, TestAppContext, VisualTestContext, size};

    #[gpui::test]
    fn workload_observes_a_rewrap_and_types_into_all_500_block_carets(cx: &mut TestAppContext) {
        let text = format!(
            "{}{}\n",
            "let value = 1;\n".repeat(500),
            "token ".repeat(300)
        );
        let (_temp, owner, mut visual) = setup(cx, text.as_bytes());
        let _session = SessionGuard::new();
        record(|m| m.editor_view = Some(Default::default()));
        let draw = |visual: &mut VisualTestContext| {
            let started = now();
            visual.update(|window, app| {
                window.refresh();
                window.draw(app).clear(app);
            });
            record(|m| {
                m.submitted(started, now(), None, None);
                m.editor_view
                    .as_ref()
                    .unwrap()
                    .frame_after(started, |_| true)
                    .unwrap()
                    .paint
            })
            .unwrap()
        };
        owner.update(&mut visual, |view, cx| view.set_perf_editor_wrap(true, cx));
        let before = draw(&mut visual);
        assert!(owner.read_with(&visual, |view, _| {
            let probe = view.perf_editor_view_probe().unwrap();
            probe.normal && probe.wrapped_rows > 0
        }));
        assert!(
            owner
                .update(&mut visual, |view, cx| view.prepare_perf_wrapped_typing(cx))
                .is_some()
        );
        let expected = owner.update(&mut visual, |view, cx| {
            let pane = view.documents.groups.focused();
            let doc = view
                .documents
                .get_mut(view.documents.active.unwrap())
                .unwrap();
            let v = doc.viewport.borrow();
            let continuation = v.wrap.as_ref().unwrap().first_display(500) + 1;
            drop(v);
            doc.set_view_lens_lines(pane, vec![1]);
            cx.notify();
            continuation + 1
        });
        draw(&mut visual);
        assert_eq!(
            owner.update(&mut visual, |view, cx| view.prepare_perf_wrapped_typing(cx)),
            Some(expected),
        );
        visual.simulate_resize(size(length(460.), length(480.)));
        let after = draw(&mut visual);
        assert_eq!(after.document, before.document);
        assert!(after.wrap_width.unwrap() < before.wrap_width.unwrap());

        visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.set_perf_editor_wrap(false, cx);
                view.prepare_perf_editor_column(500, window, cx);
            });
        });
        assert!(draw(&mut visual).wrap_width.is_none());
        let probe = |visual: &VisualTestContext| {
            owner.read_with(visual, |view, _| view.perf_editor_view_probe().unwrap())
        };
        let before = probe(&visual);
        assert_eq!(before.block_carets, 500);
        visual.update(|window, app| window.dispatch_keystroke(Keystroke::parse("x").unwrap(), app));
        let after = probe(&visual);
        assert_eq!(after.bytes, before.bytes + 500);
        assert_eq!(after.block_carets, 500);
        assert_eq!(draw(&mut visual).version, after.version);
    }
}
