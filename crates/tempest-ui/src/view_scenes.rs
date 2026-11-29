//! Editor view scenes use the ordinary editor and a fixture in the open project.
use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        documents::Document,
        editor_groups::{Axis, Node},
        scenes::ViewScene,
    },
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    Context, EntityInputHandler, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, Window, point,
};
use std::path::Path;
use tempest_text::Buffer;

pub fn fixture(kind: ViewScene) -> &'static str {
    match kind {
        ViewScene::RegionsFolded | ViewScene::RegionsUnfolded => "src/editor-view/regions.ts",
        ViewScene::IndentGuides | ViewScene::SplitRight | ViewScene::SplitDown => {
            "src/editor-view/sticky.ts"
        }
        ViewScene::ColumnBlock | ViewScene::ColumnBlockTelex => "src/editor-view/columns.txt",
        ViewScene::SoftWrap => "src/editor-view/wrap.ts",
        ViewScene::SoftWrapMarkdown => "src/editor-view/notes.md",
        ViewScene::StickyLines => "src/editor-view/sticky.ts",
    }
}

fn region_caret(folded: bool, buffer: &Buffer) -> Option<usize> {
    if folded {
        Some(0)
    } else {
        buffer.to_string().find("turnHalf")
    }
}

fn indent_guide_caret(doc: &Document) -> Option<usize> {
    doc.buffer
        .as_ref()?
        .to_string()
        .find("this.signal += gain;")
}

impl Foundation {
    pub fn arrange_view_scene(
        &mut self,
        kind: ViewScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = root.join(fixture(kind));
        if !self
            .documents
            .active()
            .is_some_and(|doc| doc.matches_file_path(&path))
        {
            self.open_document(path, cx);
            return;
        }
        if self.view_scene_ready(kind) {
            return;
        }
        match kind {
            ViewScene::RegionsFolded => self.arrange_region_scene(true, window, cx),
            ViewScene::RegionsUnfolded => self.arrange_region_scene(false, window, cx),
            ViewScene::IndentGuides => {
                let doc = self.documents.active().unwrap();
                if self.input.bounds.is_some_and(|(id, _)| id == doc.id)
                    && self.active_syntax_ready()
                    && doc.syntax.tree(doc.version).is_some()
                    && let Some(caret) = indent_guide_caret(doc)
                {
                    self.focus_editor(window, cx);
                    self.select_at(caret, false, false, cx);
                    self.document_scene_ready = true;
                    self.hold_scene_caret(cx);
                }
            }
            ViewScene::SplitRight => self.arrange_split_scene(Axis::Horizontal, window, cx),
            ViewScene::SplitDown => self.arrange_split_scene(Axis::Vertical, window, cx),
            ViewScene::ColumnBlock => self.arrange_column_scene(false, window, cx),
            ViewScene::ColumnBlockTelex => self.arrange_column_scene(true, window, cx),
            ViewScene::SoftWrap => self.arrange_soft_wrap_scene(true, window, cx),
            ViewScene::SoftWrapMarkdown => self.arrange_soft_wrap_scene(false, window, cx),
            ViewScene::StickyLines => self.arrange_sticky_lines_scene(window, cx),
        }
    }

    pub fn view_scene_ready(&self, kind: ViewScene) -> bool {
        let Some(doc) = self
            .documents
            .active()
            .filter(|doc| doc.path.ends_with(fixture(kind)))
        else {
            return false;
        };
        match kind {
            ViewScene::RegionsFolded => self.region_scene_ready(doc, true),
            ViewScene::RegionsUnfolded => self.region_scene_ready(doc, false),
            ViewScene::IndentGuides => {
                self.document_scene_ready
                    && self.active_syntax_ready()
                    && doc.syntax.tree(doc.version).is_some()
                    && indent_guide_caret(doc) == Some(doc.selections.selections[0].head)
            }
            ViewScene::SplitRight => self.split_scene_ready(doc, Axis::Horizontal),
            ViewScene::SplitDown => self.split_scene_ready(doc, Axis::Vertical),
            ViewScene::ColumnBlock => self.column_scene_ready(doc, false),
            ViewScene::ColumnBlockTelex => self.column_scene_ready(doc, true),
            ViewScene::SoftWrap => self.soft_wrap_scene_ready(doc, true),
            ViewScene::SoftWrapMarkdown => self.soft_wrap_scene_ready(doc, false),
            ViewScene::StickyLines => self.sticky_lines_scene_ready(doc),
        }
    }

