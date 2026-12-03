use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{prelude::*, *};
use tempest_project::{DirectoryEntry, IgnoreMatcher};

use crate::{
    foundation::Foundation,
    measurement,
    owned_popup::Owned,
    popup::highlight,
    state::{
        documents::DocumentId,
        focus::FocusRegion,
        navigation_bar::{self, Crumb, Folder, KeyboardFocus, Target, Trail},
        popup::{Effect, Popup},
        tree::filter_entries,
    },
    theme_adapter::{ThemeAdapter, color, length, shadow},
};

#[derive(Default)]
pub(crate) struct NavigationBar {
    bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    pub(crate) dropdown: Option<Dropdown>,
    keyboard: KeyboardFocus,
    #[cfg(test)]
    pub(crate) rows_built: std::cell::Cell<usize>,
}

pub(crate) struct Dropdown {
    anchor: Bounds<Pixels>,
    root: PathBuf,
    document: Option<DocumentId>,
    pub(crate) trail: Trail,
    rows: Vec<Crumb>,
    loading: Option<Task<()>>,
    error: Option<String>,
}

impl Foundation {
    pub(crate) fn toggle_navigation_bar(&mut self, cx: &mut Context<Self>) {
        if let Err((title, detail)) = self.write_setting(
            crate::state::settings_write::toggle_navigation_bar,
            crate::typescript::SettingWrite::Setting("the Navigation Bar"),
            cx,
        ) {
            self.replace_dialog(Some(crate::state::dialog::Dialog::notice(
                title.into(),
                detail,
            )));
        }
        cx.notify();
    }

    pub(crate) fn navigation_bar_needs_outline(&self) -> bool {
        self.navigation_bar_shown() && self.project_root.is_some() && self.symbol_crumbs_available()
    }

    fn navigation_bar_shown(&self) -> bool {
        !self.view_mode.hides_chrome()
            && (self.settings.navigation_bar_enabled || self.navigation_bar.keyboard.temporary)
    }

    pub(crate) fn focused_navigation_crumb(&self, count: usize) -> Option<usize> {
        if !self.focus.owns(FocusRegion::NavigationBar) {
            return None;
        }
        self.navigation_bar.keyboard.selected(count)
    }

