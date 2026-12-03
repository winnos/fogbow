use std::time::Duration;

use gpui::{prelude::*, *};
use tempest_bookmarks::{Bookmark, BookmarkId, Mnemonic, Target};
use tempest_project::{DocumentKey, OpenError};

use crate::{
    actions,
    bookmarks::file_bookmark_enabled,
    document_view::{ConfiguredOpen, read_document},
    foundation::Foundation,
    owned_popup::{BookmarkMnemonicTarget, Owned},
    popup::Session,
    state::{
        actions::{ActionContext, ActionId},
        bookmark_picker::{COLUMNS, Grid, KEYS, location, mnemonic},
        focus::FocusRegion,
        navigation::Location,
        popup::{Effect, Item, Popup},
    },
    theme_adapter::{ThemeAdapter, color, length, shadow, tabular_figures},
};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    macro_rules! jump_handlers {
        ($el:expr; $($action:ident => $key:literal),+ $(,)?) => {
            $el$(.on_action(cx.listener(|this, _: &actions::$action, window, cx| {
                this.jump_bookmark_key($key, window, cx);
            })))+
        };
    }
    el.when(
        ActionId::ToggleBookmarkWithMnemonic
            .spec()
            .enabled(context, true)
            || file_bookmark_enabled(context),
        |el| {
            el.on_action(cx.listener(
                |this, _: &actions::ToggleBookmarkWithMnemonic, window, cx| {
                    this.open_bookmark_mnemonic(window, cx);
                },
            ))
        },
    )
    .when(
        ActionId::ShowBookmarks.spec().enabled(context, true),
        |el| {
            el.on_action(cx.listener(|this, _: &actions::ShowBookmarks, window, cx| {
                this.open_show_bookmarks(window, cx);
            }))
        },
    )
    .when(
        ActionId::JumpToBookmark0.spec().enabled(context, true),
        |el| {
            jump_handlers!(el;
                JumpToBookmark0 => "0", JumpToBookmark1 => "1", JumpToBookmark2 => "2",
                JumpToBookmark3 => "3", JumpToBookmark4 => "4", JumpToBookmark5 => "5",
                JumpToBookmark6 => "6", JumpToBookmark7 => "7", JumpToBookmark8 => "8",
                JumpToBookmark9 => "9",
            )
        },
    )
}