    fn arrange_region_scene(&mut self, folded: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else {
            return;
        };
        let Some((_, bounds)) = self.input.bounds.filter(|(id, _)| *id == doc.id) else {
            return;
        };
        if doc.syntax.tree(doc.version).is_none() || !self.active_syntax_ready() {
            return;
        }
        let Some(caret) = region_caret(folded, buffer) else {
            return;
        };
        let caret_placed = doc.selections.selections[0].head == caret;
        let viewport = doc.viewport.clone();
        let click = folded && viewport.borrow().hovered;
        if !self.document_scene_ready || !caret_placed {
            self.focus_editor(window, cx);
            self.select_at(caret, false, false, cx);
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
        }
        let Some(row) = self.input_range_bounds(0..0, bounds, window, cx) else {
            return;
        };
        let pad = cx.global::<ThemeAdapter>().scales.metric.gutter_pad_right;
        let position = point(
            row.origin.x + length(viewport.borrow().x - pad / 2.),
            row.center().y,
        );
        // The editor's hover handler enables expandable chevrons in the next
        // layout. Dispatch after releasing the Foundation borrow.
        window.defer(cx, move |window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    ..Default::default()
                }),
                cx,
            );
            if click {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            }
        });
    }

    fn region_scene_ready(&self, doc: &Document, folded: bool) -> bool {
        self.document_scene_ready
            && self.active_syntax_ready()
            && doc.syntax.tree(doc.version).is_some()
            && doc.buffer.as_ref().is_some_and(|buffer| {
                region_caret(folded, buffer) == Some(doc.selections.selections[0].head)
            })
            && if folded {
                doc.folds.header(0).is_some()
            } else {
                doc.folds.is_empty() && doc.viewport.borrow().hovered
            }
    }

    fn arrange_split_scene(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        if self.documents.groups.is_split() || !self.active_syntax_ready() {
            return;
        }
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        if doc.syntax.tree(doc.version).is_none()
            || !self.input.bounds.is_some_and(|(id, _)| id == doc.id)
        {
            return;
        }
        let first = buffer.line_to_byte(3) + 2;
        let second = buffer.line_to_byte(buffer.line_count().saturating_sub(8));
        self.select_at(first, false, false, cx);
        self.select_at(first + "floor".len(), true, false, cx);
        self.split_editor_group(axis, window, cx);
        if self.documents.groups.is_split() {
            self.select_at(second, false, false, cx);
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
        }
    }

    fn split_scene_ready(&self, doc: &Document, expected_axis: Axis) -> bool {
        let groups = &self.documents.groups;
        let Node::Split { axis, children, .. } = groups.root() else {
            return false;
        };
        let [Node::Leaf(first), Node::Leaf(second)] = children.as_slice() else {
            return false;
        };
        if !self.document_scene_ready
            || *axis != expected_axis
            || ![first, second]
                .iter()
                .all(|id| groups.group(**id).and_then(|group| group.active) == Some(doc.id))
            || !self.active_syntax_ready()
            || doc.syntax.tree(doc.version).is_none()
        {
            return false;
        }
        let first = doc.view_of(*first);
        let second = doc.view_of(*second);
        let first_head = first.selections.selections[0].head;
        let second_head = second.selections.selections[0].head;
        let first_viewport = first.viewport.borrow();
        let second_viewport = second.viewport.borrow();
        first_head != second_head
            && first_viewport.last_head == Some(first_head)
            && second_viewport.last_head == Some(second_head)
            && first_viewport.y < second_viewport.y
    }
}

const COLUMN_LINES: usize = 5;
const COLUMN_MARK: &str = "tiế";