    pub(crate) fn jump_to_navigation_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.project_root.is_none() || self.view_mode.hides_chrome() {
            return;
        }
        self.clear_menu(cx);
        self.close_signature();
        self.close_completion();
        self.restore_editor_from_dock(cx);
        self.navigation_bar.keyboard = KeyboardFocus::start(
            &self.navigation_crumbs(),
            !self.settings.navigation_bar_enabled,
        );
        self.focus_region(FocusRegion::NavigationBar, window, cx);
        window.notify_text_input_changed(&self.focus_handle);
    }

    pub(crate) fn focused_navigation_bar_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.focus.owns(FocusRegion::NavigationBar) || key.modifiers.modified() {
            return false;
        }
        let count = self.navigation_crumbs().len();
        match key.key.as_str() {
            "left" | "right" => {
                self.navigation_bar.keyboard.step(count, key.key == "left");
                cx.notify();
            }
            "down" | "enter" => {
                if let Some(index) = self.focused_navigation_crumb(count) {
                    self.open_navigation_crumb(index, window, cx);
                }
            }
            "escape" => self.focus_editor(window, cx),
            _ => return false,
        }
        true
    }

    pub(crate) fn navigation_crumbs(&self) -> Vec<Crumb> {
        let Some(root) = &self.project_root else {
            return Vec::new();
        };
        let file = self
            .documents
            .active()
            .filter(|doc| doc.view.is_none())
            .map(|doc| doc.key().map_or(doc.path.as_path(), |key| key.path()));
        let mut crumbs = self
            .scratches_root
            .as_deref()
            .zip(file)
            .and_then(|(root, file)| navigation_bar::scratch_crumbs(root, file))
            .unwrap_or_else(|| {
                navigation_bar::crumbs(root, self.canonical_file_operation_root.as_deref(), file)
            });
        if matches!(
            crumbs.last().map(|crumb| &crumb.target),
            Some(Target::File(_))
        ) && let Some(outline) = self.active_outline().1
        {
            crumbs.extend(
                self.breadcrumb_symbol_nodes(outline)
                    .iter()
                    .map(|&node| Crumb::symbol(outline, node)),
            );
        }
        crumbs
    }

    pub(crate) fn navigation_bar(&self, a: &ThemeAdapter, cx: &Context<Self>) -> Option<Div> {
        if !self.navigation_bar_shown() || self.dock.maximized() {
            return None;
        }
        let crumbs = self.navigation_crumbs();
        if crumbs.is_empty() {
            return None;
        }
        let s = &a.scales;
        let c = &a.theme.color;
        let focused = self.focused_navigation_crumb(crumbs.len());
        let mut bar = div()
            .debug_selector(|| "navigation-bar".into())
            .h(length(s.metric.navigation_bar_height))
            .flex_shrink_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .px(length(s.space.step_2))
            .bg(color(c.surface_chrome))
            .border_b(length(s.border.hairline))
            .border_color(color(c.border_subtle))
            .text_size(length(s.typography.ui_sm.size))
            .line_height(length(s.typography.ui_sm.line))
            .text_color(color(c.text_secondary));
        self.navigation_bar
            .bounds
            .borrow_mut()
            .resize(crumbs.len(), Bounds::default());
        for (index, crumb) in crumbs.into_iter().enumerate() {
            if index != 0 {
                bar = bar.child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child("›"),
                );
            }
            let bounds = self.navigation_bar.bounds.clone();
            bar = bar.child(
                div()
                    .id(("navigation-crumb", index))
                    .debug_selector(move || format!("navigation-crumb-{index}"))
                    .relative()
                    .h_full()
                    .min_w(length(s.space.step_0))
                    .max_w(length(s.metric.breadcrumbs_crumb_max_width))
                    .flex()
                    .items_center()
                    .px(length(s.space.step_2))
                    .cursor_pointer()
                    .hover(|el| el.bg(color(c.fill_hover)).text_color(color(c.text_primary)))
                    .when(focused == Some(index), |el| {
                        el.bg(color(c.fill_selected))
                            .text_color(color(c.text_primary))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_navigation_crumb(index, window, cx);
                    }))
                    .child(
                        div()
                            .min_w(length(s.space.step_0))
                            .text_ellipsis()
                            .child(crumb.label),
                    )
                    .child(
                        canvas(
                            move |area, _, _| {
                                if let Some(slot) = bounds.borrow_mut().get_mut(index) {
                                    *slot = area;
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    ),
            );
        }
        Some(bar)
    }

    pub(crate) fn open_navigation_crumb(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let Some(crumb) = self.navigation_crumbs().into_iter().nth(index) else {
            return;
        };
        let Some(anchor) = self.navigation_bar.bounds.borrow().get(index).copied() else {
            return;
        };
        let mut dropdown = Dropdown {
            anchor,
            root,
            document: self.documents.active,
            trail: Trail::default(),
            rows: Vec::new(),
            loading: None,
            error: None,
        };
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        let state = if let Some(folder) = Folder::for_crumb(&crumb.target) {
            dropdown.trail.start(folder);
            Popup::indexing(max)
        } else if let Target::Symbol {
            node,
            version,
            generation,
        } = crumb.target
            && let Some(outline) = self.active_outline().1
            && outline.version == version
            && outline.generation == generation
        {
            dropdown.rows = outline
                .data
                .siblings(node)
                .into_iter()
                .map(|node| Crumb::symbol(outline, node))
                .collect();
            navigation_bar::picker(&dropdown.rows, Some(&crumb.target), max)
        } else {
            return;
        };
        self.open_owned_popup(Owned::NavigationBar, state, window, cx);
        self.navigation_bar.dropdown = Some(dropdown);
        if self
            .navigation_bar
            .dropdown
            .as_ref()
            .unwrap()
            .trail
            .current()
            .is_some()
        {
            self.load_navigation_folder(cx);
        } else {
            self.scroll_navigation_selection(ScrollStrategy::Top);
        }
    }

    fn load_navigation_folder(&mut self, cx: &mut Context<Self>) {
        let dropdown = self.navigation_bar.dropdown.as_mut().unwrap();
        let relative = dropdown.trail.current().unwrap().path.clone();
        let folder = dropdown.root.join(&relative);
        let canonical_root = self
            .canonical_file_operation_root
            .clone()
            .unwrap_or_else(|| dropdown.root.clone());
        let (listing, matcher) = self.project.as_ref().map_or((None, None), |tree| {
            let tree = tree.read(cx);
            (tree.state.listing(&folder), tree.ignore_matcher())
        });
        dropdown.rows.clear();
        dropdown.error = None;
        let max = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.popup.as_mut().unwrap().state = Popup::indexing(max);
        let read = cx.background_executor().spawn(async move {
            if relative.is_absolute() {
                let mut entries = tempest_project::list_dir(folder)?;
                entries.retain(|entry| !entry.is_dir);
                return Ok(Arc::new(entries));
            }
            let entries = match listing {
                Some(entries) => entries,
                None => Arc::new(tempest_project::list_dir(folder)?),
            };
            let matcher = match matcher {
                Some(matcher) => matcher,
                None => Arc::new(IgnoreMatcher::new(&canonical_root, false)?),
            };
            Ok::<_, std::io::Error>(filter_entries(entries, &relative, &matcher))
        });
        dropdown.loading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if matches!(this.owned_popup(), Some(Owned::NavigationBar)) {
                    this.finish_navigation_folder(result, max);
                    cx.notify();
                }
            });
        }));
    }

    fn finish_navigation_folder(
        &mut self,
        listing: std::io::Result<Arc<Vec<DirectoryEntry>>>,
        max: usize,
    ) {
        let dropdown = self.navigation_bar.dropdown.as_mut().unwrap();
        dropdown.loading = None;
        let folder = dropdown.trail.current().unwrap();
        match listing {
            Ok(entries) => dropdown.rows = folder.rows(&entries),
            Err(error) => dropdown.error = Some(format!("Could not read folder: {error}")),
        }
        let selected = folder.selected.as_ref().and_then(|path| dropdown.rows.iter().find_map(|row| {
            matches!(&row.target, Target::File(candidate) | Target::Folder(candidate) if candidate == path)
                .then_some(&row.target)
        }));
        self.popup.as_mut().unwrap().state = navigation_bar::picker(&dropdown.rows, selected, max);
        self.sync_navigation_filter();
        self.scroll_navigation_selection(ScrollStrategy::Top);
    }

    pub(crate) fn navigation_dropdown_ready(&self) -> bool {
        matches!(self.owned_popup(), Some(Owned::NavigationBar))
            && self
                .navigation_bar
                .dropdown
                .as_ref()
                .is_some_and(|dropdown| {
                    dropdown.loading.is_none()
                        && dropdown.error.is_none()
                        && !dropdown.rows.is_empty()
                })
    }

    pub(crate) fn sync_navigation_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.owned_popup(), Some(Owned::NavigationBar)) {
            self.navigation_bar.dropdown = None;
        } else if self
            .navigation_bar
            .dropdown
            .as_ref()
            .is_some_and(|dropdown| {
                self.project_root.as_ref() != Some(&dropdown.root)
                    || self.documents.active != dropdown.document
            })
            || !self.navigation_bar_shown()
            || self.dock.maximized()
        {
            self.close_popup(window, cx);
            self.navigation_bar.dropdown = None;
        }
        if self.focus.owns(FocusRegion::NavigationBar)
            && (!self.navigation_bar_shown() || self.project_root.is_none())
        {
            self.focus_editor(window, cx);
        }
        if !self.focus.owns(FocusRegion::NavigationBar)
            && !matches!(self.owned_popup(), Some(Owned::NavigationBar))
        {
            self.navigation_bar.keyboard = KeyboardFocus::default();
        }
    }

    pub(crate) fn sync_navigation_filter(&mut self) {
        let (Some(popup), Some(input)) = (&mut self.popup, &self.line_input) else {
            return;
        };
        let query = input.text();
        if popup.state.query() != query {
            popup.state.filter(&query);
            self.scroll_navigation_selection(ScrollStrategy::Top);
        }
    }

    fn scroll_navigation_selection(&self, strategy: ScrollStrategy) {
        if let Some(popup) = &self.popup
            && let Some(row) = popup.state.selected
        {
            popup.scroll.scroll_to_item(row, strategy);
        }
    }

    pub(crate) fn navigation_bar_key(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_navigation_filter();
        let name = key.key.as_str();
        let drill = !key.modifiers.modified() && self.input_composition().is_none();
        let dropdown = self.navigation_bar.dropdown.as_mut().unwrap();
        let popup = self.popup.as_mut().unwrap();
        if drill {
            if name == "left" && popup.state.query().is_empty() && dropdown.trail.back() {
                self.open_line_input(window, cx);
                self.load_navigation_folder(cx);
                cx.notify();
                return true;
            }
            if name == "right"
                && let Effect::Accept(index) = popup.state.key("enter")
                && matches!(dropdown.rows[index].target, Target::Folder(_))
            {
                self.accept_navigation_row(index, window, cx);
                return true;
            }
        }
        match popup.state.key(name) {
            Effect::Accept(index) => self.accept_navigation_row(index, window, cx),
            Effect::Move => {
                self.scroll_navigation_selection(ScrollStrategy::Nearest);
                cx.notify();
            }
            Effect::Close => self.close_popup(window, cx),
            Effect::None => {
                return matches!(
                    name,
                    "up" | "down" | "pageup" | "pagedown" | "enter" | "tab"
                );
            }
        }
        true
    }

    fn accept_navigation_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_composition().is_some() {
            return;
        }
        let dropdown = self.navigation_bar.dropdown.as_mut().unwrap();
        if self.project_root.as_ref() != Some(&dropdown.root)
            || self.documents.active != dropdown.document
        {
            self.close_popup(window, cx);
            return;
        }
        let Some(row) = dropdown.rows.get(index) else {
            return;
        };
        match row.target.clone() {
            Target::Folder(path) => {
                dropdown.trail.drill(path);
                self.open_line_input(window, cx);
                self.load_navigation_folder(cx);
                cx.notify();
            }
            Target::File(path) => {
                let file = dropdown.root.join(path);
                self.close_popup(window, cx);
                self.open_document(file, cx);
            }
            Target::Symbol {
                node,
                version,
                generation,
            } => {
                let byte = self
                    .active_outline()
                    .1
                    .filter(|outline| {
                        outline.version == version && outline.generation == generation
                    })
                    .map(|outline| {
                        outline.live_byte(outline.data.nodes[node as usize].selection.start)
                    });
                self.close_popup(window, cx);
                if let Some(byte) = byte {
                    self.navigate_outline_byte(byte, true, window, cx);
                }
            }
            Target::Project | Target::Scratches(_) => {
                unreachable!("root crumbs list their children")
            }
        }
    }

    pub(crate) fn render_navigation_dropdown(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let dropdown = self.navigation_bar.dropdown.as_ref().unwrap();
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let c = &a.theme.color;
        let size = window.viewport_size();
        let width = length(s.metric.menu_max_width).min(size.width);
        let row_height = length(s.metric.picker_row_height);
        let input_height = length(s.metric.picker_input_height);
        let ring = a.theme.shadow.popover.ring;
        let top = dropdown.anchor.bottom().min(
            (size.height - input_height - row_height - length(2. * ring.width)).max(Pixels::ZERO),
        );
        let count = popup.state.filtered.len();
        #[cfg(test)]
        self.navigation_bar.rows_built.set(0);
        let panel = div()
            .id("navigation-bar-dropdown")
            .debug_selector(|| "navigation-bar-dropdown".into())
            .absolute()
            .left(dropdown.anchor.left().min(size.width - width))
            .top(top)
            .w(width)
            .rounded(length(s.radius.md))
            .bg(color(c.surface_raised))
            .shadow(shadow(a.theme.shadow.popover))
            .border(length(ring.width))
            .border_color(color(ring.color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .debug_selector(|| "navigation-bar-filter".into())
                    .relative()
                    .h(input_height)
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.query_pointer(
                                event.position,
                                event.modifiers.shift,
                                event.click_count,
                                window,
                                cx,
                            );
                            this.popup.as_mut().unwrap().query_dragging = true;
                        }),
                    )
                    .child(self.owned_popup_query("Filter", false, cx)),
            )
            .child(if count == 0 {
                let message = dropdown.error.as_deref().unwrap_or_else(|| {
                    if dropdown.loading.is_some() {
                        "Loading folder…"
                    } else if popup.state.query().is_empty() {
                        "No entries"
                    } else {
                        "No matching entries"
                    }
                });
                div()
                    .px(length(s.metric.menu_row_padding_x))
                    .py(length(s.space.step_1))
                    .text_color(color(c.text_muted))
                    .child(message.to_owned())
                    .into_any_element()
            } else {
                let available = size.height - top - input_height - length(2. * ring.width);
                let rows = count.min(s.metric.picker_max_rows as usize);
                uniform_list(
                    "navigation-bar-rows",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        #[cfg(test)]
                        {
                            let built = &this.navigation_bar.rows_built;
                            built.set(built.get() + range.len());
                        }
                        range
                            .map(|row| this.navigation_dropdown_row(row, cx))
                            .collect()
                    }),
                )
                .track_scroll(&popup.scroll)
                .h((row_height * rows as f32).min(available.max(row_height)))
                .into_any_element()
            })
            .children(navigation_dropdown_perf_paint(count));
        div()
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_popup(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_popup(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }

    fn navigation_dropdown_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let state = &self.popup.as_ref().unwrap().state;
        let matched = &state.filtered[row];
        let index = matched.index;
        let crumb = &self.navigation_bar.dropdown.as_ref().unwrap().rows[index];
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        let folder = matches!(crumb.target, Target::Folder(_));
        div()
            .id(("navigation-entry", index))
            .debug_selector(move || format!("navigation-entry-{index}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .gap(length(s.space.step_2))
            .cursor_pointer()
            .hover(|el| el.bg(color(c.fill_hover)))
            .when(state.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.accept_navigation_row(index, window, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(highlight(&crumb.label, &matched.matched.positions, true, a)),
            )
            .when(folder, |el| {
                el.child(
                    svg()
                        .path("icons/chevron-right.svg")
                        .size(length(s.metric.icon_sm))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted)),
                )
            })
    }
}

