use std::{cell::RefCell, ops::RangeInclusive, sync::Arc};

use gpui::{prelude::*, *};
use tempest_lsp::lifecycle::Encoding;

use crate::{
    foundation::Foundation,
    popup::Session,
    state::{
        documents::DocumentId,
        label::single_line,
        lsp::DefinitionTarget,
        outline::OutlineData,
        popup::{Item, Popup},
        symbols::{Ink, Row, Status, SymbolList, SymbolSession, glyph},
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

struct PaintedCrumbs {
    snapshot: Snapshot,
    placement: Placement,
    bounds: Vec<(u32, Bounds<Pixels>)>,
}

#[derive(Default)]
pub(crate) struct Breadcrumbs {
    path: Option<Path>,
    painted: RefCell<Option<PaintedCrumbs>>,
    sibling_anchor: Option<Bounds<Pixels>>,
    #[cfg(test)]
    builds: usize,
}

impl Foundation {
    pub(crate) fn breadcrumbs_visible(&self) -> bool {
        !self.view_mode.hides_chrome()
            && self.settings.breadcrumbs_enabled
            && self.symbol_crumbs_available()
    }

    pub(crate) fn symbol_crumbs_available(&self) -> bool {
        !self.dock.maximized()
            && self.documents.active().is_some_and(|doc| {
                let available = doc.view.is_none()
                    && doc.buffer.is_some()
                    && doc.key().is_some()
                    && doc.valid_utf8
                    && doc.mode.language_features_enabled();
                if tempest_syntax::rust_symbols::supports(&doc.path) {
                    return available;
                }
                available
                    && (crate::lsp::server_language(doc).is_some()
                        || crate::python_outline::supports(&doc.path)
                        || tempest_syntax::web_symbols::supports(&doc.path))
            })
    }

    pub(crate) fn sync_breadcrumbs(&mut self) {
        let Some((doc, outline)) = self
            .documents
            .active()
            .filter(|_| self.breadcrumbs_visible() || self.navigation_bar_needs_outline())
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

    fn open_crumb_siblings(
        &mut self,
        snapshot: Snapshot,
        node: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.breadcrumbs_visible() || self.documents.active != Some(snapshot.document) {
            return;
        }
        let Some(anchor) = self
            .breadcrumbs
            .painted
            .borrow()
            .as_ref()
            .filter(|painted| {
                painted.snapshot == snapshot
                    && painted.placement == self.settings.breadcrumbs_placement
            })
            .and_then(|painted| {
                painted
                    .bounds
                    .iter()
                    .find_map(|&(index, bounds)| (index == node).then_some(bounds))
            })
        else {
            return;
        };
        let Some(outline) = self.active_outline().1.filter(|outline| {
            outline.version == snapshot.version && outline.generation == snapshot.generation
        }) else {
            return;
        };
        let doc = self.documents.active().unwrap();
        let (Some(key), Some(buffer)) = (doc.key(), doc.buffer.as_ref()) else {
            return;
        };
        let siblings = outline.data.siblings(node);
        let Some(selected) = siblings.iter().position(|&index| index == node) else {
            return;
        };
        let encoding = Encoding::Utf8;
        let rows: Vec<Row> = siblings
            .iter()
            .map(|&index| {
                let symbol = &outline.data.nodes[index as usize];
                let byte =
                    crate::state::input::landing(buffer, outline.live_byte(symbol.selection.start));
                Row {
                    name: single_line(&symbol.name),
                    secondary: symbol
                        .detail
                        .as_deref()
                        .map(single_line)
                        .unwrap_or_default(),
                    kind: Some(symbol.kind),
                    depth: 0,
                    target: DefinitionTarget {
                        key: key.clone(),
                        position: encoding.position(buffer, byte),
                        encoding,
                    },
                    byte: Some(byte),
                }
            })
            .collect();
        let byte = rows[selected].byte.unwrap();
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let mut state = Popup::list_only(
            rows.iter()
                .map(|row| Item {
                    text: row.name.clone(),
                    enabled: true,
                })
                .collect(),
            max,
        );
        state.select(selected);
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.navigate_outline_byte(byte, true, window, cx);
        self.begin_popup(false, window, cx);
        let current = self.symbol_current(SymbolList::Siblings);
        let origin = self
            .navigation
            .checkpoint(&self.documents, snapshot.generation);
        let mut symbols = SymbolSession::new(SymbolList::Siblings, origin);
        symbols.ticket = Some(symbols.slot.begin(&current));
        symbols.status = Status::Ready;
        symbols.rows = Arc::new(rows);
        let popup = Session {
            state,
            symbols: Some(symbols),
            ..Session::empty(max)
        };
        popup.scroll.scroll_to_item(selected, ScrollStrategy::Top);
        self.breadcrumbs.sibling_anchor = Some(anchor);
        self.popup = Some(popup);
    }

    pub(crate) fn sibling_symbols_current(&self, symbols: &SymbolSession) -> bool {
        self.breadcrumbs_visible()
            && symbols.status == Status::Ready
            && symbols.ticket.as_ref().is_some_and(|ticket| {
                symbols
                    .slot
                    .accepts(ticket, &self.symbol_current(SymbolList::Siblings))
            })
    }

    pub(crate) fn sibling_anchor(&self) -> Option<Bounds<Pixels>> {
        let symbols = self.popup.as_ref()?.symbols.as_ref()?;
        self.breadcrumbs
            .sibling_anchor
            .filter(|_| symbols.kind == SymbolList::Siblings)
    }

    pub(crate) fn open_innermost_crumb_siblings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = &self.breadcrumbs.path
            && let Some(&node) = path.nodes.last()
        {
            self.open_crumb_siblings(path.snapshot, node, window, cx);
        }
    }

    pub(crate) fn accept_sibling(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(symbols) = self.popup.as_ref().and_then(|popup| popup.symbols.as_ref()) else {
            return;
        };
        let byte = self
            .sibling_symbols_current(symbols)
            .then(|| symbols.rows.get(index).and_then(|row| row.byte))
            .flatten();
        self.close_popup(window, cx);
        if let Some(byte) = byte {
            self.navigate_outline_byte(byte, true, window, cx);
        }
    }

    pub(crate) fn breadcrumb_symbol_nodes(
        &self,
        outline: &crate::state::outline::Outline,
    ) -> &[u32] {
        self.breadcrumbs
            .path
            .as_ref()
            .filter(|path| {
                self.documents.active == Some(path.snapshot.document)
                    && outline.version == path.snapshot.version
                    && outline.generation == path.snapshot.generation
            })
            .map_or(&[], |path| &path.nodes)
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
        let measurement = self
            .breadcrumbs
            .path
            .as_ref()
            .filter(|path| self.outline.measurement_owns(path.snapshot.document))
            .map(|path| (path.snapshot.document, path.caret));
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
                            let mut row =
                                breadcrumb_row(&owner, bounds.size.width, placement, window, cx)?;
                            row.prepaint_as_root(
                                bounds.origin,
                                bounds.size.map(AvailableSpace::Definite),
                                window,
                                cx,
                            );
                            Some(row)
                        },
                        move |_, row, window, cx| {
                            if let Some(mut row) = row {
                                row.paint(window, cx);
                                if let Some((document, (version, head))) = measurement {
                                    let at = crate::measurement::now();
                                    crate::measurement::record(|m| {
                                        if let Some(run) = &mut m.structure_nav {
                                            run.crumb_painted(document, version, head, at);
                                        }
                                    });
                                }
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
    placement: Placement,
    window: &Window,
    cx: &App,
) -> Option<AnyElement> {
    let view = owner.read(cx);
    view.breadcrumbs.painted.borrow_mut().take();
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
    let show_overflow = collapsed && remaining >= overflow;
    if show_overflow {
        row = row
            .child(
                div()
                    .debug_selector(|| "breadcrumb-ellipsis".into())
                    .w(ellipsis)
                    .child("…"),
            )
            .child(divider());
    }
    let mut painted_nodes = Vec::with_capacity(visible.len());
    for (offset, (index, node, kind, name, chip)) in visible.into_iter().rev().enumerate() {
        painted_nodes.push(node);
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
                        view.open_crumb_siblings(snapshot, node, window, cx)
                    });
                }),
        );
    }
    let owner = owner.clone();
    let snapshot = path.snapshot;
    Some(
        row.on_children_prepainted(move |bounds, _, cx| {
            // The optional ellipsis and the dividers are not clickable crumbs.
            let bounds = painted_nodes
                .iter()
                .copied()
                .zip(
                    bounds
                        .into_iter()
                        .skip(if show_overflow { 2 } else { 0 })
                        .step_by(2),
                )
                .collect();
            owner
                .read(cx)
                .breadcrumbs
                .painted
                .replace(Some(PaintedCrumbs {
                    snapshot,
                    placement,
                    bounds,
                }));
        })
        .into_any_element(),
    )
}
