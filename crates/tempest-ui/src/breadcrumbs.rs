use std::ops::RangeInclusive;

use gpui::{prelude::*, *};

use crate::{
    foundation::Foundation,
    state::{
        documents::DocumentId,
        label::single_line,
        outline::OutlineData,
        symbols::{Ink, glyph},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

pub(crate) use crate::state::settings::BreadcrumbsPlacement as Placement;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Snapshot {
    document: DocumentId,
    version: u64,
    generation: u64,
}

struct Path {
    snapshot: Snapshot,
    caret: (u64, usize),
    byte: usize,
    inner: Option<u32>,
    valid: RangeInclusive<usize>,
    nodes: Vec<u32>,
}

#[derive(Default)]
pub(crate) struct Breadcrumbs {
    path: Option<Path>,
    #[cfg(test)]
    builds: usize,
}

impl Foundation {
    pub(crate) fn breadcrumbs_visible(&self) -> bool {
        self.settings.breadcrumbs_enabled
            && !self.dock.maximized()
            && self.documents.active().is_some_and(|doc| {
                doc.view.is_none()
                    && doc.buffer.is_some()
                    && doc.key().is_some()
                    && doc.valid_utf8
                    && doc.mode.language_features_enabled()
                    && crate::lsp::server_language(doc).is_some()
            })
    }

    pub(crate) fn sync_breadcrumbs(&mut self) {
        let Some((doc, outline)) = self
            .documents
            .active()
            .filter(|_| self.breadcrumbs_visible())
            .and_then(|doc| self.active_outline().1.map(|outline| (doc, outline)))
        else {
            self.breadcrumbs.path = None;
            return;
        };
        let snapshot = Snapshot {
            document: doc.id,
            version: outline.version,
            generation: outline.generation,
        };
        let head = doc.selections.selections[0].head;
        let caret = (doc.version, head);
        let previous = self
            .breadcrumbs
            .path
            .as_ref()
            .filter(|path| path.snapshot == snapshot);
        if previous.is_some_and(|path| path.caret == caret) {
            return;
        }
        let byte = outline.snapshot_byte(head);
        let data = &outline.data;
        let inner = match previous {
            Some(path) if path.byte == byte => path.inner,
            _ => data.innermost_at(byte),
        };
        if let Some(path) = previous
            && path.inner == inner
            && path.valid.contains(&byte)
        {
            let path = self.breadcrumbs.path.as_mut().unwrap();
            path.caret = caret;
            path.byte = byte;
            return;
        }

        self.breadcrumbs.path = Some(Path {
            snapshot,
            caret,
            byte,
            inner,
            valid: ancestor_interval(data, inner, byte),
            nodes: data.path_at(byte),
        });
        #[cfg(test)]
        {
            self.breadcrumbs.builds += 1;
        }
    }

    #[cfg(test)]
    pub(crate) fn breadcrumb_path_builds(&self) -> usize {
        self.breadcrumbs.builds
    }

    pub(crate) fn breadcrumb_path_ready(&self, method: &str) -> bool {
        let Some(doc) = self.documents.active() else {
            return false;
        };
        self.active_outline().1.is_some_and(|outline| {
            self.breadcrumbs.path.as_ref().is_some_and(|path| {
                outline.version == doc.version
                    && path.snapshot
                        == (Snapshot {
                            document: doc.id,
                            version: outline.version,
                            generation: outline.generation,
                        })
                    && path.caret == (doc.version, doc.selections.selections[0].head)
                    && path.nodes.len() > 1
                    && path
                        .nodes
                        .last()
                        .is_some_and(|&node| outline.data.nodes[node as usize].name == method)
            })
        })
    }

    fn navigate_crumb(
        &mut self,
        snapshot: Snapshot,
        node: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.breadcrumbs_visible() || self.documents.active != Some(snapshot.document) {
            return;
        }
        self.sync_navigation_history();
        let Some(outline) = self.active_outline().1.filter(|outline| {
            outline.version == snapshot.version && outline.generation == snapshot.generation
        }) else {
            return;
        };
        let Some(symbol) = outline.data.nodes.get(node as usize) else {
            return;
        };
        let byte = outline
            .shifts
            .iter()
            .fold(symbol.selection.start, |byte, (old, new)| {
                if byte < old.start {
                    byte
                } else if byte >= old.end {
                    new.end + (byte - old.end)
                } else {
                    new.start
                }
            });
        self.navigate_outline_byte(byte, true, window, cx);
    }

    pub(crate) fn breadcrumbs(
        &self,
        placement: Placement,
        a: &ThemeAdapter,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if self.settings.breadcrumbs_placement != placement || !self.breadcrumbs_visible() {
            return None;
        }
        let selector = match placement {
            Placement::Top => "breadcrumbs-top",
            Placement::Bottom => "breadcrumbs-bottom",
        };
        let s = &a.scales;
        let c = &a.theme.color;
        let owner = cx.entity();
        Some(
            div()
                .debug_selector(move || selector.into())
                .w_full()
                .h(length(s.metric.breadcrumbs_height))
                .flex_shrink_0()
                .overflow_hidden()
                .bg(color(c.surface_chrome))
                .border_color(color(c.border_subtle))
                .map(|el| match placement {
                    Placement::Top => el.border_b(length(s.border.hairline)),
                    Placement::Bottom => el.border_t(length(s.border.hairline)),
                })
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            let mut row = breadcrumb_row(&owner, bounds.size.width, window, cx)?;
                            row.prepaint_as_root(
                                bounds.origin,
                                bounds.size.map(AvailableSpace::Definite),
                                window,
                                cx,
                            );
                            Some(row)
                        },
                        |_, row, window, cx| {
                            if let Some(mut row) = row {
                                row.paint(window, cx);
                            }
                        },
                    )
                    .size_full(),
                ),
        )
    }
}