impl Foundation {
    pub fn open_perf_navigation_dropdown(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::state::measurement::NavigationDropdownReadings;

        let crumbs = self.navigation_crumbs();
        let Some(index) = crumbs
            .iter()
            .position(|crumb| matches!(crumb.target, Target::File(_)))
        else {
            return false;
        };
        if !self
            .navigation_bar
            .bounds
            .borrow()
            .get(index)
            .is_some_and(|bounds| bounds.size.width > Pixels::ZERO)
        {
            return false;
        }
        let at = measurement::now();
        measurement::record(|m| {
            m.navigation_dropdown = Some(NavigationDropdownReadings::new(at));
        });
        self.open_navigation_crumb(index, window, cx);
        true
    }
}

fn navigation_dropdown_perf_paint(count: usize) -> Option<impl IntoElement> {
    use crate::state::measurement::NavigationDropdownReadings;

    if count != NavigationDropdownReadings::FILE_COUNT
        || !measurement::record(|m| {
            m.navigation_dropdown
                .as_ref()
                .is_some_and(|reading| reading.open_to_frame_ms.is_none())
        })
        .unwrap_or(false)
    {
        return None;
    }
    Some(
        canvas(
            |_, _, _| (),
            |_, _, _, _| {
                let at = measurement::now();
                measurement::record(|m| {
                    if let Some(reading) = &mut m.navigation_dropdown {
                        reading.painted(at);
                    }
                });
            },
        )
        .absolute()
        .size_full(),
    )
}
