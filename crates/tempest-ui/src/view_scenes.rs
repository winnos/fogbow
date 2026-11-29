//! Editor view scenes use the ordinary editor and a fixture in the open project.
use crate::{
    foundation::Foundation,
    state::{
        documents::Document,
        editor_groups::{Axis, Node},
        scenes::ViewScene,
    },
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Window,
    point,
};
use std::path::Path;
use tempest_text::Buffer;

pub fn fixture(kind: ViewScene) -> &'static str {
    match kind {
        ViewScene::RegionsFolded | ViewScene::RegionsUnfolded => "src/editor-view/regions.ts",
        ViewScene::IndentGuides | ViewScene::SplitRight | ViewScene::SplitDown => {
            "src/editor-view/sticky.ts"
        }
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