impl Foundation {
    fn arrange_column_scene(
        &mut self,
        composing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        if !doc
            .buffer
            .as_ref()
            .is_some_and(|buffer| buffer.line_count() >= COLUMN_LINES)
            || !self.input.bounds.is_some_and(|(id, _)| id == doc.id)
        {
            return;
        }
        let id = doc.id;
        self.focus_editor(window, cx);
        self.select_at(8, false, false, cx);
        self.documents.get_mut(id).unwrap().views.extras.column.mode = true;
        for _ in 1..COLUMN_LINES {
            self.editor_command(ActionId::SelectDown, window, cx);
        }
        if composing {
            self.replace_and_mark_text_in_range(None, COLUMN_MARK, None, window, cx);
        } else {
            for _ in 0..3 {
                self.editor_command(ActionId::SelectRight, window, cx);
            }
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    fn column_scene_ready(&self, doc: &Document, composing: bool) -> bool {
        let column = &doc.views.extras.column;
        self.document_scene_ready
            && self.active_syntax_ready()
            && column.mode
            && column.block_for(&doc.selections).is_some_and(|block| {
                block.set.selections.len() == COLUMN_LINES
                    && if composing {
                        !block.has_virtual_carets()
                            && self.composition().is_some_and(|c| c.text == COLUMN_MARK)
                    } else {
                        block.has_virtual_carets()
                            && block.set.selections.iter().any(|range| !range.is_empty())
                            && self.composition().is_none()
                    }
            })
    }
}

impl Foundation {
    fn arrange_soft_wrap_scene(&mut self, fold: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        if !self.input.bounds.is_some_and(|(id, _)| id == doc.id)
            || !self.active_syntax_ready()
            || (fold && doc.syntax.tree(doc.version).is_none())
        {
            return;
        }
        if fold && doc.views.extras.wrap.override_on != Some(true) {
            let id = doc.id;
            self.documents
                .get_mut(id)
                .unwrap()
                .views
                .extras
                .wrap
                .override_on = Some(true);
            cx.notify();
            return;
        }
        if doc.viewport.borrow().wrap.is_none() {
            return;
        }
        if !self.document_scene_ready {
            self.focus_editor(window, cx);
            self.select_at(0, false, false, cx);
            if fold {
                self.editor_command(ActionId::Fold, window, cx);
            }
            self.document_scene_ready = true;
            self.hold_scene_caret(cx);
        }
    }

    fn soft_wrap_scene_ready(&self, doc: &Document, fold: bool) -> bool {
        let Some(buffer) = &doc.buffer else {
            return false;
        };
        self.document_scene_ready
            && self.active_syntax_ready()
            && doc.views.extras.wrap.override_on == fold.then_some(true)
            && (!fold || doc.folds.header(0).is_some())
            && doc.viewport.borrow().wrap.as_ref().is_some_and(|wrap| {
                let key = wrap.key();
                key.version == doc.version
                    && wrap.matches(&key)
                    && (!fold || wrap.first_display(1) == wrap.first_display(0))
                    && wrap.display_rows() > doc.folds.map().display_rows(buffer.line_count())
            })
    }
}

const STICKY_SCENE_TOP: usize = 32;
const STICKY_SCENE_CARET: usize = 37;
const STICKY_SCENE_HEADERS: [usize; 3] = [0, 7, 8];

impl Foundation {
    fn arrange_sticky_lines_scene(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.documents.active() else {
            return;
        };
        let Some(buffer) = &doc.buffer else { return };
        if self.document_scene_ready
            || doc.syntax.tree(doc.version).is_none()
            || !self.active_syntax_ready()
            || !self.input.bounds.is_some_and(|(id, _)| id == doc.id)
        {
            return;
        }
        let viewport = doc.viewport.clone();
        let caret = buffer.line_to_byte(STICKY_SCENE_CARET);
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        self.focus_editor(window, cx);
        self.select_at(caret, false, false, cx);
        {
            let mut viewport = viewport.borrow_mut();
            viewport.scroll_to(0., STICKY_SCENE_TOP as f32 * line);
            viewport.last_head = Some(caret);
            viewport.reveal_caret = false;
        }
        self.document_scene_ready = true;
        self.hold_scene_caret(cx);
    }

    fn sticky_lines_scene_ready(&self, doc: &Document) -> bool {
        let Some(buffer) = &doc.buffer else {
            return false;
        };
        self.document_scene_ready
            && self.active_syntax_ready()
            && doc.syntax.tree(doc.version).is_some()
            && doc
                .viewport
                .borrow()
                .sticky
                .bytes
                .iter()
                .map(|&byte| buffer.byte_to_line(byte))
                .eq(STICKY_SCENE_HEADERS)
    }
}