fn bookmark_picker_key(stroke: &Keystroke) -> bool {
    let mods = stroke.modifiers;
    !mods.control
        && !mods.alt
        && !mods.platform
        && !mods.function
        && (!mods.shift || matches!(stroke.key.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z']))
}

impl Foundation {
    fn open_bookmark_popup(
        &mut self,
        kind: Owned,
        state: Popup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.popup.is_some() {
            self.close_popup(window, cx);
        }
        self.close_signature();
        self.close_completion();
        self.end_snippet(cx);
        self.begin_popup(false, window, cx);
        self.popup = Some(Session {
            state,
            ..Session::empty(1)
        });
        self.diff.owned_popup = Some((self.popup_generation, kind));
        cx.notify();
    }

    pub(crate) fn open_bookmark_mnemonic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.file_bookmark_target(cx);
        let document = self.bookmark_target();
        if file.is_none() && document.is_none() {
            return;
        }
        self.commit_composition();
        if file.is_none()
            && let Some(id) = document
        {
            self.flush_document_syntax(id, cx);
        }
        self.sync_bookmarks(cx);
        let (path, slot, target) = if let Some(path) = file {
            (
                path.clone(),
                Target::File,
                BookmarkMnemonicTarget::File(path),
            )
        } else {
            let document = document.unwrap();
            let doc = self.documents.get(document).unwrap();
            let row = doc
                .buffer
                .as_ref()
                .unwrap()
                .byte_to_line(doc.selections.selections[0].head);
            (
                doc.path.clone(),
                Target::Line(row),
                BookmarkMnemonicTarget::Line {
                    document,
                    version: doc.version,
                    row,
                },
            )
        };
        let store = self.bookmarks.as_ref().unwrap();
        let current = store
            .in_file(&path)
            .into_iter()
            .find(|bookmark| bookmark.target == slot)
            .and_then(|bookmark| bookmark.mnemonic);
        let grid = Grid::new(store.bookmarks(), current);
        self.open_bookmark_popup(
            Owned::BookmarkMnemonic {
                target,
                grid: Box::new(grid),
            },
            Popup::list_only(Vec::new(), 1),
            window,
            cx,
        );
    }

    pub(crate) fn open_show_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_composition();
        self.flush_pending_command(cx);
        self.sync_bookmarks(cx);
        let Some(store) = &self.bookmarks else { return };
        let bookmarks = store.bookmarks().to_vec();
        let items = bookmarks
            .iter()
            .map(|bookmark| Item {
                text: location(bookmark),
                enabled: true,
            })
            .collect();
        let max_rows = cx.global::<ThemeAdapter>().scales.metric.picker_max_rows as usize;
        self.open_bookmark_popup(
            Owned::ShowBookmarks(bookmarks),
            Popup::list_only(items, max_rows),
            window,
            cx,
        );
    }

    pub(crate) fn bookmark_mnemonic_key(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = stroke.key.as_str();
        if !bookmark_picker_key(stroke) {
            return false;
        }
        if let Some(picked) = mnemonic(key) {
            self.accept_bookmark_mnemonic(picked.get(), window, cx);
        } else if key == "escape" {
            self.close_bookmark_popup(window, cx);
        } else if let Some((_, Owned::BookmarkMnemonic { grid, .. })) = &mut self.diff.owned_popup {
            if key == "enter" {
                let picked = char::from(KEYS[grid.selected]);
                self.accept_bookmark_mnemonic(picked, window, cx);
            } else if grid.move_selection(key) {
                cx.notify();
            } else {
                return false;
            }
        }
        true
    }

    fn accept_bookmark_mnemonic(
        &mut self,
        picked: char,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Owned::BookmarkMnemonic { target, .. }) = self.owned_popup() else {
            return;
        };
        let target = target.clone();
        self.close_bookmark_popup(window, cx);
        let mnemonic = Mnemonic::new(picked);
        match target {
            BookmarkMnemonicTarget::File(path) => self.update_file_bookmark(&path, mnemonic, cx),
            BookmarkMnemonicTarget::Line {
                document,
                version,
                row,
            } if self.bookmark_target() == Some(document)
                && self
                    .documents
                    .get(document)
                    .is_some_and(|doc| doc.version == version) =>
            {
                self.sync_bookmarks(cx);
                self.update_line_bookmark(document, row, mnemonic, cx);
            }
            BookmarkMnemonicTarget::Line { .. } => {}
        }
    }

    fn close_bookmark_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tree_focused = matches!(
            self.owned_popup(),
            Some(Owned::BookmarkMnemonic {
                target: BookmarkMnemonicTarget::File(_),
                ..
            })
        );
        self.close_popup(window, cx);
        if tree_focused {
            self.focus_region(FocusRegion::Tree, window, cx);
        }
    }

    pub(crate) fn show_bookmarks_key(
        &mut self,
        stroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !bookmark_picker_key(stroke) {
            return false;
        }
        let key = stroke.key.as_str();
        if mnemonic(key).is_some() {
            self.jump_bookmark_key(key, window, cx);
        } else {
            let popup = self.popup.as_mut().unwrap();
            match popup.state.key(key) {
                Effect::Accept(index) => self.accept_show_bookmark(index, window, cx),
                Effect::Close => self.close_popup(window, cx),
                Effect::Move => {
                    popup
                        .scroll
                        .scroll_to_item(popup.state.selected.unwrap(), ScrollStrategy::Nearest);
                    cx.notify();
                }
                Effect::None => {
                    return matches!(key, "up" | "down" | "pageup" | "pagedown" | "enter");
                }
            }
        }
        true
    }

    fn accept_show_bookmark(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Owned::ShowBookmarks(bookmarks)) = self.owned_popup() {
            let id = bookmarks[index].id;
            self.jump_to_bookmark(id, window, cx);
        }
    }

    fn jump_bookmark_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let id = mnemonic(key)
            .and_then(|key| self.bookmarks.as_ref()?.by_mnemonic(key))
            .map(|bookmark| bookmark.id);
        if let Some(id) = id {
            self.jump_to_bookmark(id, window, cx);
        }
    }

    pub(crate) fn bookmark_by_id(&self, id: BookmarkId) -> Option<&Bookmark> {
        self.bookmarks
            .as_ref()?
            .bookmarks()
            .iter()
            .find(|bookmark| bookmark.id == id)
    }

    pub(crate) fn jump_to_bookmark(
        &mut self,
        bookmark: BookmarkId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_composition();
        self.flush_pending_command(cx);
        self.sync_bookmarks(cx);
        let Some(relative) = self
            .bookmark_by_id(bookmark)
            .map(|bookmark| bookmark.path.clone())
        else {
            return;
        };
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let path = root.join(&relative);
        if self.popup.is_some() {
            self.close_popup(window, cx);
        } else {
            self.cancel_tree_edit(cx);
            self.focus_editor(window, cx);
        }
        self.sync_navigation_history();
        let request = self.navigation.checkpoint(&self.documents, 0);
        let document = self
            .documents
            .tabs
            .iter()
            .filter(|doc| doc.buffer.is_some())
            .filter_map(|doc| doc.key())
            .find(|key| key.path() == path)
            .cloned();
        let read_root = self.project_root.clone();
        let read = cx.background_executor().spawn(async move {
            if let Some(key) = document {
                std::fs::metadata(key.path())?;
                Ok((key, None))
            } else {
                let opened = read_document(path, read_root)?;
                Ok((opened.0.disk.key().clone(), Some(opened)))
            }
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |view, cx| {
                if view.canonical_file_operation_root.as_ref() != Some(&root)
                    || !view.navigation.origin_current(&request, &view.documents)
                    || !view.editor_focused()
                    || view
                        .bookmark_by_id(bookmark)
                        .is_none_or(|mark| mark.path != relative)
                {
                    return;
                }
                match result {
                    Ok((key, opened)) if key.path().starts_with(&root) => {
                        view.place_bookmark(bookmark, key, opened, cx);
                    }
                    Err(OpenError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                        view.show_bookmark_notice(
                            format!("Bookmark file not found: {}", relative.display()),
                            cx,
                        );
                    }
                    Ok(_) => view.show_bookmark_notice(
                        format!(
                            "Bookmark file is outside the project: {}",
                            relative.display()
                        ),
                        cx,
                    ),
                    Err(error) => view.show_bookmark_notice(
                        format!("Could not open {}: {error}", relative.display()),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn place_bookmark(
        &mut self,
        bookmark: BookmarkId,
        key: DocumentKey,
        opened: Option<ConfiguredOpen>,
        cx: &mut Context<Self>,
    ) {
        let origin = Location::active(&self.documents);
        let Some(id) = self.activate_configured_navigation(&key, opened) else {
            return;
        };
        let row = self
            .bookmark_by_id(bookmark)
            .map_or(0, |bookmark| match bookmark.target {
                Target::File => 0,
                Target::Line(row) => row,
            });
        let buffer = self.documents.get(id).unwrap().buffer.as_ref().unwrap();
        let byte = buffer.line_to_byte(row.min(buffer.line_count() - 1));
        let target = Location { key, byte };
        if let Some(origin) = origin.filter(|origin| origin != &target) {
            self.history.jumped(origin, target);
        }
        self.place_navigation(id, byte, cx);
    }

    fn show_bookmark_notice(&mut self, message: String, cx: &mut Context<Self>) {
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let timer = cx.background_executor().timer(Duration::from_secs(4));
        let dismiss = cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |view, cx| {
                view.bookmark_notice = None;
                cx.notify();
            });
        });
        self.bookmark_notice = Some((root, message, dismiss));
        cx.notify();
    }

    pub(crate) fn bookmark_status(&self) -> Option<&str> {
        let (root, text, _) = self.bookmark_notice.as_ref()?;
        (self.canonical_file_operation_root.as_ref() == Some(root)).then_some(text)
    }
}

impl Foundation {
    pub(crate) fn render_bookmark_mnemonic(
        &self,
        grid: &Grid,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let rows = KEYS.chunks_exact(COLUMNS).enumerate().map(|(row, keys)| {
            div()
                .flex()
                .children(keys.iter().enumerate().map(|(column, &key)| {
                    let index = row * COLUMNS + column;
                    let key = char::from(key);
                    let used = grid.used[index].as_deref();
                    let cell = div()
                        .id(("bookmark-mnemonic", index))
                        .debug_selector(|| format!("bookmark-mnemonic-{key}"))
                        .flex_1()
                        .min_w(length(s.space.step_0))
                        .h(length(s.metric.picker_row_height) * 2.)
                        .px(length(s.space.step_2))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .rounded(length(s.radius.md))
                        .text_color(color(if used.is_some() {
                            c.text_muted
                        } else {
                            c.text_primary
                        }))
                        .when(grid.selected == index, |el| el.bg(color(c.fill_selected)))
                        .hover(|el| el.bg(color(c.fill_hover)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.accept_bookmark_mnemonic(key, window, cx)
                        }))
                        .child(key.to_string())
                        .children(used.map(|label| {
                            div()
                                .text_size(length(s.typography.ui_xs.size))
                                .text_ellipsis()
                                .child(label.to_owned())
                        }));
                    if let Some(label) = used {
                        self.tooltips.anchor(
                            &format!("bookmark-mnemonic-{key}"),
                            crate::state::tooltip::Content::Text(label.to_owned()),
                            cell,
                            a,
                        )
                    } else {
                        cell
                    }
                }))
        });
        let body = div()
            .p(length(s.space.step_2))
            .children(rows)
            .into_any_element();
        self.bookmark_panel(
            "bookmarks-mnemonic-picker",
            "Bookmark Mnemonic",
            body,
            a,
            window,
            cx,
        )
    }

    pub(crate) fn render_show_bookmarks(
        &self,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let popup = self.popup.as_ref().unwrap();
        let s = &a.scales;
        let count = popup.state.filtered.len();
        let body = if count == 0 {
            div()
                .px(length(s.metric.menu_row_padding_x))
                .h(length(s.metric.picker_row_height))
                .flex()
                .items_center()
                .text_color(color(a.theme.color.text_muted))
                .child("No bookmarks")
                .into_any_element()
        } else {
            let row_height = length(s.metric.picker_row_height);
            let size = window.viewport_size();
            let available = size.height * (1. - s.metric.picker_top_fraction)
                - length(s.metric.picker_input_height + 2. * a.theme.shadow.popover.ring.width);
            uniform_list(
                "show-bookmark-rows",
                count,
                cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                    range.map(|row| view.show_bookmark_row(row, cx)).collect()
                }),
            )
            .track_scroll(&popup.scroll)
            .h((row_height * popup.state.visible.len() as f32).min(available.max(row_height)))
            .into_any_element()
        };
        self.bookmark_panel("bookmarks-popup", "Bookmarks", body, a, window, cx)
    }

    fn show_bookmark_row(&self, row: usize, cx: &Context<Self>) -> Stateful<Div> {
        let Some(Owned::ShowBookmarks(bookmarks)) = self.owned_popup() else {
            unreachable!("only Show Bookmarks renders these rows");
        };
        let popup = &self.popup.as_ref().unwrap().state;
        let index = popup.filtered[row].index;
        let bookmark = &bookmarks[index];
        let a = cx.global::<ThemeAdapter>();
        let s = &a.scales;
        let c = &a.theme.color;
        div()
            .id(("show-bookmark", row))
            .debug_selector(|| format!("show-bookmark-{row}"))
            .h(length(s.metric.picker_row_height))
            .w_full()
            .px(length(s.metric.menu_row_padding_x))
            .flex()
            .items_center()
            .gap(length(s.metric.menu_shortcut_gap))
            .text_color(color(c.text_primary))
            .when(popup.selected == Some(row), |el| {
                el.bg(color(c.fill_selected))
            })
            .hover(|el| el.bg(color(c.fill_hover)))
            .cursor_pointer()
            .on_click(
                cx.listener(move |view, _, window, cx| {
                    view.accept_show_bookmark(index, window, cx)
                }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .font_features(tabular_figures())
                    .text_color(color(c.text_muted))
                    .child(
                        bookmark
                            .mnemonic
                            .map_or("–".into(), |key| key.get().to_string()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .child(popup.items[index].text.clone()),
            )
            .children((!bookmark.description.is_empty()).then(|| {
                div()
                    .flex_1()
                    .min_w(length(s.space.step_0))
                    .text_ellipsis()
                    .text_color(color(c.text_muted))
                    .child(bookmark.description.clone())
            }))
    }

    fn bookmark_panel(
        &self,
        id: &'static str,
        title: &'static str,
        body: AnyElement,
        a: &ThemeAdapter,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let size = window.viewport_size();
        let width = length(s.metric.picker_width).min(size.width);
        let top = length((f32::from(size.height) * s.metric.picker_top_fraction).round());
        let ring = a.theme.shadow.popover.ring;
        let panel = div()
            .id(id)
            .debug_selector(|| id.into())
            .absolute()
            .left((size.width - width) / 2.)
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
                    .h(length(s.metric.picker_input_height))
                    .px(length(s.metric.menu_row_padding_x))
                    .flex()
                    .items_center()
                    .text_color(color(c.text_primary))
                    .child(title),
            )
            .child(body);
        div()
            .absolute()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| {
                    cx.stop_propagation();
                    view.close_bookmark_popup(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|view, _, window, cx| {
                    cx.stop_propagation();
                    view.close_bookmark_popup(window, cx);
                }),
            )
            .child(panel)
            .into_any_element()
    }
}
