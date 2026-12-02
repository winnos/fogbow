use std::collections::HashMap;

use gpui::{
    App, Bounds, PathBuilder, Pixels, Point, TextAlign, TextRun, Window, fill, point, size,
};
use tempest_bookmarks::{Bookmark, Mnemonic, Target};

use crate::{
    foundation::Foundation,
    state::{bookmarks, documents::Document, editor::GutterLanes, editor_groups::GroupId},
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Clone)]
pub(super) struct Mark {
    pub(super) description: String,
    mnemonic: Option<Mnemonic>,
}

impl From<&Bookmark> for Mark {
    fn from(bookmark: &Bookmark) -> Self {
        Self {
            description: bookmark.description.clone(),
            mnemonic: bookmark.mnemonic,
        }
    }
}

pub(super) fn rows<'a>(
    owner: &'a Foundation,
    doc: Option<&'a Document>,
    lanes: &GutterLanes,
) -> HashMap<usize, &'a Bookmark> {
    let mut rows = HashMap::new();
    if !lanes.bookmark.is_empty()
        && let Some(store) = &owner.bookmarks
        && let Some(root) = &owner.canonical_file_operation_root
        && let Some(key) = doc.and_then(Document::key)
        && let Ok(relative) = key.path().strip_prefix(root)
    {
        for bookmark in bookmarks::lines(store, relative) {
            if let Target::Line(row) = bookmark.target {
                rows.entry(row).or_insert(bookmark);
            }
        }
    }
    rows
}

pub(super) fn tooltip_id(pane: GroupId, row: usize) -> String {
    format!("bookmark-{pane:?}-{row}")
}

pub(super) fn paint(
    mark: &Mark,
    lanes: &GutterLanes,
    origin: Point<Pixels>,
    row_height: f32,
    a: &ThemeAdapter,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    let width = length(lanes.bookmark.end - lanes.bookmark.start);
    let area = Bounds::new(
        point(origin.x + length(lanes.bookmark.start), origin.y),
        size(width, length(row_height)),
    );
    let glyph = length(a.scales.metric.bookmark_badge_size)
        .min(width)
        .min(area.size.height);
    let bounds = Bounds::centered_at(area.center(), size(glyph, glyph));
    let colors = &a.theme.color;
    if let Some(mnemonic) = mark.mnemonic {
        window.paint_quad(fill(bounds, color(colors.bookmark_badge_background)));
        let typography = &a.scales.typography.ui_xs;
        let text = window.text_system().shape_line(
            mnemonic.get().to_string().into(),
            length(typography.size).min(glyph),
            &[TextRun {
                len: 1,
                font: a.font(false, typography, false),
                color: color(colors.bookmark_badge_text),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        text.paint(
            point(area.center().x - text.width() / 2., area.top()),
            area.size.height,
            TextAlign::Left,
            None,
            window,
            cx,
        )
        .expect("bookmark badge paint");
    } else {
        let left = bounds.left() + glyph / 6.;
        let right = bounds.right() - glyph / 6.;
        let mut ribbon = PathBuilder::fill();
        ribbon.move_to(point(left, bounds.top()));
        ribbon.line_to(point(right, bounds.top()));
        ribbon.line_to(point(right, bounds.bottom()));
        ribbon.line_to(point(bounds.center().x, bounds.bottom() - glyph / 3.));
        ribbon.line_to(point(left, bounds.bottom()));
        ribbon.close();
        if let Ok(path) = ribbon.build() {
            window.paint_path(path, color(colors.bookmark_icon));
        }
    }
    area
}