// Within one winning symbol a parent can still begin or end in a malformed or
// overlapping server range. Only reuse names while their membership is unchanged.
fn ancestor_interval(
    data: &OutlineData,
    mut node: Option<u32>,
    byte: usize,
) -> RangeInclusive<usize> {
    let (mut start, mut end) = (0, usize::MAX);
    while let Some(index) = node {
        let range = &data.nodes[index as usize].range;
        if byte < range.start {
            end = end.min(range.start - 1);
        } else if byte > range.end {
            start = start.max(range.end + 1);
        } else {
            start = start.max(range.start);
            end = end.min(range.end);
        }
        node = data.parent[index as usize];
    }
    start..=end
}

fn breadcrumb_row(
    owner: &Entity<Foundation>,
    width: Pixels,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let view = owner.read(cx);
    let path = view.breadcrumbs.path.as_ref()?;
    if path.nodes.is_empty() {
        return None;
    }
    let outline = view.active_outline().1?;
    let a = cx.global::<ThemeAdapter>();
    let s = &a.scales;
    let c = &a.theme.color;
    let font = a.font(false, &s.typography.ui_sm, false);
    let font_size = length(s.typography.ui_sm.size);
    let measure = |text: SharedString| {
        window
            .text_system()
            .shape_line(
                text.clone(),
                font_size,
                &[TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: color(c.text_primary),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width
            .ceil()
    };
    let padding = length(s.space.step_2);
    let icon_width = length(s.metric.icon_sm);
    let gap = length(s.space.step_1);
    let separator = measure("›".into()) + gap * 2.;
    let ellipsis = measure("…".into());
    let icon_and_padding = icon_width + gap + padding * 2.;
    let available = (width - padding * 2.).max(length(s.space.step_0));
    let mut remaining = available;
    let mut visible = Vec::new();
    for (index, &node) in path.nodes.iter().enumerate().rev() {
        let symbol = &outline.data.nodes[node as usize];
        let name: SharedString = single_line(&symbol.name).into();
        let natural = measure(name.clone()) + icon_and_padding;
        let inner = visible.is_empty();
        let chip = if inner {
            natural.min(available)
        } else {
            natural.min(length(s.metric.breadcrumbs_crumb_max_width))
        };
        let cost = chip + if inner { Pixels::ZERO } else { separator };
        if cost > remaining {
            break;
        }
        remaining -= cost;
        visible.push((index, node, symbol.kind, name, chip));
    }

    let overflow = ellipsis + separator;
    let collapsed = visible.len() < path.nodes.len();
    if collapsed {
        while remaining < overflow && visible.len() > 1 {
            remaining += visible.pop().unwrap().4 + separator;
        }
    }

    let divider = || {
        div()
            .w(separator)
            .text_center()
            .text_color(color(c.text_muted))
            .child("›")
    };
    let mut row = div()
        .size_full()
        .flex()
        .items_center()
        .px(padding)
        .font(font)
        .text_size(font_size)
        .line_height(length(s.typography.ui_sm.line))
        .text_color(color(c.text_secondary));
    if collapsed && remaining >= overflow {
        row = row
            .child(
                div()
                    .debug_selector(|| "breadcrumb-ellipsis".into())
                    .w(ellipsis)
                    .child("…"),
            )
            .child(divider());
    }
    for (offset, (index, node, kind, name, chip)) in visible.into_iter().rev().enumerate() {
        if offset > 0 {
            row = row.child(divider());
        }
        let (icon, ink) = glyph(kind);
        let tint = a.theme.syntax.color_for(match ink {
            Ink::Type => "type",
            Ink::Keyword => "keyword",
            Ink::Function => "function",
            Ink::Property => "property",
            Ink::Constant => "constant",
            Ink::Variable => "variable",
        });
        let selector = name.clone();
        let owner = owner.clone();
        let snapshot = path.snapshot;
        row = row.child(
            div()
                .id(("breadcrumb", node as usize))
                .debug_selector(move || format!("breadcrumb-{selector}"))
                .w(chip)
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(gap)
                .px(padding)
                .overflow_hidden()
                .rounded(length(s.radius.sm))
                .cursor_pointer()
                .hover(|style| style.bg(color(c.fill_hover)))
                .child(
                    div()
                        .debug_selector(move || format!("breadcrumb-glyph-{index}-{icon}"))
                        .flex_shrink_0()
                        .child(svg().path(icon).size(icon_width).text_color(color(tint))),
                )
                .child(div().min_w(length(s.space.step_0)).truncate().child(name))
                .on_click(move |_, window, cx| {
                    owner.update(cx, |view, cx| {
                        view.navigate_crumb(snapshot, node, window, cx)
                    });
                }),
        );
    }
    Some(row.into_any_element())
}
